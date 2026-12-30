//! What an unlocked vault opens to: the saved connections, and the databases and
//! documents of those that are open.

use crate::documents::Documents;
use crate::engine;
use crate::theme::danger_text;
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    list::ListItem,
    spinner::Spinner,
    table::{DataTable, TableState},
    tree::{TreeEvent, TreeItem, TreeState, tree},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, IntoElement, Role, SharedString,
    Subscription, Task, Window, div, px, rgb,
};
use mqlens_core::browse::CollectionInfo;
use mqlens_core::connect::{Connection, PAGE_SIZE};
use mqlens_core::oidc::{BrowserOpener, OidcError};
use mqlens_core::profiles::{ConnectionMode, ConnectionProfile};
use mqlens_core::summary::summarize;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

pub struct Workspace {
    saved: Vec<Saved>,
    tree: Entity<TreeState>,
    expanded: HashSet<SharedString>,
    /// The collection on show instead of the connection list.
    showing: Option<Showing>,
    _tree_events: [Subscription; 2],
}

struct Saved {
    profile: Arc<ConnectionProfile>,
    row: Row,
    link: Link,
}

enum Link {
    Closed(Option<SharedString>),
    Opening(Opening),
    Open(Open),
}

/// Dropping this stops the attempt.
struct Opening {
    _connecting: Task<()>,
    /// Sends the user to a company sign-in, when the server asks for one.
    browser: Task<()>,
    /// The sign-in page the browser was sent to.
    page: Option<SharedString>,
}

struct Open {
    connection: Arc<Connection>,
    /// A company sign-in that runs out needs the browser again.
    _browser: Task<()>,
    databases: Load<Vec<String>>,
    collections: HashMap<String, Load<Vec<CollectionInfo>>>,
}

enum Load<T> {
    Busy(#[allow(dead_code)] Task<()>),
    Ready(T),
    Failed(SharedString),
}

struct Showing {
    node: SharedString,
    title: SharedString,
    documents: Load<Entity<TableState<Documents>>>,
}

/// What a tree row stands for, written as its id: "0/shop/Collections/orders".
/// A collection's name may hold a slash, a database's may not.
#[derive(Debug, PartialEq)]
enum Node<'a> {
    Connection(usize),
    Database(usize, &'a str),
    Collection(usize, &'a str, &'a str),
    Other,
}

impl<'a> Node<'a> {
    fn parse(id: &'a str) -> Self {
        let mut parts = id.splitn(4, '/');
        let Some(ix) = parts.next().and_then(|ix| ix.parse().ok()) else {
            return Node::Other;
        };
        match (parts.next(), parts.next(), parts.next()) {
            (None, ..) => Node::Connection(ix),
            (Some(database), None, _) => Node::Database(ix, database),
            (Some(database), Some(_), Some(collection)) => {
                Node::Collection(ix, database, collection)
            }
            _ => Node::Other,
        }
    }
}

/// What the list shows of a profile.
struct Row {
    name: SharedString,
    hosts: SharedString,
    topology: SharedString,
    sign_in: SharedString,
    safeguard: Option<SharedString>,
    color: Hsla,
}

impl Row {
    fn new(profile: &ConnectionProfile) -> Self {
        let summary = summarize(profile);
        Self {
            name: profile.name.clone().into(),
            hosts: summary.hosts.into(),
            topology: summary.topology.into(),
            sign_in: summary.sign_in.into(),
            safeguard: match profile.connection_mode {
                ConnectionMode::Normal => None,
                ConnectionMode::ConfirmDestructive => Some("Confirm destructive".into()),
                ConnectionMode::ReadOnly => Some("Read-only".into()),
            },
            color: profile
                .color_tag
                .as_deref()
                .and_then(parse_color)
                .unwrap_or(rgb(0x45C3DD).into()),
        }
    }

