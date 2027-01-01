//! One collection: a query, and a page of the documents it finds.

use crate::assistant::{AssistantEvent, AssistantView};
use crate::completion::{Completion, Known};
use crate::diff::{self, Compared};
use crate::document::{DocumentEvent, DocumentView, Place, unless_unsaved};
use crate::document_tree::OpenDocument;
use crate::engine;
use crate::export::{Choice, ExportView};
use crate::generate::GenerateView;
use crate::highlight;
use crate::import::{ImportEvent, ImportView};
use crate::indexes::IndexesView;
use crate::language::{t, tf};
use crate::many::{ManyEvent, ManyView};
use crate::pipeline::{PipelineEvent, PipelineView};
use crate::results::Results;
use crate::schema::SchemaView;
use crate::workspace::{alert, bar, beside, is_narrow, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{
        Editor, EditorState, Enter, IndentInline, Input, InputEvent, InputState, OutdentInline,
    },
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    Anchor, AnyElement, App, Context, Entity, EventEmitter, Focusable as _, IntoElement, Role,
    SharedString, Subscription, Task, Window, div, px,
};
use mqlens_core::assistant::Query;
use mqlens_core::complete::{Place as Kind, ids_in_filter};
use mqlens_core::connect::Find;
use mqlens_core::edit::Opened;
use mqlens_core::export::Source;
use mqlens_core::query_text::leaves_out_g;
use std::cell::Cell;
use std::rc::Rc;
use std::sync::Arc;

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
    results: Entity<Results>,
    running: Option<Task<()>>,
    beside: Option<Beside>,
    /// On show instead of the documents.
    indexes: Option<Entity<IndexesView>>,
    /// On show instead of the documents.
    schema: Option<Entity<SchemaView>>,
    /// On show instead of all else.
    export: Option<Entity<ExportView>>,
    /// On show instead of all else.
    compared: Option<Entity<Compared>>,
    import: Option<Entity<ImportView>>,
    generate: Option<Entity<GenerateView>>,
    /// Kept, with what is typed in it, once opened.
    pipeline: Option<Entity<PipelineView>>,
    /// Kept, with what was said, once opened.
    assistant: Option<Entity<AssistantView>>,
    /// Whether the assistant is open, though a document may be in its place.
    asking: bool,
    /// Whether the pipeline is on show instead of the documents.
    aggregating: bool,
    /// What a change to many documents did, or what running left out.
    done: Option<SharedString>,
    _opening: Task<()>,
    _counting: Task<()>,
    _enter: ([Subscription; 3], Subscription),
    _results: [Subscription; 2],
}

/// To make a view of this pipeline.
pub struct SaveView(pub String);

impl EventEmitter<SaveView> for CollectionView {}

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
}

