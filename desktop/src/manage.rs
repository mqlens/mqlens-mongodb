//! Managing an MQLens Server: who may use it, what it shares, and how it runs.

mod beside;
mod told;

use crate::document::unless_unsaved;
use crate::documents::Documents;
use crate::engine;
use crate::language::{known, t, tf};
use crate::workspace::{alert, bar, beside, panel, title};
use beside::{Beside, What};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    table::{DataTable, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, Role, SharedString, Subscription,
    Task, Window, div, px,
};
use mqlens_core::connect::Page as Rows;
use mqlens_core::server::console::{Console, Everything, day, role_of, when};
use mqlens_core::server::pb::mqlens::v1::{self as pb, AdminUser};
use mqlens_core::server::signed_in::{SignedIn, kind_name};
use std::rc::Rc;
use std::sync::Arc;

/// How many events are read, and how many when more are asked for.
const EVENTS: [i64; 2] = [500, 5000];
/// How many of them the overview shows.
const RECENT: usize = 8;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Overview,
    Connections,
    People,
    Access,
    SignIn,
    Audit,
    Servers,
    License,
    Settings,
}

const PAGES: [(Page, &str, &str, IconName); 9] = [
    (
        Page::Overview,
        "manage-overview",
        "Overview",
        IconName::LayoutDashboard,
    ),
    (
        Page::Connections,
        "manage-connections",
        "Connections",
        IconName::Server,
    ),
    (Page::People, "manage-people", "People", IconName::Users),
    (Page::Access, "manage-access", "Access", IconName::KeyRound),
    (
        Page::SignIn,
        "manage-sign-in",
        "Sign-in",
        IconName::FingerprintPattern,
    ),
    (
        Page::Audit,
        "manage-audit",
        "Audit log",
        IconName::ScrollText,
    ),
    (
        Page::Servers,
        "manage-servers",
        "Servers",
        IconName::Network,
    ),
    (
        Page::License,
        "manage-license",
        "License",
        IconName::BadgeCheck,
    ),
    (
        Page::Settings,
        "manage-settings",
        "Settings",
        IconName::Settings2,
    ),
];

pub struct ManageView {
    signed_in: Arc<SignedIn>,
    /// The server, as the user named it.
    name: SharedString,
    page: Page,
    /// Once they are read.
    console: Option<Arc<Console>>,
    all: Option<Everything>,
    limit: i64,
    /// The one request whose events are read instead of the latest.
    request: String,
    filter: Entity<InputState>,
    /// The rows that the filter finds, by their place in the full list.
    found: Vec<usize>,
    /// With the page and the rows it shows.
    table: Option<Table>,
    beside: Option<Beside>,
    /// The last write.
    done: String,
    error: Option<SharedString>,
    working: Option<Task<()>>,
    _reading: Task<()>,
    _filtering: Subscription,
}

