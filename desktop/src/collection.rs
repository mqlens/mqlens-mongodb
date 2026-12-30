//! One collection: a query, and a page of the documents it finds.

use crate::documents::Documents;
use crate::engine;
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    table::{DataTable, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Role, SharedString, Subscription, Task, Window,
    div, px,
};
use mqlens_core::connect::{Connection, Find, PAGE_SIZE};
use mqlens_core::query_text::{Document, to_text};
use std::sync::Arc;

pub struct CollectionView {
    connection: Arc<Connection>,
    database: String,
    collection: String,
    filter: Entity<InputState>,
    sort: Entity<InputState>,
    fields: Entity<InputState>,
    /// The query the pages belong to, which may not be what is typed now.
    query: Find,
    page: Option<Page>,
    error: Option<SharedString>,
    /// How many documents the query finds, once known.
    count: Option<u64>,
    as_json: bool,
    running: Option<Task<()>>,
    _counting: Task<()>,
    _enter: [Subscription; 3],
}

struct Page {
    skip: u64,
    more: bool,
    table: Entity<TableState<Documents>>,
    documents: Vec<Document>,
    /// Written when first looked at.
    json: Option<Entity<EditorState>>,
}

impl CollectionView {
    pub fn new(
        connection: Arc<Connection>,
        database: &str,
        collection: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |placeholder: &'static str| {
            cx.new(|cx| InputState::new(window, cx).placeholder(placeholder))
        };
        let filter = input("{ field: value }");
        let sort = input("{ field: -1 }");
        let fields = input("{ field: 1 }");
        let enter = [&filter, &sort, &fields].map(|input| {
            cx.subscribe_in(input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::PressEnter { .. }) {
                    this.run(window, cx);
                }
            })
        });
        let mut this = Self {
            connection,
            database: database.into(),
            collection: collection.into(),
            filter,
            sort,
            fields,
            query: Find::default(),
            page: None,
            error: None,
            count: None,
            as_json: false,
            running: None,
            _counting: Task::ready(()),
            _enter: enter,
        };
        this.run(window, cx);
        this
    }

    /// Runs what is typed, from its first page.
    fn run(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = |input: &Entity<InputState>| input.read(cx).value();
        match Find::read(
            &typed(&self.filter),
            &typed(&self.sort),
            &typed(&self.fields),
        ) {
            Ok(query) => {
                self.query = query;
                self.start_count(cx);
                self.read(0, window, cx);
            }
            Err(error) => {
                self.error = Some(error.into());
                cx.notify();
            }
        }
    }

    fn start_count(&mut self, cx: &mut Context<Self>) {
        let connection = self.connection.clone();
        let (database, collection) = (self.database.clone(), self.collection.clone());
        let query = self.query.clone();
        let count =
            engine::run(async move { connection.count(&database, &collection, &query).await });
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
        let connection = self.connection.clone();
        let (database, collection) = (self.database.clone(), self.collection.clone());
        let query = self.query.clone();
        let read =
            engine::run(async move { connection.find(&database, &collection, &query, skip).await });
        self.error = None;
        self.running = Some(cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                this.running = None;
                this.page = None;
                match read {
                    Ok(mut page) => {
                        let documents = std::mem::take(&mut page.documents);
                        this.page = Some(Page {
                            skip,
                            more: page.more,
                            documents,
                            table: cx.new(|cx| {
                                TableState::new(Documents::new(page), window, cx).sortable(false)
                            }),
                            json: None,
                        });
                        this.write_json(window, cx);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn write_json(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(page) = &mut self.page else { return };
        if self.as_json && page.json.is_none() {
            let texts: Vec<String> = page.documents.iter().map(to_text).collect();
            page.json = Some(cx.new(|cx| {
                EditorState::new(window, cx)
                    .soft_wrap(false)
                    .default_value(texts.join("\n"))
            }));
        }
    }

    fn summary(&self) -> SharedString {
        let Some(page) = &self.page else {
            let reading = self.running.is_some();
            return if reading { "Reading documents" } else { "" }.into();
        };
        let shown = page.documents.len() as u64;
        if shown == 0 {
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

    fn render_query(&self, cx: &Context<Self>) -> impl IntoElement {
        let mono = &cx.theme().mono_font_family;
        let input = |id: &'static str, name: &'static str, state: &Entity<InputState>| {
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
                    Input::new(state)
                        .id(id)
                        .aria_label(name)
                        .font_family(mono.clone()),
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
                    .child(input("fields", "Fields", &self.fields)),
            )
            .children(
                self.error
                    .as_ref()
                    .map(|error| alert("documents-error", error)),
            )
    }

    fn render_views(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = |id: &'static str, name: &'static str, icon, as_json: bool| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .label(name)
                .selected(self.as_json == as_json)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.as_json = as_json;
                    this.write_json(window, cx);
                    cx.notify();
                }))
        };
        h_flex()
            .flex_none()
            .gap(px(4.))
            .child(view("view-table", "Table", IconName::Table2, false))
            .child(view("view-json", "JSON", IconName::Braces, true))
    }

    fn render_page(&self, page: &Page, cx: &App) -> AnyElement {
        let body = match &page.json {
            Some(json) if self.as_json => Editor::new(json)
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
            .aria_label(format!(
                "Documents in {}.{}",
                self.database, self.collection
            ))
            .test_support()
            .size_full()
            .child(body)
            .into_any_element()
    }

    fn render_footer(&self, cx: &Context<Self>) -> impl IntoElement {
        let summary = self.summary();
        let skip = self.page.as_ref().map_or(0, |page| page.skip);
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
        let size = PAGE_SIZE as u64;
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
            .child(turn(
                "previous-page",
                "Previous page",
                IconName::ChevronLeft,
                skip.checked_sub(size),
            ))
            .child(format!("Page {}", skip / size + 1))
            .child(turn(
                "next-page",
                "Next page",
                IconName::ChevronRight,
                more.then_some(skip + size),
            ))
    }
}

impl Render for CollectionView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let name = format!("{}.{}", self.database, self.collection);
        let page = self.page.as_ref().map(|page| self.render_page(page, cx));
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(name))
                    .child(self.render_views(cx)),
            )
            .child(self.render_query(cx))
            .child(div().flex_1().min_h_0().children(page))
            .child(self.render_footer(cx))
    }
}
