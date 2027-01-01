//! Filling a collection with made-up documents.

use crate::document::Place;
use crate::engine;
use crate::highlight;
use crate::import::ImportEvent;
use crate::language::{known, t, tf};
use crate::tasks::{State, Tasks, documents};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, IntoElement, Role, ScrollHandle,
    SharedString, Subscription, Task, Window, div, px, relative,
};
use mqlens_core::generate::{
    Kind, Row, Template, end_of, infer_template_from_schema, new_seed, parse_template, rows_of,
    samples, template_of,
};
use mqlens_core::query_text::to_text;

/// For a collection that has no documents yet.
const START: &str =
    r#"{"name": "$name", "email": "$email", "createdAt": {"$date": {"past_days": 365}}}"#;

/// How many documents are read to see which fields there are.
const SAMPLE: usize = 100;
const SHOWN: usize = 3;
const MOST: u64 = 1_000_000;

/// What each kind is called, and what it starts with if it has options.
const KINDS: [(Kind, &str, &str); 17] = [
    (Kind::Name, "Full name", ""),
    (Kind::FirstName, "First name", ""),
    (Kind::LastName, "Last name", ""),
    (Kind::Email, "Email", ""),
    (Kind::Company, "Company name", ""),
    (Kind::Words, "Words", "2 words"),
    (Kind::Pattern, "Pattern", "ORD-####"),
    (Kind::Pick, "One of a list", "one, two, three"),
    (Kind::Int, "Whole number", "0 to 1000"),
    (Kind::Float, "Decimal number", "0 to 1000, 2 places"),
    (Kind::Bool, "True or false", ""),
    (Kind::Date, "Date", "past 365 days"),
    (Kind::ObjectId, "ObjectId", ""),
    (Kind::Uuid, "UUID", ""),
    (Kind::Literal, "Fixed value", "text"),
    (Kind::Object, "Object", ""),
    (Kind::Array, "List", "1 to 3 values"),
];

fn about(kind: Kind) -> (&'static str, &'static str) {
    let named = KINDS.iter().find(|(one, ..)| *one == kind);
    named.map_or(("", ""), |(_, name, options)| (name, options))
}

fn holds_others(kind: Kind) -> bool {
    matches!(kind, Kind::Object | Kind::Array)
}

/// One field of the list.
struct Line {
    depth: usize,
    name: Entity<InputState>,
    kind: Kind,
    options: Entity<InputState>,
    _typed: [Subscription; 2],
}

pub struct GenerateView {
    /// Without a collection it is asked for.
    place: Place,
    into: Entity<InputState>,
    lines: Vec<Line>,
    scroll: ScrollHandle,
    /// Whether the template is edited as text and not as a list.
    as_text: bool,
    text: Entity<EditorState>,
    count: Entity<InputState>,
    seed: Entity<InputState>,
    /// The seed if none is typed.
    rolled: u64,
    preview: Entity<EditorState>,
    template: Option<Template>,
    /// Why there is no template.
    error: Option<SharedString>,
    tasks: Entity<Tasks>,
    /// The number of the task that was started last.
    task: Option<usize>,
    /// Until the documents that are there have been looked at.
    looking: Option<Task<()>>,
    _typed: Vec<Subscription>,
}

impl EventEmitter<ImportEvent> for GenerateView {}