/// A name and a width.
type Column = (&'static str, f32);

type Table = (
    Entity<TableState<Documents>>,
    (Page, Vec<Vec<String>>),
    Subscription,
);

pub struct Closed;

impl EventEmitter<Closed> for ManageView {}

/// Such as "3 events", in the chosen language.
fn count(count: usize, of: &str) -> String {
    known(&match count {
        1 => format!("1 {of}"),
        _ => format!("{count} {of}s"),
    })
}

/// Who a grant is for. Only a role is a word of ours, the others are names.
fn whom(all: &Everything, grant: &pb::ConnectionGrant) -> String {
    match grant.principal_type.as_str() {
        "role" => known(&all.whom(grant)),
        _ => all.whom(grant),
    }
}

/// An event in words, without touching the names in it.
fn tell(all: &Everything, event: &pb::AuditEvent) -> [String; 6] {
    let mut told = all.tell(event);
    if event.connection_id.is_empty() {
        told[2] = known(&told[2]);
    }
    told[5] = known(&told[5]);
    told
}

/// "not ready" as "Not ready", in the chosen language.
fn capital(word: &str) -> String {
    let mut letters = word.chars();
    let first = letters.next().into_iter().flat_map(char::to_uppercase);
    known(&first.chain(letters).collect::<String>())
}

impl ManageView {
    pub fn new(
        signed_in: Arc<SignedIn>,
        name: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| InputState::new(window, cx).placeholder(t("Search")));
        let filtering = cx.subscribe_in(&filter, window, |this, filter, event, window, cx| {
            let typed = filter.read(cx).value().trim().to_string();
            match event {
                InputEvent::Change if !this.request.is_empty() && typed != this.request => {
                    this.request.clear();
                    this.read(window, cx);
                }
                InputEvent::Change => {
                    this.show(window, cx);
                    cx.notify();
                }
                // The id of a request, which may be older than what was read.
                InputEvent::PressEnter { .. }
                    if this.page == Page::Audit
                        && typed.len() == 32
                        && typed.chars().all(|c| c.is_ascii_hexdigit()) =>
                {
                    this.request = typed;
                    this.read(window, cx);
                }
                _ => {}
            }
        });
        let mut this = Self {
            signed_in,
            name,
            page: Page::Overview,
            console: None,
            all: None,
            limit: EVENTS[0],
            request: String::new(),
            filter,
            found: Vec::new(),
            table: None,
            beside: None,
            done: String::new(),
            error: None,
            working: None,
            _reading: Task::ready(()),
            _filtering: filtering,
        };
        this.read(window, cx);
        this
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (signed_in, console) = (self.signed_in.clone(), self.console.clone());
        let (limit, request) = (self.limit, self.request.clone());
        let read = engine::run(async move {
            let console = match console {
                Some(console) => console,
                None => Arc::new(signed_in.console().await?),
            };
            let mut all = console.everything(limit).await?;
            if !request.is_empty() {
                all.events = console.events(limit, &request).await?;
            }
            Ok((console, all))
        });
        self._reading = cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                match read {
                    Ok((console, all)) => {
                        (this.console, this.all) = (Some(console), Some(all));
                        this.show(window, cx);
                    }
                    Err(error) => {
                        // What was read before is not so any more.
                        (this.all, this.table, this.beside) = (None, None, None);
                        this.error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        });
    }

    /// Columns with their widths, and the rows, of a page that is a table.
    fn rows(&self) -> Option<(Vec<Column>, Vec<Vec<String>>)> {
        let all = self.all.as_ref()?;
        Some(match self.page {
            Page::Connections => {
                let columns = [
                    (t("Name"), 220.),
                    (t("Type"), 130.),
                    (t("Tags"), 180.),
                    (t("Shares"), 80.),
                    (t("Added"), 110.),
                ];
                let row = |one: &mqlens_core::server::pb::mqlens::v1::AdminConnection| {
                    let shares = all.grants.iter().filter(|to| to.connection_id == one.id);
                    vec![
                        one.name.clone(),
                        known(&kind_name(&one.deployment_kind)),
                        one.tags.join(", "),
                        shares.count().to_string(),
                        day(one.created_at),
                    ]
                };
                (columns.into(), all.connections.iter().map(row).collect())
            }
            Page::People => {
                let columns = [
                    (t("Email"), 260.),
                    (t("Role"), 110.),
                    (t("Signs in with"), 180.),
                    (t("Status"), 100.),
                ];
                let row = |person: &AdminUser| {
                    let status = match person.status.as_str() {
                        "disabled" => t("Inactive").into(),
                        status => capital(status),
                    };
                    vec![
                        match self.is_me(person) {
                            true => tf("{name} (you)", &[("name", &person.email)]),
                            false => person.email.clone(),
                        },
                        capital(role_of(person)),
                        self.ways(person).join(", "),
                        status,
                    ]
                };
                (columns.into(), all.people.iter().map(row).collect())
            }
            Page::SignIn => {
                let columns = [(t("Name"), 180.), (t("Issuer"), 320.), (t("People"), 80.)];
                let providers = all.providers.iter().flatten().map(|one| {
                    let people = all.people.iter();
                    let people = people.filter(|who| who.oidc_provider_ids.contains(&one.id));
                    let name = one.settings.as_ref().map(|it| it.name.clone());
                    let people = people.count().to_string();
                    vec![name.unwrap_or_default(), one.issuer.clone(), people]
                });
                (columns.into(), providers.collect())
            }
            Page::Audit | Page::Overview => {
                let columns = [
                    (t("Time"), 160.),
                    (t("Person"), 200.),
                    (t("Connection"), 150.),
                    (t("Operation"), 150.),
                    (t("Target"), 200.),
                    (t("Result"), 80.),
                ];
                let shown = match self.page {
                    Page::Overview => RECENT,
                    _ => usize::MAX,
                };
                let events = all.events.iter().take(shown);
                (
                    columns.into(),
                    events.map(|event| tell(all, event).into()).collect(),
                )
            }
            Page::Servers => {
                let columns = [
                    (t("Address"), 240.),
                    (t("Role"), 100.),
                    (t("Status"), 110.),
                    (t("Version"), 90.),
                    (t("Running since"), 170.),
                ];
                let servers = all.servers.iter().flatten().map(|one| {
                    let address = match (one.address.as_str(), one.this_node) {
                        ("", _) => t("This server").into(),
                        (address, true) => tf("{name} (this one)", &[("name", address)]),
                        (address, false) => address.into(),
                    };
                    let since = match one.started_at {
                        0 => String::new(),
                        at => when(at / 1000),
                    };
                    let (role, status) = (capital(&one.role), capital(&one.status));
                    vec![address, role, status, one.version.clone(), since]
                });
                (columns.into(), servers.collect())
            }
            Page::Access | Page::License | Page::Settings => return None,
        })
    }

    /// Lists what the filter finds.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some((columns, rows)) = self.rows() else {
            self.table = None;
            return;
        };
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let of_request = |ix: usize| {
            let event = self.all.as_ref().and_then(|all| all.events.get(ix));
            self.page == Page::Audit && event.is_some_and(|event| event.correlation_id == filter)
        };
        let finds = |row: &[String]| row.iter().any(|cell| cell.to_lowercase().contains(&filter));
        let (found, rows): (Vec<usize>, Vec<_>) = rows
            .into_iter()
            .enumerate()
            .filter(|(ix, row)| finds(row) || of_request(*ix))
            .unzip();
        self.found = found;
        let shows = (self.page, rows);
        // Read again with nothing new: what is selected and scrolled to stays.
        if self.table.as_ref().is_some_and(|(_, now, _)| *now == shows) {
            return;
        }
        let (columns, widths): (Vec<_>, Vec<_>) = columns.into_iter().unzip();
        let page = Rows {
            columns: columns.into_iter().map(String::from).collect(),
            rows: shows.1.clone(),
            documents: Vec::new(),
            more: false,
        };
        let table = cx.new(|cx| {
            TableState::new(Documents::new(page).widths(&widths), window, cx).sortable(false)
        });
        let select = cx.subscribe_in(&table, window, |this, _, event, window, cx| {
            if let TableEvent::SelectRow(row) = event
                && let Some(ix) = this.found.get(*row).copied()
            {
                this.change(window, cx, move |this, window, cx| {
                    let what = this.what(ix);
                    this.open(what, window, cx);
                });
            }
        });
        self.table = Some((table, shows, select));
    }

    fn what(&self, ix: usize) -> Option<What> {
        let all = self.all.as_ref()?;
        match self.page {
            Page::People => all.people.get(ix).cloned().map(What::Person),
            Page::Connections => all.connections.get(ix).cloned().map(What::Connection),
            Page::SignIn => {
                let providers = all.providers.as_ref().ok()?;
                providers
                    .get(ix)
                    .cloned()
                    .map(|one| What::Provider(Some(one)))
            }
            Page::Audit | Page::Overview => all.events.get(ix).cloned().map(What::Event),
            _ => None,
        }
    }

    fn is_me(&self, person: &AdminUser) -> bool {
        let console = self.console.as_ref();
        console.is_some_and(|console| console.me.user_id == person.id)
    }

    fn is_owner(&self) -> bool {
        self.console
            .as_ref()
            .is_some_and(|console| console.is_owner())
    }

    /// The providers, by id and name.
    fn providers(&self) -> Vec<(String, String)> {
        let providers = self
            .all
            .iter()
            .flat_map(|all| all.providers.iter().flatten());
        let named = providers.map(|one| {
            let name = one.settings.as_ref().map(|it| it.name.clone());
            (one.id.clone(), name.unwrap_or_default())
        });
        named.collect()
    }

    /// What a person signs in with.
    fn ways(&self, person: &AdminUser) -> Vec<String> {
        let password = (person.kind == "local").then(|| t("Password").into());
        let providers = self.providers().into_iter();
        let linked = providers.filter(|(id, _)| person.oidc_provider_ids.contains(id));
        password
            .into_iter()
            .chain(linked.map(|(_, name)| name))
            .collect()
    }

    pub fn is_changed(&self, cx: &App) -> bool {
        self.working.is_some() || self.beside.as_ref().is_some_and(|one| one.is_changed(cx))
    }

    /// Goes on with `then`, which leaves what is beside the list.
    fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let unsaved = self.is_changed(cx);
        unless_unsaved(self, unsaved, window, cx, move |this, window, cx| {
            // A write that has begun is seen through.
            if this.working.is_none() {
                this.error = None;
                then(this, window, cx);
                cx.notify();
            }
        });
    }

    fn turn_to(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.change(window, cx, move |this, window, cx| {
            this.page = page;
            this.beside = None;
            this.done.clear();
            this.request.clear();
            this.limit = EVENTS[0];
            this.filter
                .update(cx, |filter, cx| filter.set_value("", window, cx));
            this.show(window, cx);
            this.read(window, cx);
        });
    }

    fn ask(
        &mut self,
        [question, about, yes]: [String; 3],
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let (this, then) = (cx.entity(), Rc::new(then));
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (this, then) = (this.clone(), then.clone());
            dialog
                .confirm()
                .title(question.clone())
                .description(about.clone())
                .ok_text(yes.clone())
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    this.update(cx, |this, cx| then(this, window, cx));
                    true
                })
        });
    }

    /// Runs `work`, unless other work goes on, and then `then`.
    fn work<T: Send + 'static, F: Future<Output = Result<T, String>> + Send + 'static>(
        &mut self,
        work: impl FnOnce(Arc<Console>) -> F,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let Some(console) = self.console.clone().filter(|_| self.working.is_none()) else {
            return;
        };
        let work = engine::run(work(console));
        self.error = None;
        self.done.clear();
        self.working = Some(cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                this.working = None;
                match done {
                    Ok(done) => then(this, done, window, cx),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Runs `work` and reads all again. `did` tells what it was.
    fn write<F: Future<Output = Result<(), String>> + Send + 'static>(
        &mut self,
        did: String,
        work: impl FnOnce(Arc<Console>) -> F,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.work(work, window, cx, move |this, (), window, cx| {
            this.beside = None;
            this.done = did;
            this.read(window, cx);
        });
    }

    fn summary(&self) -> SharedString {
        let Some(all) = &self.all else {
            return match self.error {
                Some(_) => "".into(),
                None => t("Reading").into(),
            };
        };
        let of = |found: usize, all: &str| {
            tf(
                "{done} of {total}",
                &[("done", &found.to_string()), ("total", all)],
            )
        };
        let (total, what) = match self.page {
            Page::Connections => (all.connections.len(), "connection"),
            Page::SignIn => (all.providers.iter().flatten().count(), "identity provider"),
            Page::Audit => (all.events.len(), "event"),
            Page::Servers => (all.servers.iter().flatten().count(), "server"),
            Page::People => (all.people.len(), "person"),
            _ => (0, ""),
        };
        let text = match self.page {
            Page::Overview => {
                let people = count(all.people.len(), "account");
                format!("{}, {people}", count(all.connections.len(), "connection"))
            }
            Page::Access => t("What someone can do once inside comes from their role. Changes are saved as you make them.")
                .into(),
            Page::Settings => match &all.settings {
                Ok(settings) => tf("Version {version}", &[("version", &settings.server_version)]),
                Err(_) => String::new(),
            },
            Page::License => String::new(),
            Page::People if self.found.len() < total => of(self.found.len(), &total.to_string()),
            Page::People => match &all.license {
                Ok(license) => {
                    let seats = seats(license.seats_used, license.seats_limit);
                    tf("{count} seats in use", &[("count", &seats)])
                },
                Err(_) => count(total, "account"),
            },
            _ if self.found.len() < total => {
                of(self.found.len(), &count(total, what))
            }
            Page::Audit if total as i64 == self.limit => tf("The latest {count} events", &[("count", &total.to_string())]),
            _ => count(total, what),
        };
        format!("{}{text}", self.done).into()
    }

    /// Why the page has nothing to show.
    fn lacks(&self) -> Option<SharedString> {
        let all = self.all.as_ref()?;
        let why = match self.page {
            Page::SignIn => all.providers.as_ref().err(),
            Page::Servers => all.servers.as_ref().err(),
            Page::License => all.license.as_ref().err(),
            Page::Settings => all.settings.as_ref().err(),
            _ => None,
        };
        why.map(|why| why.clone().into())
    }

    fn render_nav(&self, cx: &Context<Self>) -> impl IntoElement {
        let all = self.all.as_ref();
        let counted = |page| {
            all.and_then(|all| match page {
                Page::Connections => Some(all.connections.len()),
                Page::People => Some(all.people.len()),
                Page::SignIn => all.providers.as_ref().ok().map(Vec::len),
                Page::Servers => all.servers.as_ref().ok().map(Vec::len),
                _ => None,
            })
        };
        let muted = cx.theme().muted_foreground;
        let part = |name: &'static str| {
            div()
                .px(px(8.))
                .pt(px(12.))
                .pb(px(4.))
                .text_color(muted)
                .child(name)
        };
        let to = |(page, id, name, icon): (Page, &'static str, &'static str, IconName)| {
            Button::new(id)
                .ghost()
                .justify_start()
                .icon(icon)
                .label(known(name))
                .selected(self.page == page)
                // Also without a count, it keeps the name at the left.
                .child(
                    div()
                        .flex_1()
                        .text_right()
                        .text_color(muted)
                        .children(counted(page).map(|count| count.to_string())),
                )
                .on_click(cx.listener(move |this, _, window, cx| this.turn_to(page, window, cx)))
        };
        let (tenant, this_server) = PAGES.split_at(6);
        panel(cx)
            .w(px(220.))
            .flex_none()
            .p(px(8.))
            .gap(px(2.))
            .child(
                Button::new("leave-manage")
                    .ghost()
                    .justify_start()
                    .icon(IconName::ArrowLeft)
                    .label(t("My connections"))
                    .child(div().flex_1())
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.change(window, cx, |_, _, cx| cx.emit(Closed))
                    })),
            )
            .child(part(t("Manage")))
            .children(tenant.iter().cloned().map(to))
            .child(part(t("This server")))
            .children(this_server.iter().cloned().map(to))
    }

    fn render_buttons(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let busy = self.working.is_some() || self.all.is_none();
        let add = |name: &'static str| {
            Button::new("manage-add")
                .primary()
                .small()
                .icon(IconName::Plus)
                .label(name)
                .disabled(busy || self.lacks().is_some())
        };
        let button = match self.page {
            Page::Connections => {
                Some(add(t("Add connection")).on_click(self.opens(|_| What::NewConnection, cx)))
            }
            Page::People => {
                Some(add(t("Add person")).on_click(self.opens(|_| What::NewPerson, cx)))
            }
            Page::SignIn => {
                Some(add(t("Add provider")).on_click(self.opens(|_| What::Provider(None), cx)))
            }
            Page::Access => {
                let first = |this: &Self| {
                    let first = this.all.as_ref().and_then(|all| all.connections.first());
                    What::Share(first.map(|one| one.id.clone()).unwrap_or_default())
                };
                Some(add(t("Share a connection")).on_click(self.opens(first, cx)))
            }
            Page::Audit => Some(
                Button::new("manage-export")
                    .outline()
                    .small()
                    .icon(IconName::Download)
                    .label(t("Export"))
                    .disabled(busy || self.found.is_empty())
                    .on_click(cx.listener(|this, _, window, cx| this.export(window, cx))),
            ),
            Page::License if self.is_owner() => Some(
                Button::new("manage-install")
                    .outline()
                    .small()
                    .icon(IconName::Upload)
                    .label(t("Install a license file"))
                    .disabled(busy || self.lacks().is_some())
                    .on_click(cx.listener(|this, _, window, cx| this.install(window, cx))),
            ),
            Page::Settings => Some(
                Button::new("manage-copy")
                    .outline()
                    .small()
                    .icon(IconName::Copy)
                    .label(t("Copy all"))
                    .disabled(busy || self.lacks().is_some())
                    .on_click(cx.listener(|this, _, _, cx| this.copy_settings(cx))),
            ),
            _ => None,
        };
        let more = self.page == Page::Audit
            && self.limit == EVENTS[0]
            && self.request.is_empty()
            && self
                .all
                .as_ref()
                .is_some_and(|all| all.events.len() as i64 == self.limit);
        h_flex()
            .flex_none()
            .gap(px(8.))
            .when(more, |this| {
                this.child(
                    Button::new("manage-more")
                        .ghost()
                        .small()
                        .label(t("Read more"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.limit = EVENTS[1];
                            this.read(window, cx);
                        })),
                )
            })
            .child(
                Button::new("manage-again")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .accessibility_label(t("Read again"))
                    .tooltip(t("Read again"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.done.clear();
                        this.change(window, cx, |this, window, cx| {
                            this.beside = None;
                            this.read(window, cx)
                        })
                    })),
            )
            .children(button)
    }

    fn opens(
        &self,
        what: impl Fn(&Self) -> What + Copy + 'static,
        cx: &Context<Self>,
    ) -> impl Fn(&gpui_kit::ClickEvent, &mut Window, &mut App) + 'static {
        cx.listener(move |this, _, window, cx| {
            this.change(window, cx, move |this, window, cx| {
                let what = what(this);
                this.open(Some(what), window, cx)
            })
        })
    }

    fn render_table(&self) -> AnyElement {
        let table = self.table.as_ref();
        let table = table.map(|(table, ..)| DataTable::new(table).bordered(false));
        div().flex_1().min_h_0().children(table).into_any_element()
    }
}

