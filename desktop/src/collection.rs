//! One collection: a query, and a page of the documents it finds.

use crate::completion::{Completion, Known};
use crate::document::{DocumentEvent, DocumentView, Place, unless_unsaved};
use crate::document_tree::{DocumentTree, OpenDocument};
use crate::documents::Documents;
use crate::engine;
use crate::highlight;
use crate::indexes::IndexesView;
use crate::many::{ManyEvent, ManyView};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{
        Editor, EditorState, Enter, IndentInline, Input, InputEvent, InputState, OutdentInline,
    },
    menu::{DropdownMenu as _, PopupMenuItem},
    table::{DataTable, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Entity, Focusable as _, IntoElement, Role, SharedString,
    Subscription, Task, Window, div, px,
};
use mqlens_core::complete::{Place as Kind, ids_in_filter};
use mqlens_core::connect::Find;
use mqlens_core::edit::Opened;
use mqlens_core::query_text::{Document, leaves_out_g, to_text};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq)]
enum ShownAs {
    Table,
    Tree,
    Json,
}

pub struct CollectionView {
    place: Place,
    filter: Entity<EditorState>,
    sort: Entity<EditorState>,
    fields: Entity<EditorState>,
    skip: Entity<InputState>,
    known: Known,
    /// How many documents a page has.
    size: usize,
    /// How many documents the first page leaves out.
    start: u64,
    /// The query the pages belong to, which may not be what is typed now.
    query: Find,
    page: Option<Page>,
    error: Option<SharedString>,
    /// How many documents the query finds, once known.
    count: Option<u64>,
    shown_as: ShownAs,
    running: Option<Task<()>>,
    beside: Option<Beside>,
    /// On show instead of the documents.
    indexes: Option<Entity<IndexesView>>,
    /// What a change to many documents did, or what running left out.
    done: Option<SharedString>,
    _opening: Task<()>,
    _counting: Task<()>,
    _enter: ([Subscription; 3], Subscription),
}

/// What is open beside the results.
enum Beside {
    Document(Entity<DocumentView>),
    Many(Entity<ManyView>),
}

struct Page {
    /// Where the first page began.
    start: u64,
    skip: u64,
    more: bool,
    table: Entity<TableState<Documents>>,
    documents: Rc<[Document]>,
    _select: Subscription,
    tree: Option<(Entity<DocumentTree>, Subscription)>,
    /// Written when first looked at.
    json: Option<Entity<EditorState>>,
}