impl GenerateView {
    pub fn new(place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let digits = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .validate(|typed, _| typed.is_empty() || typed.parse::<u64>().is_ok())
            })
        };
        let (count, seed) = (digits("", window, cx), digits(t("Random"), window, cx));
        count.update(cx, |input, cx| input.set_value("100", window, cx));
        let into = cx.new(|cx| {
            InputState::new(window, cx).placeholder(t("A new one, or one that is there"))
        });
        let editor = |window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| {
                let mut editor = EditorState::new(window, cx).soft_wrap(false);
                editor.set_highlighter_factory(highlight::factory(), cx);
                editor
            })
        };
        let (text, preview) = (editor(window, cx), editor(window, cx));
        let tasks = Tasks::all(cx);
        let mut typed = vec![cx.observe(&tasks, |_, _, cx| cx.notify())];
        for input in [&into, &count] {
            typed.push(cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
        }
        typed.push(
            cx.subscribe_in(&seed, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.check(window, cx);
                }
            }),
        );
        typed.push(
            cx.subscribe_in(&text, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.check(window, cx);
                }
            }),
        );
        let mut this = Self {
            place,
            into,
            lines: Vec::new(),
            scroll: ScrollHandle::new(),
            as_text: false,
            text,
            count,
            seed,
            rolled: new_seed(),
            preview,
            template: None,
            error: None,
            tasks,
            task: None,
            looking: None,
            _typed: typed,
        };
        if this.place.collection.is_empty() {
            this.show(START, window, cx);
        } else {
            this.look(window, cx);
        }
        this
    }

    /// Starts with the fields of the documents that are there.
    fn look(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place.clone();
        let read = engine::run(async move {
            let (database, collection) = (&place.database, &place.collection);
            let connection = &place.connection;
            let schema = connection
                .schema(database, collection, SAMPLE, false)
                .await?;
            let template = infer_template_from_schema(&schema);
            Ok::<_, String>(serde_json::to_string_pretty(&template).unwrap_or_default())
        });
        self.looking = Some(cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                this.looking = None;
                match read {
                    Ok(template) if template != "{}" => this.show(&template, window, cx),
                    // Not knowing what is there keeps nobody from going on.
                    _ => this.show(START, window, cx),
                }
            })
            .ok();
        }));
    }

    /// Shows `template` as a list, or as text if a list cannot.
    fn show(&mut self, template: &str, window: &mut Window, cx: &mut Context<Self>) {
        match rows_of(template) {
            Some(rows) => {
                let rows = rows.into_iter();
                self.lines = rows.map(|row| self.line(row, window, cx)).collect();
                self.as_text = false;
            }
            None => {
                self.text
                    .update(cx, |text, cx| text.set_value(template, window, cx));
                self.as_text = true;
            }
        }
        self.check(window, cx);
    }

    fn line(&self, row: Row, window: &mut Window, cx: &mut Context<Self>) -> Line {
        let mut input = |hint: &'static str, value: String| {
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(value)
            });
            let typed = cx.subscribe_in(&input, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.check(window, cx);
                }
            });
            (input, typed)
        };
        let alone = row.depth > 0 && row.name.is_empty();
        let (name, named) = input(if alone { t("Each value") } else { t("Name") }, row.name);
        let (options, chosen) = input("", row.options);
        Line {
            depth: row.depth,
            name,
            kind: row.kind,
            options,
            _typed: [named, chosen],
        }
    }

    fn rows(&self, cx: &App) -> Vec<Row> {
        let lines = self.lines.iter();
        let rows = lines.map(|line| Row {
            depth: line.depth,
            name: line.name.read(cx).value().to_string(),
            kind: line.kind,
            options: line.options.read(cx).value().to_string(),
        });
        rows.collect()
    }

    fn written(&self, cx: &App) -> Result<String, String> {
        if self.as_text {
            return Ok(self.text.read(cx).value().to_string());
        }
        let rows = self.rows(cx);
        template_of(&rows).map_err(|(at, why)| {
            let name = rows.get(at).map_or("", |row| row.name.trim());
            // The values of a list have no name, but the list has one.
            let name = match name {
                "" => {
                    let depth = rows.get(at).map_or(0, |row| row.depth);
                    let above = rows[..at.min(rows.len())].iter().rev();
                    let mut above = above.skip_while(|row| row.depth >= depth);
                    above.next().map_or("", |row| row.name.trim())
                }
                name => name,
            };
            match name {
                "" => tf(
                    "Row {number}: {why}",
                    &[("number", &(at + 1).to_string()), ("why", &why)],
                ),
                name => tf(
                    "Row {number}, {name}: {why}",
                    &[
                        ("number", &(at + 1).to_string()),
                        ("name", name),
                        ("why", &why),
                    ],
                ),
            }
        })
    }

    fn seed(&self, cx: &App) -> u64 {
        let typed = self.seed.read(cx).value();
        typed.parse().unwrap_or(self.rolled)
    }

    /// Shows what the template makes, or what is wrong with it.
    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.template, self.error, self.task) = Default::default();
        let seed = self.seed(cx);
        let made = self.written(cx).and_then(|written| {
            let template = parse_template(&written)?;
            let made = samples(&template, seed, SHOWN)?;
            Ok((template, made))
        });
        match made {
            Ok((template, made)) => {
                self.template = Some(template);
                let texts: Vec<_> = made.iter().map(to_text).collect();
                self.preview.update(cx, |preview, cx| {
                    preview.set_value(texts.join("\n"), window, cx)
                });
            }
            Err(error) => self.error = Some(error.into()),
        }
        cx.notify();
    }

    fn show_as(&mut self, as_text: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.as_text == as_text {
            return;
        }
        let written = match self.written(cx) {
            Ok(written) => written,
            // It has to be put right first.
            Err(_) => return,
        };
        if as_text {
            self.text
                .update(cx, |text, cx| text.set_value(written, window, cx));
            self.as_text = true;
            self.check(window, cx);
        } else if rows_of(&written).is_some() {
            self.show(&written, window, cx);
        } else if self.error.is_none() {
            let error = t("A list of fields cannot show this template. It works as JSON.");
            self.error = Some(error.into());
            cx.notify();
        }
    }

    fn set_kind(&mut self, at: usize, kind: Kind, window: &mut Window, cx: &mut Context<Self>) {
        let end = end_of(&self.rows(cx), at);
        if !holds_others(kind) {
            self.lines.drain(at + 1..end);
        } else if kind == Kind::Array && end == at + 1 {
            let each = Row {
                depth: self.lines[at].depth + 1,
                name: String::new(),
                kind: Kind::Words,
                options: about(Kind::Words).1.into(),
            };
            let each = self.line(each, window, cx);
            self.lines.insert(end, each);
        }
        self.lines[at].kind = kind;
        let options = self.lines[at].options.clone();
        options.update(cx, |input, cx| input.set_value(about(kind).1, window, cx));
        self.check(window, cx);
    }

    /// Adds a field at the end, or as the last one inside of the row at `inside`.
    fn add(&mut self, inside: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let (at, depth) = match inside {
            Some(inside) => (end_of(&self.rows(cx), inside), self.lines[inside].depth + 1),
            None => (self.lines.len(), 0),
        };
        let row = Row {
            depth,
            name: String::new(),
            kind: Kind::Words,
            options: about(Kind::Words).1.into(),
        };
        let line = self.line(row, window, cx);
        line.name.update(cx, |input, cx| input.focus(window, cx));
        self.lines.insert(at, line);
        if at + 1 == self.lines.len() {
            self.scroll.scroll_to_bottom();
        }
        self.check(window, cx);
    }

    fn remove(&mut self, at: usize, window: &mut Window, cx: &mut Context<Self>) {
        let end = end_of(&self.rows(cx), at);
        self.lines.drain(at..end);
        self.check(window, cx);
    }

    /// The collection they go into.
    fn collection(&self, cx: &App) -> String {
        match self.place.collection.is_empty() {
            true => self.into.read(cx).value().trim().to_string(),
            false => self.place.collection.clone(),
        }
    }

    fn how_many(&self, cx: &App) -> Option<u64> {
        let typed = self.count.read(cx).value().parse().ok();
        typed.filter(|count| (1..=MOST).contains(count))
    }

    fn is_ready(&self, cx: &App) -> bool {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        self.template.is_some()
            && self.how_many(cx).is_some()
            && !self.collection(cx).is_empty()
            && !matches!(state, Some((State::Running(_), _)))
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(template), Some(count), true) =
            (self.template.clone(), self.how_many(cx), self.is_ready(cx))
        else {
            return;
        };
        let place = Place {
            collection: self.collection(cx),
            ..self.place.clone()
        };
        let seed = self.seed(cx);
        // The next ones are others, unless a seed asks for the same.
        self.rolled = new_seed();
        self.check(window, cx);
        let name = tf(
            "Generate documents in {place}",
            &[("place", &place.to_string())],
        );
        let task = self.tasks.update(cx, |tasks, cx| {
            tasks.start(name, Some(count), None, cx, |tell| async move {
                let tell = |done| {
                    tell.send(done).ok();
                };
                let (database, collection) = (&place.database, &place.collection);
                let connection = &place.connection;
                let added = connection
                    .generate(database, collection, &template, count, seed, &tell)
                    .await?;
                Ok(tf("{documents} added", &[("documents", &documents(added))]))
            })
        });
        self.task = Some(task);
        cx.emit(ImportEvent::Started(task));
        cx.notify();
    }

    fn render_line(&self, at: usize, line: &Line, cx: &Context<Self>) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let (named, start) = about(line.kind);
        let (kind, view) = (line.kind, cx.weak_entity());
        let kinds = Button::new(("field-kind", at))
            .outline()
            .w_full()
            .label(known(named))
            .accessibility_label(known(named))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                KINDS.iter().fold(menu, |menu, (one, name, _)| {
                    let (one, view) = (*one, view.clone());
                    let item = PopupMenuItem::new(known(name)).checked(one == kind);
                    menu.item(item.on_click(move |_, window, cx| {
                        view.update(cx, |this, cx| this.set_kind(at, one, window, cx))
                            .ok();
                    }))
                })
            });
        h_flex()
            .flex_none()
            .gap(px(8.))
            .pl(px(20. * line.depth as f32))
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&line.name)
                        .id(("field-name", at))
                        .aria_label(t("Name"))
                        .font_family(mono.clone()),
                ),
            )
            .child(div().w(px(136.)).flex_none().child(kinds))
            .child(div().flex_1().min_w_0().when(!start.is_empty(), |this| {
                this.child(
                    Input::new(&line.options)
                        .id(("field-options", at))
                        .aria_label(t("Options"))
                        .font_family(mono),
                )
            }))
            .when(holds_others(kind), |this| {
                this.child(
                    Button::new(("field-add", at))
                        .ghost()
                        .small()
                        .icon(IconName::Plus)
                        .accessibility_label(t("Add a field inside"))
                        .tooltip(t("Add a field inside"))
                        .on_click(
                            cx.listener(move |this, _, window, cx| this.add(Some(at), window, cx)),
                        ),
                )
            })
            .child(
                Button::new(("field-remove", at))
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .accessibility_label(t("Remove this field"))
                    .tooltip(t("Remove this field"))
                    .on_click(cx.listener(move |this, _, window, cx| this.remove(at, window, cx))),
            )
    }

    fn render_template(&self, cx: &Context<Self>) -> AnyElement {
        if self.looking.is_some() {
            return div()
                .p(px(16.))
                .text_color(cx.theme().muted_foreground)
                .child(t("Looking at the documents that are there"))
                .into_any_element();
        }
        if self.as_text {
            return div()
                .id("generate-template")
                .test_support()
                .size_full()
                .child(
                    Editor::new(&self.text)
                        .bordered(false)
                        .aria_label(t("Template"))
                        .font_family(cx.theme().mono_font_family.clone())
                        .h(relative(1.)),
                )
                .into_any_element();
        }
        let lines = self.lines.iter().enumerate();
        v_flex()
            .id("generate-fields")
            .size_full()
            .overflow_y_scroll()
            .track_scroll(&self.scroll)
            .p(px(16.))
            .gap(px(8.))
            .children(lines.map(|(at, line)| self.render_line(at, line, cx)))
            .child(
                h_flex().flex_none().child(
                    Button::new("add-field")
                        .ghost()
                        .small()
                        .icon(IconName::Plus)
                        .label(t("Add field"))
                        .on_click(cx.listener(|this, _, window, cx| this.add(None, window, cx))),
                ),
            )
            .into_any_element()
    }

    fn render_preview(&self, cx: &Context<Self>) -> impl IntoElement {
        v_flex()
            .w(relative(0.32))
            .flex_none()
            .h_full()
            .border_l_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .h(px(44.))
                    .flex_none()
                    .px(px(16.))
                    .justify_between()
                    .child(div().font_weight(FontWeight::MEDIUM).child(t("Preview")))
                    .child(
                        Button::new("generate-other")
                            .ghost()
                            .small()
                            .icon(IconName::Dices)
                            .accessibility_label(t("Show other values"))
                            .tooltip(t("Show other values"))
                            .disabled(!self.seed.read(cx).value().is_empty())
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.rolled = new_seed();
                                this.check(window, cx);
                            })),
                    ),
            )
            .child(
                div().flex_1().min_h_0().child(
                    Editor::new(&self.preview)
                        .readonly(true)
                        .bordered(false)
                        .aria_label(t("Preview"))
                        .font_family(cx.theme().mono_font_family.clone())
                        .h(relative(1.)),
                ),
            )
    }

    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        let error = match &state {
            Some((State::Failed(error), _)) => Some(error),
            _ => self.error.as_ref(),
        };
        if let Some(error) = error {
            return alert("generate-error", error).into_any_element();
        }
        let text: SharedString = match state {
            Some((_, status)) => status,
            None if self.how_many(cx).is_none() => t("Up to 1000000 documents at once.").into(),
            None => t("They are added to what is there.").into(),
        };
        div()
            .id("generate-status")
            .role(Role::Status)
            .aria_label(text.clone())
            .test_support()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    }
}