    /// The row as a screen reader says it.
    fn label(&self) -> SharedString {
        let mut parts = vec![&self.name, &self.hosts, &self.topology, &self.sign_in];
        parts.extend(&self.safeguard);
        parts.retain(|part| !part.is_empty());
        parts
            .iter()
            .map(|part| part.as_ref())
            .collect::<Vec<&str>>()
            .join(", ")
            .into()
    }
}

fn parse_color(hex: &str) -> Option<Hsla> {
    let digits = hex.strip_prefix('#').filter(|digits| digits.len() == 6)?;
    u32::from_str_radix(digits, 16)
        .ok()
        .map(|value| rgb(value).into())
}

impl Workspace {
    pub fn new(
        profiles: Vec<ConnectionProfile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let events = [
            cx.subscribe(&tree, |this, _, event, cx| match event {
                TreeEvent::Expanded(id) => {
                    this.expanded.insert(id.clone());
                    this.load(id, cx);
                }
                TreeEvent::Collapsed(id) => {
                    this.expanded.remove(id);
                }
            }),
            cx.observe_in(&tree, window, |this, tree, window, cx| {
                let selected = tree.read(cx).selected_item().map(|item| item.id.clone());
                if let Some(id) = selected {
                    this.show(id, window, cx);
                }
            }),
        ];
        Self {
            saved: profiles
                .into_iter()
                .map(|profile| Saved {
                    row: Row::new(&profile),
                    profile: Arc::new(profile),
                    link: Link::Closed(None),
                })
                .collect(),
            tree,
            expanded: HashSet::new(),
            showing: None,
            _tree_events: events,
        }
    }

    fn open_mut(&mut self, ix: usize) -> Option<&mut Open> {
        match &mut self.saved.get_mut(ix)?.link {
            Link::Open(open) => Some(open),
            _ => None,
        }
    }

    /// Connects, stops connecting, or disconnects.
    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(saved) = self.saved.get_mut(ix) else {
            return;
        };
        if matches!(saved.link, Link::Closed(_)) {
            let profile = saved.profile.clone();
            let (ask, mut asked) = tokio::sync::mpsc::unbounded_channel::<String>();
            let browser: BrowserOpener = Arc::new(move |page| {
                ask.send(page.to_string())
                    .map_err(|_| OidcError::BrowserLaunchFailed)
            });
            let opened = engine::run(async move { Connection::open(&profile, browser).await });
            saved.link = Link::Opening(Opening {
                _connecting: cx.spawn(async move |this, cx| {
                    let opened = opened.await;
                    this.update(cx, |this, cx| this.opened(ix, opened, cx)).ok();
                }),
                browser: cx.spawn(async move |this, cx| {
                    while let Some(page) = asked.recv().await {
                        this.update(cx, |this, cx| {
                            cx.open_url(&page);
                            if let Link::Opening(opening) = &mut this.saved[ix].link {
                                opening.page = Some(page.into());
                                cx.notify();
                            }
                        })
                        .ok();
                    }
                }),
                page: None,
            });
        } else {
            saved.link = Link::Closed(None);
            let id = ix.to_string();
            let children = format!("{id}/");
            let belongs = |node: &SharedString| **node == *id || node.starts_with(&children);
            self.expanded.retain(|node| !belongs(node));
            self.showing.take_if(|showing| belongs(&showing.node));
            self.rebuild_tree(cx);
        }
        cx.notify();
    }

    fn opened(&mut self, ix: usize, opened: Result<Connection, String>, cx: &mut Context<Self>) {
        let link = &mut self.saved[ix].link;
        let Link::Opening(opening) = std::mem::replace(link, Link::Closed(None)) else {
            return;
        };
        match opened {
            Ok(connection) => {
                *link = Link::Open(Open {
                    connection: Arc::new(connection),
                    _browser: opening.browser,
                    databases: Load::Failed("".into()),
                    collections: HashMap::new(),
                });
                let id: SharedString = ix.to_string().into();
                self.expanded.insert(id.clone());
                self.load(&id, cx);
            }
            Err(error) => *link = Link::Closed(Some(error.into())),
        }
        cx.notify();
    }

    /// Lists what an expanded row holds, unless it is listed already. A listing
    /// that failed is tried again.
    fn load(&mut self, id: &str, cx: &mut Context<Self>) {
        match Node::parse(id) {
            Node::Connection(ix) => {
                let Some(open) = self.open_mut(ix) else {
                    return;
                };
                if !matches!(open.databases, Load::Failed(_)) {
                    return;
                }
                let connection = open.connection.clone();
                let listed = engine::run(async move { connection.databases().await });
                open.databases = Load::Busy(cx.spawn(async move |this, cx| {
                    let listed = listed.await;
                    this.update(cx, |this, cx| {
                        if let Some(open) = this.open_mut(ix) {
                            open.databases = Load::from(listed);
                            this.rebuild_tree(cx);
                        }
                    })
                    .ok();
                }));
            }
            Node::Database(ix, database) => {
                let Some(open) = self.open_mut(ix) else {
                    return;
                };
                if !matches!(open.collections.get(database), None | Some(Load::Failed(_))) {
                    return;
                }
                let connection = open.connection.clone();
                let name = database.to_string();
                let listed = engine::run(async move { connection.collections(&name).await });
                let name = database.to_string();
                let task = cx.spawn(async move |this, cx| {
                    let listed = listed.await;
                    this.update(cx, |this, cx| {
                        if let Some(open) = this.open_mut(ix) {
                            let group = format!("{ix}/{name}/Collections");
                            open.collections.insert(name, Load::from(listed));
                            this.expanded.insert(group.into());
                            this.rebuild_tree(cx);
                        }
                    })
                    .ok();
                });
                open.collections
                    .insert(database.to_string(), Load::Busy(task));
            }
            _ => return,
        }
        self.rebuild_tree(cx);
    }