fn whole() -> Choice {
    Choice {
        name: t("Whole collection"),
        source: Source::Find {
            query: Find::default(),
            skip: 0,
            most: None,
        },
    }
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
        let results =
            cx.new(|_| Results::new(tf("Documents in {place}", &[("place", &place.to_string())])));
        let watched = [
            cx.observe(&results, |_, _, cx| cx.notify()),
            cx.subscribe_in(&results, window, |this, _, event, window, cx| {
                let OpenDocument(row) = event;
                this.open_row(*row, window, cx);
            }),
        ];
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
            results,
            running: None,
            beside: None,
            indexes: None,
            schema: None,
            export: None,
            compared: None,
            import: None,
            generate: None,
            pipeline: None,
            assistant: None,
            asking: false,
            aggregating: false,
            done: None,
            _opening: Task::ready(()),
            _counting: Task::ready(()),
            _enter: (enter, skipped),
            _results: watched,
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
                    .then(|| t("MongoDB has no pattern flag g, so it was left out.").into());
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
                    Ok(page) => {
                        for document in &page.documents {
                            this.known.borrow_mut().learn(document);
                        }
                        this.page = Some(Page {
                            start,
                            skip,
                            more: page.more,
                        });
                        this.results
                            .update(cx, |results, cx| results.show(page, skip, window, cx));
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    pub fn is_unsaved(&self, cx: &App) -> bool {
        let pipeline = self.pipeline.as_ref();
        self.is_beside_unsaved(cx)
            || pipeline.is_some_and(|pipeline| pipeline.read(cx).is_changed(cx))
    }

    /// Whether going elsewhere in this collection would lose something.
    fn is_beside_unsaved(&self, cx: &App) -> bool {
        let indexes = self.indexes.as_ref();
        if indexes.is_some_and(|indexes| indexes.read(cx).is_changed(cx)) {
            return true;
        }
        let schema = self.schema.as_ref();
        if schema.is_some_and(|schema| schema.read(cx).is_changed(cx)) {
            return true;
        }
        match &self.beside {
            Some(Beside::Document(document)) => document.read(cx).is_changed(cx),
            Some(Beside::Many(many)) => many.read(cx).is_changed(cx),
            None => false,
        }
    }

    fn show_assistant(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.assistant.is_none() {
            let (place, known) = (self.place.clone(), self.known.clone());
            let assistant = cx.new(|cx| AssistantView::new(place, known, window, cx));
            cx.subscribe_in(&assistant, window, |this, _, event, window, cx| {
                match event {
                    AssistantEvent::Closed => this.asking = false,
                    AssistantEvent::Use { query, run } => {
                        this.insert_query(query, *run, window, cx)
                    }
                }
                cx.notify();
            })
            .detach();
            self.assistant = Some(assistant);
        }
        unless_unsaved(
            self,
            self.is_beside_unsaved(cx),
            window,
            cx,
            |this, window, cx| {
                this.beside = None;
                this.asking = true;
                if let Some(assistant) = &this.assistant {
                    assistant.update(cx, |assistant, cx| assistant.focus(window, cx));
                }
                cx.notify();
            },
        );
    }

    /// Puts `query` where it can be changed and run.
    fn insert_query(
        &mut self,
        query: &Query,
        run: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if is_narrow(window) {
            self.asking = false;
        }
        match query {
            Query::Find { filter, sort } => {
                self.aggregating = false;
                let typed = [
                    (&self.filter, filter.as_str()),
                    (&self.sort, sort),
                    (&self.fields, ""),
                ];
                for (input, text) in typed {
                    let text = text.to_string();
                    input.update(cx, |input, cx| input.replace_all(text, window, cx));
                }
                self.skip
                    .update(cx, |skip, cx| skip.set_value("", window, cx));
                if run {
                    self.run(window, cx);
                }
            }
            Query::Pipeline(text) => {
                self.show_pipeline(window, cx);
                if let Some(pipeline) = &self.pipeline {
                    pipeline.update(cx, |pipeline, cx| {
                        pipeline.insert(text.clone(), window, cx);
                        if run {
                            pipeline.run(window, cx);
                        }
                    });
                }
            }
            // Only a shell is given one.
            Query::Script(_) => {}
        }
    }

    fn render_assistant(&self) -> Option<AnyElement> {
        let assistant = self.assistant.clone().filter(|_| self.asking)?;
        Some(assistant.into_any_element())
    }

    fn show_pipeline(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.pipeline.is_none() {
            let place = self.place.clone();
            let pipeline = cx.new(|cx| PipelineView::new(place, window, cx));
            cx.subscribe_in(
                &pipeline,
                window,
                |this, _, event, window, cx| match event {
                    PipelineEvent::Closed => {
                        this.aggregating = false;
                        cx.notify();
                    }
                    PipelineEvent::Export(pipeline) => {
                        let pipeline = Choice {
                            name: t("Everything the pipeline gives"),
                            source: Source::Pipeline(pipeline.clone()),
                        };
                        this.export(vec![pipeline, whole()], 0, window, cx);
                    }
                    PipelineEvent::Save(text) => cx.emit(SaveView(text.clone())),
                },
            )
            .detach();
            self.pipeline = Some(pipeline);
        }
        self.aggregating = true;
        cx.notify();
    }

    /// Opens the form that writes these documents to a file.
    pub fn show_export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let read = self.results.read(cx).documents().to_vec();
        let queried = self.query != Find::default() || self.start > 0;
        let mut choices = Vec::new();
        if !read.is_empty() {
            choices.push(Choice {
                name: t("Current results"),
                source: Source::Documents(read),
            });
        }
        if queried {
            choices.push(Choice {
                name: t("Everything the query matches"),
                source: Source::Find {
                    query: self.query.clone(),
                    skip: self.start,
                    most: None,
                },
            });
        }
        choices.push(whole());
        // What was asked for last, and all of it.
        let chosen = choices.len() - 1 - usize::from(queried);
        self.export(choices, chosen, window, cx);
    }

    fn export(
        &mut self,
        choices: Vec<Choice>,
        chosen: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let place = self.place.clone();
        let export = cx.new(|cx| ExportView::new(place, choices, chosen, window, cx));
        cx.subscribe(&export, |this, _, _, cx| {
            this.export = None;
            cx.notify();
        })
        .detach();
        self.export = Some(export);
        cx.notify();
    }

    /// Opens the page that makes documents up.
    pub fn show_generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place.clone();
        let generate = cx.new(|cx| GenerateView::new(place, window, cx));
        cx.subscribe_in(&generate, window, |this, _, event, window, cx| {
            if let ImportEvent::Closed = event {
                this.generate = None;
                // They may be on this page.
                let skip = this.page.as_ref().map_or(0, |page| page.skip);
                this.start_count(cx);
                this.read(skip, window, cx);
            }
        })
        .detach();
        self.generate = Some(generate);
        cx.notify();
    }

    pub fn show_import(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place.clone();
        let import = cx.new(|cx| ImportView::new(place, window, cx));
        cx.subscribe_in(&import, window, |this, _, event, window, cx| {
            if let ImportEvent::Closed = event {
                this.import = None;
                // What was imported may be on this page.
                let skip = this.page.as_ref().map_or(0, |page| page.skip);
                this.start_count(cx);
                this.read(skip, window, cx);
            }
        })
        .detach();
        self.import = Some(import);
        cx.notify();
    }

    fn show_schema(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.is_beside_unsaved(cx);
        unless_unsaved(self, unsaved, window, cx, |this, window, cx| {
            let place = this.place.clone();
            let schema = cx.new(|cx| SchemaView::new(place, window, cx));
            cx.subscribe(&schema, |this, _, _, cx| {
                this.schema = None;
                cx.notify();
            })
            .detach();
            this._opening = Task::ready(());
            this.beside = None;
            this.schema = Some(schema);
            cx.notify();
        });
    }

    fn show_indexes(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.is_beside_unsaved(cx);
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
        let Some(row) = self.results.read(cx).documents().get(row).cloned() else {
            return;
        };
        let (place, query) = (self.place.clone(), self.query.clone());
        let open = async move {
            let (database, collection) = (&place.database, &place.collection);
            let connection = &place.connection;
            connection
                .open_document(database, collection, &query, &row)
                .await
        };
        if let Some(Beside::Document(document)) = &self.beside
            && let Some(first) = document.read(cx).compared(cx)
        {
            return self.compare(document.clone(), first, open, cx);
        }
        let unsaved = self.is_beside_unsaved(cx);
        // Dropped if the question is answered with no.
        let open = Cell::new(Some(open));
        unless_unsaved(self, unsaved, window, cx, move |this, window, cx| {
            let Some(open) = open.take() else {
                return;
            };
            let opened = engine::run(open);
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

    /// Shows the document that `open` reads beside the first one, which stays
    /// open with what is typed in it.
    fn compare(
        &mut self,
        document: Entity<DocumentView>,
        (name, first): (SharedString, Arc<Opened>),
        open: impl Future<Output = Result<Opened, String>> + Send + 'static,
        cx: &mut Context<Self>,
    ) {
        let read = engine::run(async move {
            let other = open.await?;
            let file = diff::between(&first.text, &other.text_beside(&first));
            Ok::<_, String>((other.id_text(), file))
        });
        self.error = None;
        self._opening = cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                document.update(cx, |document, cx| document.end_compare(cx));
                match read {
                    Ok((other, file)) => {
                        let compared = cx.new(|cx| Compared::new([name, other.into()], file, cx));
                        cx.subscribe(&compared, |this, _, _: &diff::Closed, cx| {
                            this.compared = None;
                            cx.notify();
                        })
                        .detach();
                        this.compared = Some(compared);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn insert(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.is_beside_unsaved(cx);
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
        let unsaved = self.is_beside_unsaved(cx);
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

    fn summary(&self, cx: &App) -> SharedString {
        let Some(page) = &self.page else {
            let reading = self.running.is_some();
            return if reading { t("Reading documents") } else { "" }.into();
        };
        let shown = self.results.read(cx).documents().len() as u64;
        if shown == 0 {
            if page.skip > 0 {
                let skip = page.skip.to_string();
                return tf("Nothing after the first {count}", &[("count", &skip)]).into();
            }
            return if self.query == Find::default() {
                t("This collection is empty")
            } else {
                t("No documents match")
            }
            .into();
        }
        let (first, last) = (page.skip + 1, page.skip + shown);
        let values = [("first", &*first.to_string()), ("last", &last.to_string())];
        let range = if first == last {
            tf("Showing {first}", &values[..1])
        } else {
            tf("Showing {first} to {last}", &values)
        };
        // The last page knows better than a count, which may be an estimate.
        let total = if page.more {
            self.count.filter(|count| *count > last)
        } else {
            Some(last)
        };
        match total {
            Some(total) => tf(
                "{range} of {total}",
                &[("range", &range), ("total", &total.to_string())],
            )
            .into(),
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
                        .min_w(px(42.))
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
                    .child(input("filter", t("Filter"), &self.filter))
                    .child(
                        Button::new("run")
                            .primary()
                            .icon(IconName::Play)
                            .label(t("Run"))
                            .loading(self.running.is_some())
                            .on_click(cx.listener(|this, _, window, cx| this.run(window, cx))),
                    ),
            )
            .child(
                h_flex()
                    .gap(px(20.))
                    .child(input("sort", t("Sort"), &self.sort))
                    .child(input("fields", t("Fields"), &self.fields))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(10.))
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t("Skip")),
                            )
                            .child(
                                div().w(px(90.)).child(
                                    Input::new(&self.skip)
                                        .id("skip")
                                        .aria_label(t("Skip"))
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

    fn render_writes(&self, cx: &Context<Self>) -> Option<AnyElement> {
        if self.place.connection.is_read_only() {
            let text = t("Writes are blocked");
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
                        .label(t("Change many"))
                        .dropdown_caret(true)
                        .dropdown_menu(move |menu, _, _| {
                            let items = [(t("Update many"), false), (t("Delete many"), true)];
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
                // There is no room for it beside a document.
                .when(self.beside.is_none(), |this| {
                    this.child(
                        Button::new("show-import")
                            .outline()
                            .small()
                            .icon(IconName::Upload)
                            .label(t("Import"))
                            .on_click(
                                cx.listener(|this, _, window, cx| this.show_import(window, cx)),
                            ),
                    )
                })
                .child(
                    Button::new("insert")
                        .outline()
                        .small()
                        .icon(IconName::Plus)
                        .label(t("Insert"))
                        .on_click(cx.listener(|this, _, window, cx| this.insert(window, cx))),
                )
                .into_any_element()
        })
    }

    fn render_footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let summary = self.summary(cx);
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
        let per_page = |size: usize| tf("{count} per page", &[("count", &size.to_string())]);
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
                t("Previous page"),
                IconName::ChevronLeft,
                (skip > start).then(|| skip.saturating_sub(size).max(start)),
            ))
            .child(tf(
                "Page {number}",
                &[("number", &((skip - start) / size + 1).to_string())],
            ))
            .child(turn(
                "next-page",
                t("Next page"),
                IconName::ChevronRight,
                more.then_some(skip + size),
            ))
    }
}

impl Render for CollectionView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        if let Some(export) = &self.export {
            return export.clone().into_any_element();
        }
        if let Some(compared) = &self.compared {
            return compared.clone().into_any_element();
        }
        if let Some(import) = &self.import {
            return import.clone().into_any_element();
        }
        if let Some(generate) = &self.generate {
            return generate.clone().into_any_element();
        }
        if let Some(indexes) = &self.indexes {
            return indexes.clone().into_any_element();
        }
        if let Some(schema) = &self.schema {
            return schema.clone().into_any_element();
        }
        if let Some(pipeline) = self.pipeline.as_ref().filter(|_| self.aggregating) {
            let alone = !pipeline.read(cx).has_beside();
            let main = div().flex_1().min_w_0().h_full().child(pipeline.clone());
            let open = self.render_assistant().filter(|_| alone);
            return beside(main, open, window).into_any_element();
        }
        let name = self.place.to_string();
        let page = self.page.as_ref().map(|_| self.results.clone());
        let results = panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx).justify_between().child(title(name)).child(
                    h_flex()
                        .flex_none()
                        .gap(px(12.))
                        .child(
                            Button::new("show-export")
                                .ghost()
                                .small()
                                .icon(IconName::Download)
                                .label(t("Export"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.show_export(window, cx)),
                                ),
                        )
                        .child(
                            Button::new("ask-ai")
                                .ghost()
                                .small()
                                .icon(IconName::Sparkles)
                                .accessibility_label(t("Ask AI"))
                                .tooltip(t("Ask AI"))
                                // The others would not fit beside a document.
                                .when(self.beside.is_none() && !self.asking, |this| {
                                    this.label(t("Ask AI"))
                                })
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show_assistant(window, cx)
                                })),
                        )
                        .child(
                            Button::new("show-pipeline")
                                .ghost()
                                .small()
                                .icon(IconName::Workflow)
                                .label(t("Aggregate"))
                                .on_click(cx.listener(|this, _, window, cx| {
                                    this.show_pipeline(window, cx)
                                })),
                        )
                        .child(
                            Button::new("show-schema")
                                .ghost()
                                .small()
                                .icon(IconName::ListChecks)
                                .label(t("Schema"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.show_schema(window, cx)),
                                ),
                        )
                        .when(!self.place.is_view, |this| {
                            this.child(
                                Button::new("show-indexes")
                                    .ghost()
                                    .small()
                                    .icon(IconName::KeyRound)
                                    .label(t("Indexes"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.show_indexes(window, cx)
                                    })),
                            )
                        }),
                ),
            )
            .child(self.render_query(window, cx))
            .child(
                h_flex()
                    .flex_none()
                    .px(px(16.))
                    .pb(px(10.))
                    .justify_between()
                    .child(Results::render_views(&self.results, cx))
                    .children(self.render_writes(cx)),
            )
            .child(div().flex_1().min_h_0().children(page))
            .child(self.render_footer(cx));
        let open = match &self.beside {
            Some(Beside::Document(document)) => Some(document.clone().into_any_element()),
            Some(Beside::Many(many)) => Some(many.clone().into_any_element()),
            None => self.render_assistant(),
        };
        beside(results, open, window).into_any_element()
    }
}