impl Render for GenerateView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let place = match self.place.collection.is_empty() {
            true => self.place.database.clone(),
            false => self.place.to_string(),
        };
        let label = match self.how_many(cx) {
            Some(count) => tf("Generate {documents}", &[("documents", &documents(count))]),
            None => t("Generate").into(),
        };
        let mode = |id: &'static str, name: &'static str, as_text: bool| {
            Button::new(id)
                .ghost()
                .small()
                .label(name)
                .selected(self.as_text == as_text)
                .on_click(cx.listener(move |this, _, window, cx| this.show_as(as_text, window, cx)))
        };
        let field = |id: &'static str, name: &'static str, width: f32, input| {
            h_flex()
                .flex_none()
                .gap(px(8.))
                .child(div().text_color(muted).child(name))
                .child(
                    div()
                        .w(px(width))
                        .child(Input::new(input).id(id).aria_label(name)),
                )
        };
        let into = self.place.collection.is_empty();
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .child(
                        Button::new("close-generate")
                            .ghost()
                            .small()
                            .icon(IconName::ArrowLeft)
                            .accessibility_label(t("Back"))
                            .tooltip(t("Back"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ImportEvent::Closed))),
                    )
                    .child(title(tf(
                        "Generate documents in {place}",
                        &[("place", &place)],
                    )))
                    .child(div().flex_1())
                    .child(mode("generate-as-list", t("Fields"), false))
                    .child(mode("generate-as-json", "JSON", true)),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .h_full()
                            .child(self.render_template(cx)),
                    )
                    .child(self.render_preview(cx)),
            )
            .child(
                v_flex()
                    .flex_none()
                    .px(px(16.))
                    .py(px(10.))
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        h_flex()
                            .gap(px(16.))
                            .when(into, |this| {
                                this.child(field(
                                    "generate-into",
                                    t("Collection"),
                                    190.,
                                    &self.into,
                                ))
                            })
                            .child(field("generate-count", t("How many"), 90., &self.count))
                            .child(field("generate-seed", t("Seed"), 90., &self.seed)),
                    )
                    .child(
                        h_flex()
                            .gap(px(16.))
                            .child(div().flex_1().min_w_0().child(self.render_status(cx)))
                            .child(
                                Button::new("start-generate")
                                    .primary()
                                    .label(label)
                                    .disabled(!self.is_ready(cx))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.start(window, cx)),
                                    ),
                            ),
                    ),
            )
    }
}