    /// Reads a collection's first documents, if `id` is a collection.
    fn show(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        let Node::Collection(ix, database, collection) = Node::parse(&id) else {
            return;
        };
        if self
            .showing
            .as_ref()
            .is_some_and(|showing| showing.node == id)
        {
            return;
        }
        let Some(open) = self.open_mut(ix) else {
            return;
        };
        let connection = open.connection.clone();
        let (database, collection) = (database.to_string(), collection.to_string());
        let title = format!("{database}.{collection}").into();
        let read =
            engine::run(async move { connection.first_documents(&database, &collection).await });
        let task = cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                if let Some(showing) = &mut this.showing {
                    showing.documents = Load::from(read.map(|page| {
                        cx.new(|cx| {
                            TableState::new(Documents::new(page), window, cx).sortable(false)
                        })
                    }));
                    cx.notify();
                }
            })
            .ok();
        });
        self.showing = Some(Showing {
            node: id,
            title,
            documents: Load::Busy(task),
        });
        cx.notify();
    }

    fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let items: Vec<TreeItem> = self
            .saved
            .iter()
            .enumerate()
            .filter_map(|(ix, saved)| {
                let Link::Open(open) = &saved.link else {
                    return None;
                };
                let id = ix.to_string();
                let children = open.databases.items(&id, |names| {
                    names
                        .iter()
                        .map(|name| self.database_item(&id, name, open))
                        .collect()
                });
                Some(self.folder(id, saved.row.name.clone(), children))
            })
            .collect();
        self.tree.update(cx, |tree, cx| {
            let selected = tree.selected_item().map(|item| item.id.clone());
            tree.set_items(items, cx);
            let ix = selected.and_then(|id| tree.index_of(&id));
            tree.set_selected_index(ix, cx);
        });
        cx.notify();
    }

    fn folder(
        &self,
        id: String,
        label: impl Into<SharedString>,
        children: Vec<TreeItem>,
    ) -> TreeItem {
        let expanded = self.expanded.contains(id.as_str());
        TreeItem::new(id, label)
            .folder(true)
            .expanded(expanded)
            .children(children)
    }

    fn database_item(&self, parent: &str, name: &str, open: &Open) -> TreeItem {
        let id = format!("{parent}/{name}");
        let children = match open.collections.get(name) {
            None => Vec::new(),
            Some(load) => load.items(&id, |collections| self.groups(&id, collections)),
        };
        self.folder(id, name.to_string(), children)
    }

    fn groups(&self, parent: &str, collections: &[CollectionInfo]) -> Vec<TreeItem> {
        let mut groups = [
            ("Collections", Vec::new()),
            ("Views", Vec::new()),
            ("System", Vec::new()),
        ];
        for collection in collections {
            let group = match collection.collection_type.as_str() {
                _ if collection.name.starts_with("system.") => 2,
                "view" => 1,
                _ => 0,
            };
            groups[group].1.push(collection.name.clone());
        }
        groups
            .into_iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(group, mut names)| {
                names.sort();
                let id = format!("{parent}/{group}");
                let label = format!("{group}, {}", names.len());
                let children = names
                    .into_iter()
                    .map(|name| TreeItem::new(format!("{id}/{name}"), name))
                    .collect();
                self.folder(id, label, children)
            })
            .collect()
    }

    fn render_sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        panel(cx)
            .w(px(280.))
            .flex_none()
            .child(
                Button::new("show-connections")
                    .ghost()
                    .m(px(8.))
                    .icon(IconName::Server)
                    .label("All connections")
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.showing = None;
                        this.tree
                            .update(cx, |tree, cx| tree.set_selected_index(None, cx));
                        cx.notify();
                    })),
            )
            .child(div().flex_1().min_h_0().px(px(6.)).pb(px(6.)).child(tree(
                &self.tree,
                |_, entry, _, _, cx| {
                    let item = entry.item();
                    let icon = match Node::parse(&item.id) {
                        _ if entry.is_disabled() => None,
                        Node::Connection(_) => Some(IconName::Server),
                        Node::Database(..) => Some(IconName::Database),
                        Node::Collection(..) if item.id.contains("/Views/") => Some(IconName::Eye),
                        Node::Collection(..) => Some(IconName::Layers),
                        Node::Other => Some(IconName::Folder),
                    };
                    let chevron = if entry.is_expanded() {
                        IconName::ChevronDown
                    } else {
                        IconName::ChevronRight
                    };
                    let muted = cx.theme().muted_foreground;
                    ListItem::new(item.id.clone())
                        .h(px(27.))
                        .py_0()
                        .px(px(6.))
                        .pl(px(6. + 13. * entry.depth() as f32))
                        .rounded(px(6.))
                        .text_size(px(13.))
                        .child(
                            h_flex()
                                .gap(px(6.))
                                .child(div().w(px(12.)).flex_none().when(
                                    entry.is_folder(),
                                    |slot| {
                                        slot.child(
                                            Icon::new(chevron).with_size(px(12.)).text_color(muted),
                                        )
                                    },
                                ))
                                .children(icon.map(|icon| {
                                    Icon::new(icon).with_size(px(14.)).text_color(muted)
                                }))
                                .child(
                                    div()
                                        .flex_1()
                                        .min_w_0()
                                        .truncate()
                                        .child(item.label.clone()),
                                ),
                        )
                },
            )))
    }

    fn render_connections(&self, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx)
                    .child(title("Connections"))
                    .child(div().text_color(muted).child(self.saved.len().to_string())),
            )
            .child(
                v_flex()
                    .id("connections")
                    .role(Role::List)
                    .aria_label("Connections")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(8.))
                    .children(
                        self.saved
                            .iter()
                            .enumerate()
                            .map(|(ix, saved)| render_row(ix, saved, cx)),
                    )
                    .when(self.saved.is_empty(), |list| {
                        list.child(
                            div()
                                .p(px(16.))
                                .text_color(muted)
                                .child("No saved connections yet."),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl<T> From<Result<T, String>> for Load<T> {
    fn from(result: Result<T, String>) -> Self {
        match result {
            Ok(value) => Load::Ready(value),
            Err(error) => Load::Failed(error.into()),
        }
    }
}

impl<T> Load<T> {
    /// The tree rows for this, or one row that says why there are none.
    fn items(&self, parent: &str, ready: impl FnOnce(&T) -> Vec<TreeItem>) -> Vec<TreeItem> {
        let note =
            |text: SharedString| vec![TreeItem::new(format!("{parent}//"), text).disabled(true)];
        match self {
            Load::Busy(_) => note("Loading".into()),
            Load::Failed(error) => note(error.clone()),
            Load::Ready(value) => {
                let items = ready(value);
                if items.is_empty() {
                    note("Empty".into())
                } else {
                    items
                }
            }
        }
    }
}

fn panel(cx: &App) -> gpui_kit::Div {
    v_flex().h_full().rounded(px(12.)).bg(cx.theme().group_box)
}

fn bar(cx: &App) -> gpui_kit::Div {
    h_flex()
        .h(px(52.))
        .flex_none()
        .px(px(16.))
        .gap(px(10.))
        .border_b_1()
        .border_color(cx.theme().border)
}

fn title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .truncate()
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

fn alert(id: impl Into<gpui_kit::ElementId>, error: &SharedString) -> impl IntoElement {
    div()
        .id(id)
        .role(Role::Alert)
        .aria_label(error.clone())
        .test_support()
        .text_color(danger_text())
        .child(error.clone())
}

fn render_documents(showing: &Showing, cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    let message = |text: SharedString| {
        div()
            .p(px(16.))
            .text_color(muted)
            .child(text)
            .into_any_element()
    };
    let (detail, body) = match &showing.documents {
        Load::Busy(_) => ("".into(), message("Reading documents".into())),
        Load::Failed(error) => (
            "".into(),
            div()
                .p(px(16.))
                .child(alert("documents-error", error))
                .into_any_element(),
        ),
        Load::Ready(table) => {
            let rows = table.read(cx).delegate().len();
            let detail: SharedString = match rows {
                1 => "1 document".into(),
                _ if rows as i64 == PAGE_SIZE => format!("First {rows} documents").into(),
                _ => format!("{rows} documents").into(),
            };
            let body = if rows == 0 {
                message("This collection is empty.".into())
            } else {
                DataTable::new(table).bordered(false).into_any_element()
            };
            (
                detail,
                div()
                    .id("documents")
                    .role(Role::Group)
                    .aria_label(format!("Documents in {}", showing.title))
                    .test_support()
                    .size_full()
                    .child(body)
                    .into_any_element(),
            )
        }
    };
    panel(cx)
        .flex_1()
        .min_w_0()
        .child(
            bar(cx)
                .child(title(showing.title.clone()))
                .child(div().flex_none().text_color(muted).child(detail)),
        )
        .child(div().flex_1().min_h_0().child(body))
        .into_any_element()
}

fn render_sign_in(ix: usize, page: SharedString, cx: &App) -> AnyElement {
    let text = "Finish signing in in your browser.";
    h_flex()
        .gap(px(12.))
        .child(
            div()
                .id(("sign-in", ix))
                .role(Role::Status)
                .aria_label(text)
                .test_support()
                .text_color(cx.theme().muted_foreground)
                .child(text),
        )
        .child(
            Button::new(("open-browser", ix))
                .link()
                .small()
                .label("Open browser again")
                .on_click(move |_, _, cx| cx.open_url(&page)),
        )
        .into_any_element()
}

fn render_row(ix: usize, saved: &Saved, cx: &Context<Workspace>) -> impl IntoElement {
    let theme = cx.theme();
    let row = &saved.row;
    let (action, label) = match saved.link {
        Link::Closed(_) => ("Connect", format!("Connect to {}", row.name)),
        Link::Opening(_) => ("Cancel", format!("Cancel connecting to {}", row.name)),
        Link::Open(_) => ("Disconnect", format!("Disconnect from {}", row.name)),
    };
    let line = h_flex()
        .h(px(54.))
        .gap(px(12.))
        .child(
            h_flex()
                .size(px(30.))
                .flex_none()
                .justify_center()
                .rounded(px(8.))
                .bg(row.color.opacity(0.16))
                .text_color(row.color)
                .child(Icon::new(IconName::Server).with_size(px(15.))),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(row.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child(row.hosts.clone()),
                ),
        )
        .child(div().w(px(200.)).truncate().child(row.topology.clone()))
        .child(
            div()
                .w(px(140.))
                .truncate()
                .text_color(theme.muted_foreground)
                .child(row.sign_in.clone()),
        )
        .child(
            div()
                .w(px(160.))
                .children(row.safeguard.clone().map(|safeguard| {
                    h_flex()
                        .gap(px(6.))
                        .child(Icon::new(IconName::ShieldCheck).with_size(px(13.)))
                        .child(safeguard)
                })),
        )
        // Not the button's own spinner, which would stop it taking the click.
        .child(
            div()
                .w(px(14.))
                .when(matches!(saved.link, Link::Opening(_)), |slot| {
                    slot.child(Spinner::new().small())
                }),
        )
        .child(
            Button::new(("connect", ix))
                .outline()
                .small()
                .w(px(96.))
                .label(action)
                .accessibility_label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, cx))),
        );
    let note = match &saved.link {
        Link::Closed(Some(error)) => Some(alert(("connect-error", ix), error).into_any_element()),
        Link::Opening(Opening {
            page: Some(page), ..
        }) => Some(render_sign_in(ix, page.clone(), cx)),
        _ => None,
    };
    v_flex()
        .id(("connection", ix))
        .role(Role::ListItem)
        .aria_label(row.label())
        .test_support()
        .flex_none()
        .px(px(10.))
        .rounded(px(8.))
        .hover(|style| style.bg(theme.list_hover))
        .child(line)
        .children(note.map(|note| div().pl(px(42.)).pb(px(10.)).child(note)))
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let any_open = self
            .saved
            .iter()
            .any(|saved| matches!(saved.link, Link::Open(_)));
        h_flex()
            .size_full()
            .gap(px(8.))
            .when(any_open, |row| row.child(self.render_sidebar(cx)))
            .child(match &self.showing {
                Some(showing) => render_documents(showing, cx),
                None => self.render_connections(cx),
            })
    }
}