impl CollectionView {
    pub fn new(place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let known = Known::default();
        let mut input = |place, placeholder: &'static str| {
            cx.new(|cx| {
                let mut input = EditorState::new(window, cx)
                    .line_number(false)
                    .folding(false)
                    .indent_guides(false)
                    .soft_wrap(false)
                    .submit_on_enter(true)
                    .placeholder(placeholder);
                input.set_highlighter_factory(highlight::factory(), cx);
                input.lsp_mut().completion_provider = Some(Rc::new(Completion {
                    place,
                    known: known.clone(),
                }));
                input
            })
        };
        let filter = input(Kind::Filter, "{ field: value }");
        let sort = input(Kind::Sort, "{ field: -1 }");
        let fields = input(Kind::Shown, "{ field: 1 }");
        let skip = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0")
                .validate(|typed, _| typed.is_empty() || typed.parse::<u32>().is_ok())
        });
        let skipped = cx.subscribe_in(&skip, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.run(window, cx);
            }
        });
        let enter = [&filter, &sort, &fields].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.run(window, cx);
                }
            })
        });
        let mut this = Self {
            place,
            filter,
            sort,
            fields,
            skip,
            known,
            size: 50,
            start: 0,
            query: Find::default(),
            page: None,
            error: None,
            count: None,
            shown_as: ShownAs::Table,
            running: None,
            beside: None,
            indexes: None,
            done: None,
            _opening: Task::ready(()),
            _counting: Task::ready(()),
            _enter: (enter, skipped),
        };
        this.run(window, cx);
        this
    }

    /// Runs what is typed, from its first page.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let filter = self.filter.read(cx).value();
        if let Some(filter) = ids_in_filter(&filter, &self.known.borrow()) {
            self.filter
                .update(cx, |input, cx| input.set_value(filter, window, cx));
        }
        let typed = |input: &Entity<EditorState>| input.read(cx).value();
        match Find::read(
            &typed(&self.filter),
            &typed(&self.sort),
            &typed(&self.fields),
        ) {
            Ok(query) => {
                self.query = query;
                self.done = leaves_out_g(&typed(&self.filter))
                    .then(|| "MongoDB has no pattern flag g, so it was left out.".into());
                self.start = self.skip.read(cx).value().parse().unwrap_or(0);
                self.start_count(cx);
                self.read(self.start, window, cx);
            }
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
            }
        }
    }

    fn start_count(&mut self, cx: &mut Context<Self>) {
        let place = self.place.clone();
        let query = self.query.clone();
        let count = engine::run(async move {
            let Place {
                connection,
                database,
                collection,
                ..
            } = &place;
            connection.count(database, collection, &query).await
        });
        self.count = None;
        self._counting = cx.spawn(async move |this, cx| {
            // Without a count the pages still work, so a failure says nothing.
            let count = count.await.ok();
            this.update(cx, |this, cx| {
                this.count = count;
                cx.notify();
            })
            .ok();
        });
    }

    fn read(&mut self, skip: u64, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place.clone();
        let (query, size, start) = (self.query.clone(), self.size, self.start);
        let skip = skip.max(start);
        let read = engine::run(async move {
            let Place {
                connection,
                database,
                collection,
                ..
            } = &place;
            connection
                .find(database, collection, &query, skip, size)
                .await
        });
        self.error = None;
        self.running = Some(cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                this.running = None;
                this.page = None;
                match read {
                    Ok(mut page) => {
                        let documents: Rc<[_]> = std::mem::take(&mut page.documents).into();
                        for document in documents.iter() {
                            this.known.borrow_mut().learn(document);
                        }
                        let more = page.more;
                        let table = cx.new(|cx| {
                            TableState::new(Documents::new(page), window, cx).sortable(false)
                        });
                        let select =
                            cx.subscribe_in(&table, window, |this, _, event, window, cx| {
                                if let TableEvent::SelectRow(row) = event {
                                    this.open_row(*row, window, cx);
                                }
                            });
                        this.page = Some(Page {
                            start,
                            skip,
                            more,
                            documents,
                            table,
                            _select: select,
                            tree: None,
                            json: None,
                        });
                        this.fill_view(window, cx);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Makes what the chosen view shows, if this page has not been shown so yet.
    fn fill_view(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else { return };
        match self.shown_as {
            ShownAs::Tree if page.tree.is_none() => {
                let (documents, skip) = (page.documents.clone(), page.skip);
                let tree = cx.new(|cx| DocumentTree::new(documents, skip, cx));
                let open = cx.subscribe_in(&tree, window, |this, _, event, window, cx| {
                    let OpenDocument(row) = event;
                    this.open_row(*row, window, cx);
                });
                page.tree = Some((tree, open));
            }
            ShownAs::Json if page.json.is_none() => {
                let texts: Vec<String> = page.documents.iter().map(to_text).collect();
                page.json = Some(cx.new(|cx| {
                    let mut json = EditorState::new(window, cx)
                        .soft_wrap(false)
                        .default_value(texts.join("\n"));
                    json.set_highlighter_factory(highlight::factory(), cx);
                    json
                }));
            }
            _ => {}
        }
    }

    pub fn is_unsaved(&self, cx: &App) -> bool {
        let indexes = self.indexes.as_ref();
        if indexes.is_some_and(|indexes| indexes.read(cx).is_changed(cx)) {
            return true;
        }
        match &self.beside {
            Some(Beside::Document(document)) => document.read(cx).is_changed(cx),
            Some(Beside::Many(many)) => many.read(cx).is_changed(cx),
            None => false,
        }
    }

    fn show_indexes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.is_unsaved(cx);
        unless_unsaved(self, unsaved, window, cx, |this, window, cx| {
            let place = this.place.clone();
            let indexes = cx.new(|cx| IndexesView::new(place, window, cx));
            cx.subscribe(&indexes, |this, _, _, cx| {
                this.indexes = None;
                cx.notify();
            })
            .detach();
            this._opening = Task::ready(());
            this.beside = None;
            this.indexes = Some(indexes);
            cx.notify();
        });
    }

    fn open_row(&mut self, row: usize, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.is_unsaved(cx);
        unless_unsaved(self, unsaved, window, cx, move |this, window, cx| {
            let Some(row) = this.page.as_ref().and_then(|page| page.documents.get(row)) else {
                return;
            };
            let (place, query, row) = (this.place.clone(), this.query.clone(), row.clone());
            let opened = engine::run(async move {
                let Place {
                    connection,
                    database,
                    collection,
                    ..
                } = &place;
                connection
                    .open_document(database, collection, &query, &row)
                    .await
            });
            this._opening = cx.spawn_in(window, async move |this, cx| {
                let opened = opened.await;
                this.update_in(cx, |this, window, cx| match opened {
                    Ok(opened) => this.show_document(Some(opened), window, cx),
                    Err(error) => {
                        this.beside = None;
                        this.error = Some(error.into());
                        cx.notify();
                    }
                })
                .ok();
            });
        });
    }

    fn insert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.is_unsaved(cx);
        unless_unsaved(self, unsaved, window, cx, |this, window, cx| {
            this.show_document(None, window, cx)
        });
    }

    fn show_document(
        &mut self,
        opened: Option<Opened>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (place, known) = (self.place.clone(), self.known.clone());
        let document = cx.new(|cx| DocumentView::new(place, opened, known, window, cx));
        cx.subscribe_in(&document, window, |this, _, event, window, cx| {
            this.beside = None;
            if matches!(event, DocumentEvent::Written) {
                let skip = this.page.as_ref().map_or(0, |page| page.skip);
                this.start_count(cx);
                this.read(skip, window, cx);
            }
            cx.notify();
        })
        .detach();
        self.error = None;
        self._opening = Task::ready(());
        self.beside = Some(Beside::Document(document));
        self.done = None;
        cx.notify();
    }

    fn change_many(&mut self, deletes: bool, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.is_unsaved(cx);
        unless_unsaved(self, unsaved, window, cx, move |this, window, cx| {
            // The query that ran, not what has been typed since.
            let (place, query, known) =
                (this.place.clone(), this.query.clone(), this.known.clone());
            let many = cx.new(|cx| ManyView::new(place, query, deletes, known, window, cx));
            cx.subscribe_in(&many, window, |this, _, event, window, cx| {
                this.beside = None;
                if let ManyEvent::Done(done) = event {
                    this.done = Some(done.clone());
                    this.start_count(cx);
                    this.read(this.start, window, cx);
                }
                cx.notify();
            })
            .detach();
            this.error = None;
            this.done = None;
            this._opening = Task::ready(());
            this.beside = Some(Beside::Many(many));
            cx.notify();
        });
    }

    fn summary(&self) -> SharedString {
        let Some(page) = &self.page else {
            let reading = self.running.is_some();
            return if reading { "Reading documents" } else { "" }.into();
        };
        let shown = page.documents.len() as u64;
        if shown == 0 {
            if page.skip > 0 {
                return format!("Nothing after the first {}", page.skip).into();
            }
            return if self.query == Find::default() {
                "This collection is empty"
            } else {
                "No documents match"
            }
            .into();
        }
        let (first, last) = (page.skip + 1, page.skip + shown);
        let range = if first == last {
            format!("Showing {first}")
        } else {
            format!("Showing {first} to {last}")
        };
        // The last page knows better than a count, which may be an estimate.
        let total = if page.more {
            self.count.filter(|count| *count > last)
        } else {
            Some(last)
        };
        match total {
            Some(total) => format!("{range} of {total}").into(),
            None => range.into(),
        }
    }

    fn render_query(&self, window: &Window, cx: &Context<Self>) -> impl IntoElement {
        let mono = &cx.theme().mono_font_family;
        let input = |id: &'static str, name: &'static str, state: &Entity<EditorState>| {
            h_flex()
                .flex_1()
                .min_w_0()
                .gap(px(10.))
                .child(
                    div()
                        .w(px(42.))
                        .flex_none()
                        .text_color(cx.theme().muted_foreground)
                        .child(name),
                )
                .child(
                    // An editor, for the suggestions, but one line high.
                    div()
                        .id(id)
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .capture_action({
                            let state = state.clone();
                            move |_: &IndentInline, window, cx| {
                                if !state.read(cx).completion_menu_state().open {
                                    cx.stop_propagation();
                                    window.focus_next(cx);
                                }
                            }
                        })
                        .capture_action(|_: &OutdentInline, window, cx| {
                            cx.stop_propagation();
                            window.focus_prev(cx);
                        })
                        .capture_action(cx.listener(|this, enter: &Enter, window, cx| {
                            if enter.shift {
                                cx.stop_propagation();
                                this.run(window, cx);
                            }
                        }))
                        .child(
                            Editor::new(state)
                                .on_paste({
                                    let state = state.clone();
                                    move |pasted, window, cx| {
                                        let Some(text) = pasted.text() else {
                                            return false;
                                        };
                                        let line =
                                            text.replace("\r\n", " ").replace(['\r', '\n'], " ");
                                        state.update(cx, |state, cx| {
                                            state.replace(line, window, cx)
                                        });
                                        true
                                    }
                                })
                                // An editor shows no focus of its own.
                                .when(state.focus_handle(cx).is_focused(window), |editor| {
                                    editor.border_color(cx.theme().ring)
                                })
                                .aria_label(name)
                                .font_family(mono.clone())
                                .small()
                                .text_size(px(12.5))
                                .h(px(28.)),
                        ),
                )
        };
        v_flex()
            .flex_none()
            .p(px(16.))
            .gap(px(10.))
            .child(
                h_flex()
                    .gap(px(10.))
                    .child(input("filter", "Filter", &self.filter))
                    .child(
                        Button::new("run")
                            .primary()
                            .icon(IconName::Play)
                            .label("Run")
                            .loading(self.running.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(20.))
                    .child(input("sort", "Sort", &self.sort))
                    .child(input("fields", "Fields", &self.fields))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(10.))
                            .child(div().text_color(cx.theme().muted_foreground).child("Skip"))
                            .child(
                                div().w(px(90.)).child(
                                    Input::new(&self.skip)
                                        .id("skip")
                                        .aria_label("Skip")
                                        .text_size(px(12.5))
                                        .font_family(mono.clone()),
                                ),
                            ),
                    ),
            )
            .children(
                self.error
                    .as_ref()
                    .map(|error| alert("documents-error", error)),
            )
            .children(self.done.as_ref().map(|done| {
                div()
                    .id("many-done")
                    .role(Role::Status)
                    .aria_label(done.clone())
                    .test_support()
                    .child(done.clone())
            }))
    }

    fn render_views(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = |id: &'static str, name: &'static str, icon, shown_as: ShownAs| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .label(name)
                .selected(self.shown_as == shown_as)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.shown_as = shown_as;
                    this.fill_view(window, cx);
                    cx.notify();
                }))
        };
        h_flex()
            .flex_none()
            .gap(px(4.))
            .child(view(
                "view-table",
                "Table",
                IconName::Table2,
                ShownAs::Table,
            ))
            .child(view("view-tree", "Tree", IconName::ListTree, ShownAs::Tree))
            .child(view("view-json", "JSON", IconName::Braces, ShownAs::Json))
    }

    fn render_writes(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.place.connection.is_read_only() {
            let text = "Writes are blocked";
            return Some(
                h_flex()
                    .id("writes-blocked")
                    .role(Role::Status)
                    .aria_label(text)
                    .test_support()
                    .gap(px(6.))
                    .text_color(cx.theme().muted_foreground)
                    .child(Icon::new(IconName::Lock).small())
                    .child(text)
                    .into_any_element(),
            );
        }
        let view = cx.weak_entity();
        self.place.writable.then(|| {
            h_flex()
                .gap(px(8.))
                .child(
                    Button::new("change-many")
                        .outline()
                        .small()
                        .label("Change many")
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, _| {
                            let items = [("Update many", false), ("Delete many", true)];
                            items.into_iter().fold(menu, |menu, (name, deletes)| {
                                let view = view.clone();
                                menu.item(PopupMenuItem::new(name).on_click(
                                    move |_, window, cx| {
                                        view.update(cx, |this, cx| {
                                            this.change_many(deletes, window, cx)
                                        })
                                        .ok();
                                    },
                                ))
                            })
                        }),
                )
                .child(
                    Button::new("insert")
                        .outline()
                        .small()
                        .icon(IconName::Plus)
                        .label("Insert")
                        .on_click(cx.listener(|this, _, window, cx| this.insert(window, cx))),
                )
                .into_any_element()
        })
    }

    fn render_page(&self, page: &Page, cx: &App) -> AnyElement {
        let body = match (self.shown_as, &page.json, &page.tree) {
            (ShownAs::Tree, _, Some((tree, _))) => tree.clone().into_any_element(),
            (ShownAs::Json, Some(json), _) => Editor::new(json)
                .readonly(true)
                .bordered(false)
                .aria_label("Documents as JSON")
                .font_family(cx.theme().mono_font_family.clone())
                .h(gpui_kit::relative(1.))
                .into_any_element(),
            _ => DataTable::new(&page.table)
                .bordered(false)
                .into_any_element(),
        };
        div()
            .id("documents")
            .role(Role::Group)
            .aria_label(format!("Documents in {}", self.place))
            .test_support()
            .size_full()
            .child(body)
            .into_any_element()
    }

    fn render_footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let summary = self.summary();
        let size = self.size as u64;
        let page = self.page.as_ref();
        let (start, skip) = page.map_or((0, 0), |page| (page.start, page.skip));
        let turn = |id: &'static str, name: &'static str, icon, to: Option<u64>| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .accessibility_label(name)
                .tooltip(name)
                .disabled(to.is_none() || self.running.is_some())
                .on_click(cx.listener(move |this, _, window, cx| {
                    if let Some(skip) = to {
                        this.read(skip, window, cx);
                    }
                }))
        };
        let view = cx.weak_entity();
        let per_page = |size| format!("{size} per page");
        let more = self.page.as_ref().is_some_and(|page| page.more);
        h_flex()
            .h(px(42.))
            .flex_none()
            .px(px(16.))
            .gap(px(8.))
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .id("results-summary")
                    .role(Role::Status)
                    .aria_label(summary.clone())
                    .test_support()
                    .flex_1()
                    .text_color(cx.theme().muted_foreground)
                    .child(summary),
            )
            .child(
                Button::new("page-size")
                    .ghost()
                    .small()
                    .label(per_page(self.size))
                    .dropdown_caret(true)
                    .disabled(self.running.is_some())
                    .dropdown_menu_with_anchor(Anchor::BottomRight, move |menu, _, _| {
                        [25, 50, 100, 200].into_iter().fold(menu, |menu, choice| {
                            let view = view.clone();
                            menu.item(
                                PopupMenuItem::new(per_page(choice))
                                    .checked(choice as u64 == size)
                                    .on_click(move |_, window, cx| {
                                        view.update(cx, |this, cx| {
                                            this.size = choice;
                                            this.read(this.start, window, cx);
                                        })
                                        .ok();
                                    }),
                            )
                        })
                    }),
            )
            .child(turn(
                "previous-page",
                "Previous page",
                IconName::ChevronLeft,
                (skip > start).then(|| skip.saturating_sub(size).max(start)),
            ))
            .child(format!("Page {}", (skip - start) / size + 1))
            .child(turn(
                "next-page",
                "Next page",
                IconName::ChevronRight,
                more.then_some(skip + size),
            ))
    }
}

impl Render for CollectionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(indexes) = &self.indexes {
            return indexes.clone().into_any_element();
        }
        let name = self.place.to_string();
        let page = self.page.as_ref().map(|page| self.render_page(page, cx));
        let results = panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx).justify_between().child(title(name)).child(
                    h_flex()
                        .flex_none()
                        .gap(px(12.))
                        .child(self.render_views(cx))
                        .when(!self.place.is_view, |this| {
                            this.child(
                                Button::new("show-indexes")
                                    .ghost()
                                    .small()
                                    .icon(IconName::KeyRound)
                                    .label("Indexes")
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_indexes(window, cx)
                                    })),
                            )
                        })
                        .children(self.render_writes(cx)),
                ),
            )
            .child(self.render_query(window, cx))
            .child(div().flex_1().min_h_0().children(page))
            .child(self.render_footer(cx));
        h_flex()
            .size_full()
            .gap(px(8.))
            .child(results)
            .children(self.beside.as_ref().map(|beside| {
                let beside = match beside {
                    Beside::Document(document) => document.clone().into_any_element(),
                    Beside::Many(many) => many.clone().into_any_element(),
                };
                div().w(px(420.)).flex_none().h_full().child(beside)
            }))
            .into_any_element()
    }
}