/// "3 of 25", or "3" where there is no limit.
fn seats(used: i64, limit: i64) -> String {
    match limit {
        0 => used.to_string(),
        _ => tf(
            "{done} of {total}",
            &[("done", &used.to_string()), ("total", &limit.to_string())],
        ),
    }
}

impl Render for ManageView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.summary();
        let name = PAGES.iter().find(|(page, ..)| *page == self.page);
        let name = name.map(|(_, _, name, _)| known(name)).unwrap_or_default();
        let failed = self.error.as_ref().filter(|_| self.beside.is_none());
        let filters = matches!(
            self.page,
            Page::Connections | Page::People | Page::Access | Page::Audit
        );
        let lacks = self.lacks();
        let main = panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(format!("{name}, {}", self.name)))
                    .child(self.render_buttons(cx)),
            )
            .children(failed.map(|error| div().p(px(16.)).child(alert("manage-error", error))))
            .children(
                lacks
                    .as_ref()
                    .map(|why| div().p(px(16.)).child(alert("manage-lacks", why))),
            )
            .when(filters && self.all.is_some(), |this| {
                this.child(
                    div().flex_none().px(px(16.)).py(px(10.)).child(
                        Input::new(&self.filter)
                            .id("manage-filter")
                            .aria_label(t("Search")),
                    ),
                )
            })
            .child(match self.page {
                _ if self.all.is_none() || lacks.is_some() => div().flex_1().into_any_element(),
                Page::Access => self.render_access(cx),
                Page::Overview => self.render_overview(cx),
                Page::License => self.render_license(cx),
                Page::Settings => self.render_settings(cx),
                _ => self.render_table(),
            })
            .child(
                h_flex()
                    .h(px(42.))
                    .flex_none()
                    .px(px(16.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .id("manage-summary")
                            .role(Role::Status)
                            .aria_label(summary.clone())
                            .test_support()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    ),
            );
        let open = self.render_beside(cx);
        h_flex()
            .size_full()
            .gap(px(8.))
            .child(self.render_nav(cx))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(beside(main, open, window)),
            )
    }
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_license_without_a_limit_tells_only_what_is_used() {
        assert_eq!(super::seats(3, 25), "3 of 25");
        assert_eq!(super::seats(5, 0), "5");
    }
}
