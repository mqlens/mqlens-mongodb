//! Adding the documents of a file, or a pasted text, to a collection.

use crate::document::Place;
use crate::engine;
use crate::export::pick;
use crate::highlight;
use crate::language::{known, t, tf};
use crate::tasks::{State, Tasks, documents};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, EditorState, Input as TextInput, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    radio::{Radio, RadioGroup},
    table::{Column, DataTable, TableDelegate, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, IntoElement, PathPromptOptions,
    Role, SharedString, Subscription, Task, WeakEntity, Window, div, px, relative,
};
use mqlens_core::import::{
    Columns, Done, Existing, Format, Found, Import, Input, Kind, Preview, fits, format_of,
};
use mqlens_core::query_text::to_text;
use std::path::PathBuf;
use tokio::sync::mpsc::unbounded_channel;
use tokio::task::spawn_blocking;

/// How many documents the preview shows, and how much of them.
const SHOWN: usize = 50;
const SHOWN_CHARS: usize = 100_000;

const FORMATS: [Format; 3] = [Format::Csv, Format::Json, Format::Bson];
const FORMAT_NAMES: [&str; 3] = ["CSV", "JSON", "BSON"];
const SEPARATORS: [u8; 4] = *b",;\t|";
const QUOTES: [u8; 2] = *b"\"'";
const EXISTING: [Existing; 3] = [Existing::Skip, Existing::Replace, Existing::Stop];

const KINDS: [(Kind, &str); 6] = [
    (Kind::Text, "Text"),
    (Kind::Number, "Number"),
    (Kind::Bool, "True or false"),
    (Kind::Date, "Date"),
    (Kind::ObjectId, "ObjectId"),
    (Kind::Json, "JSON"),
];

fn name_of(kind: Kind) -> &'static str {
    let named = KINDS.iter().find(|(one, _)| *one == kind);
    named.map_or("", |(_, name)| name)
}

/// The first rows of a table, where each column's kind can be changed.
struct Cells {
    names: Vec<SharedString>,
    kinds: Vec<Kind>,
    rows: Vec<Vec<SharedString>>,
    view: WeakEntity<ImportView>,
}

impl TableDelegate for Cells {
    fn columns_count(&self, _: &App) -> usize {
        self.names.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        Column::new(self.names[ix].clone(), self.names[ix].clone())
            .width(180.)
            .movable(false)
    }

    fn render_th(
        &mut self,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let (name, kind, view) = (self.names[ix].clone(), self.kinds[ix], self.view.clone());
        let choose = Button::new(("kind", ix))
            .ghost()
            .xsmall()
            .label(known(name_of(kind)))
            .accessibility_label(format!("{name}, {}", known(name_of(kind))))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                KINDS.iter().fold(menu, |menu, (one, name)| {
                    let (one, view) = (*one, view.clone());
                    let item = PopupMenuItem::new(known(name)).checked(one == kind);
                    menu.item(item.on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.set_kind(ix, one, cx)).ok();
                    }))
                })
            });
        h_flex()
            .w_full()
            .gap(px(6.))
            .child(div().min_w_0().truncate().child(name))
            .child(
                div()
                    .flex_none()
                    .text_color(cx.theme().muted_foreground)
                    .child(choose),
            )
    }

    fn render_td(
        &mut self,
        row: usize,
        ix: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        let cell = self.rows[row].get(ix).cloned().unwrap_or_default();
        div()
            .truncate()
            .when(!fits(&cell, self.kinds[ix]), |this| {
                this.text_color(cx.theme().warning)
            })
            .child(cell)
    }

    fn cell_label(&self, row: usize, ix: usize, _: &App) -> Option<SharedString> {
        self.rows[row].get(ix).cloned()
    }
}

enum Shown {
    Table(Entity<TableState<Cells>>),
    Text(Entity<EditorState>),
}

pub struct ImportView {
    /// Without a collection it is asked for.
    place: Place,
    into: Entity<InputState>,
    /// Whether the text is read instead of the file.
    pasted: bool,
    path: Entity<InputState>,
    text: Entity<EditorState>,
    format: usize,
    columns: Columns,
    skip: Entity<InputState>,
    existing: usize,
    /// The name typed to confirm.
    name: Entity<InputState>,
    shown: Option<Shown>,
    /// What all of it has, once it is read.
    found: Option<Found>,
    /// How many documents were read so far.
    counted: u64,
    /// Why it cannot be read.
    error: Option<SharedString>,
    tasks: Entity<Tasks>,
    /// The number of the task that was started last.
    task: Option<usize>,
    _reading: Task<()>,
    _checking: Task<()>,
    _typed: Vec<Subscription>,
}

pub enum ImportEvent {
    /// The task with this number adds to this collection.
    Started(usize),
    /// To go back to where the import was asked for.
    Closed,
}

impl EventEmitter<ImportEvent> for ImportView {}

impl ImportView {
    pub fn new(place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let empty = |hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
            cx.new(|cx| InputState::new(window, cx).placeholder(hint))
        };
        let path = empty(t("The path of a file"), window, cx);
        let into = empty(t("A new one, or one that is there"), window, cx);
        let name = empty("", window, cx);
        let skip = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder("0")
                .validate(|typed, _| typed.is_empty() || typed.parse::<u16>().is_ok())
        });
        let text = cx.new(|cx| EditorState::new(window, cx).soft_wrap(false));
        let tasks = Tasks::all(cx);
        let mut typed = vec![cx.observe(&tasks, |_, _, cx| cx.notify())];
        for input in [&path, &skip] {
            typed.push(
                cx.subscribe_in(input, window, |this, _, event, window, cx| {
                    if matches!(event, InputEvent::Change) {
                        this.read(true, window, cx);
                    }
                }),
            );
        }
        typed.push(
            cx.subscribe_in(&text, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.read(true, window, cx);
                }
            }),
        );
        for input in [&into, &name] {
            typed.push(cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
        }
        Self {
            place,
            into,
            pasted: false,
            path,
            text,
            format: 0,
            columns: Columns::default(),
            skip,
            existing: 0,
            name,
            shown: None,
            found: None,
            counted: 0,
            error: None,
            tasks,
            task: None,
            _reading: Task::ready(()),
            _checking: Task::ready(()),
            _typed: typed,
        }
    }

    /// What is asked for on screen, once something is chosen.
    fn import(&self, cx: &App) -> Option<Import> {
        let input = if self.pasted {
            let text = self.text.read(cx).value();
            Input::Text((!text.trim().is_empty()).then(|| text.to_string())?)
        } else {
            let path = PathBuf::from(self.path.read(cx).value().to_string());
            Input::File(path.is_file().then_some(path)?)
        };
        Some(Import {
            input,
            format: FORMATS[self.format],
            columns: Columns {
                skip: self.skip.read(cx).value().parse().unwrap_or(0),
                ..self.columns.clone()
            },
        })
    }

    /// Shows the start of what is chosen, and then reads all of it. What it
    /// looks like decides how to read it if it is `new`.
    fn read(&mut self, new: bool, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        (self.shown, self.found, self.error, self.task) = Default::default();
        self.counted = 0;
        (self._reading, self._checking) = (Task::ready(()), Task::ready(()));
        self.columns.kinds.clear();
        let Some(mut import) = self.import(cx) else {
            return;
        };
        if new {
            import.format = match &import.input {
                Input::File(path) => format_of(path),
                Input::Text(text) if text.trim_start().starts_with(['{', '[']) => Format::Json,
                Input::Text(_) => Format::Csv,
            };
            let format = FORMATS.iter().position(|one| *one == import.format);
            self.format = format.unwrap_or(0);
        }
        let read = engine::run(async move {
            let read = spawn_blocking(move || {
                if new && import.format == Format::Csv {
                    import.columns.separator = import.separator()?;
                }
                Ok((import.columns.separator, import.preview(SHOWN)?))
            });
            read.await.map_err(|error| error.to_string())?
        });
        self._reading = cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                match read {
                    Ok((separator, preview)) => {
                        this.columns.separator = separator;
                        this.show(preview, window, cx);
                        this.check(cx);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn show(&mut self, preview: Preview, window: &mut Window, cx: &mut Context<Self>) {
        if FORMATS[self.format] == Format::Csv {
            let view = cx.weak_entity();
            let (names, kinds): (Vec<_>, Vec<_>) = preview.columns.into_iter().unzip();
            self.columns.kinds = kinds.clone();
            let rows = preview.rows.into_iter();
            let cells = Cells {
                names: names.into_iter().map(Into::into).collect(),
                kinds,
                rows: rows
                    .map(|row| row.into_iter().map(Into::into).collect())
                    .collect(),
                view,
            };
            let table = cx.new(|cx| TableState::new(cells, window, cx).sortable(false));
            self.shown = Some(Shown::Table(table));
            return;
        }
        let texts: Vec<_> = preview.documents.iter().map(to_text).collect();
        let text: String = texts.join("\n").chars().take(SHOWN_CHARS).collect();
        let editor = cx.new(|cx| {
            let mut editor = EditorState::new(window, cx).soft_wrap(false);
            editor.set_highlighter_factory(highlight::factory(), cx);
            editor.set_value(text, window, cx);
            editor
        });
        self.shown = Some(Shown::Text(editor));
    }

    /// Counts the documents, and looks for what is wrong with them.
    fn check(&mut self, cx: &mut Context<Self>) {
        (self.found, self.error, self.counted) = Default::default();
        let Some(import) = self.import(cx) else {
            return;
        };
        let (tell, mut told) = unbounded_channel();
        let check = engine::run(async move {
            // Nobody listens any more once something else is chosen.
            let check = spawn_blocking(move || import.check(&|count| tell.send(count).is_ok()));
            check.await.map_err(|error| error.to_string())?
        });
        self._checking = cx.spawn(async move |this, cx| {
            while let Some(count) = told.recv().await {
                this.update(cx, |this, cx| {
                    this.counted = count;
                    cx.notify();
                })
                .ok();
            }
            let checked = check.await;
            this.update(cx, |this, cx| {
                match checked {
                    Ok(found) => this.found = Some(found),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn set_kind(&mut self, ix: usize, kind: Kind, cx: &mut Context<Self>) {
        self.columns.kinds[ix] = kind;
        if let Some(Shown::Table(table)) = &self.shown {
            table.update(cx, |table, cx| {
                table.delegate_mut().kinds[ix] = kind;
                cx.notify();
            });
        }
        self.check(cx);
        cx.notify();
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            this.update_in(cx, |this, window, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        let path = paths
                            .first()
                            .map(|path| path.to_string_lossy().into_owned());
                        this.path.update(cx, |input, cx| {
                            input.set_value(path.unwrap_or_default(), window, cx)
                        });
                        this.read(true, window, cx);
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string().into()),
                    // Nothing was chosen.
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// The collection it goes into.
    fn collection(&self, cx: &App) -> String {
        match self.place.collection.is_empty() {
            true => self.into.read(cx).value().trim().to_string(),
            false => self.place.collection.clone(),
        }
    }

    /// Whether the name has to be typed, as documents may be lost.
    fn asks_for_name(&self) -> bool {
        EXISTING[self.existing] == Existing::Replace && self.place.connection.asks_for_name()
    }

    fn is_running(&self, cx: &App) -> bool {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        matches!(state, Some((State::Running(_), _)))
    }

    fn is_ready(&self, cx: &App) -> bool {
        let collection = self.collection(cx);
        let some = self.found.as_ref().is_none_or(|found| found.documents > 0);
        let confirmed = !self.asks_for_name() || self.name.read(cx).value() == collection.as_str();
        self.shown.is_some()
            && self.error.is_none()
            && some
            && confirmed
            && !collection.is_empty()
            && !self.is_running(cx)
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        let Some(import) = self.import(cx).filter(|_| self.is_ready(cx)) else {
            return;
        };
        let place = Place {
            collection: self.collection(cx),
            ..self.place.clone()
        };
        let from = match &import.input {
            Input::File(path) => path.file_name().unwrap_or_default().to_string_lossy(),
            Input::Text(_) => t("pasted text").into(),
        };
        let name = tf(
            "Import {name} into {place}",
            &[("name", &from), ("place", &place.to_string())],
        );
        let total = self.found.as_ref().map(|found| found.documents);
        let existing = EXISTING[self.existing];
        let task = self.tasks.update(cx, |tasks, cx| {
            tasks.start(name, total, None, cx, |tell| async move {
                let tell = |done| {
                    tell.send(done).ok();
                };
                let (database, collection) = (&place.database, &place.collection);
                let connection = &place.connection;
                // The name was typed if it had to be.
                let done = connection
                    .import(database, collection, &import, existing, true, &tell)
                    .await?;
                Ok(outcome(done))
            })
        });
        self.task = Some(task);
        cx.emit(ImportEvent::Started(task));
        cx.notify();
    }

    fn change(
        &mut self,
        change: impl FnOnce(&mut Columns),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        change(&mut self.columns);
        self.read(false, window, cx);
    }

    fn render_source(&self, cx: &Context<Self>) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let from = RadioGroup::horizontal("import-from")
            .flex_none()
            .selected_index(Some(usize::from(self.pasted)))
            .children([
                Radio::new(("from", 0usize)).label(t("A file")),
                Radio::new(("from", 1usize)).label(t("Pasted text")),
            ])
            .on_click(cx.listener(|this, ix: &usize, window, cx| {
                this.pasted = *ix == 1;
                this.read(true, window, cx);
            }));
        let source = if self.pasted {
            div()
                .id("import-text")
                .test_support()
                .h(px(180.))
                .border_1()
                .border_color(cx.theme().border)
                .rounded(cx.theme().radius)
                .overflow_hidden()
                .child(
                    Editor::new(&self.text)
                        .bordered(false)
                        .aria_label(t("Text to import"))
                        .font_family(mono)
                        .h(relative(1.)),
                )
                .into_any_element()
        } else {
            h_flex()
                .gap(px(8.))
                .child(
                    div().flex_1().min_w_0().child(
                        TextInput::new(&self.path)
                            .id("import-path")
                            .aria_label(t("File"))
                            .font_family(mono),
                    ),
                )
                .child(
                    Button::new("import-browse")
                        .outline()
                        .label(t("Browse"))
                        .on_click(cx.listener(|this, _, window, cx| this.browse(window, cx))),
                )
                .into_any_element()
        };
        v_flex().flex_none().gap(px(10.)).child(from).child(source)
    }

    fn check_box(
        &self,
        id: &'static str,
        name: &'static str,
        checked: bool,
        cx: &Context<Self>,
        change: impl Fn(&mut Columns, bool) + 'static,
    ) -> Checkbox {
        let change = cx.listener(move |this, checked: &bool, window, cx| {
            this.change(|columns| change(columns, *checked), window, cx)
        });
        Checkbox::new(id)
            .label(name)
            .checked(checked)
            .on_click(change)
    }

    fn render_columns(&self, cx: &Context<Self>) -> impl IntoElement {
        let columns = &self.columns;
        let separator = SEPARATORS.iter().position(|one| *one == columns.separator);
        let quote = QUOTES.iter().position(|one| *one == columns.quote);
        v_flex()
            .flex_none()
            .gap(px(12.))
            .child(
                h_flex()
                    .gap(px(10.))
                    .child(pick(
                        "import-separator",
                        t("Separator"),
                        &["Comma", "Semicolon", "Tab", "Bar"],
                        separator.unwrap_or(0),
                        cx,
                        |this: &mut Self, ix, window, cx| {
                            this.change(|to| to.separator = SEPARATORS[ix], window, cx)
                        },
                    ))
                    .child(pick(
                        "import-quote",
                        t("Quotes"),
                        &["Double", "Single"],
                        quote.unwrap_or(0),
                        cx,
                        |this: &mut Self, ix, window, cx| {
                            this.change(|to| to.quote = QUOTES[ix], window, cx)
                        },
                    ))
                    .child(
                        v_flex()
                            .flex_1()
                            .gap(px(5.))
                            .child(
                                div()
                                    .text_color(cx.theme().muted_foreground)
                                    .child(t("Skip lines")),
                            )
                            .child(
                                TextInput::new(&self.skip)
                                    .id("import-skip")
                                    .aria_label(t("Skip lines at the top")),
                            ),
                    ),
            )
            .child(self.check_box(
                "import-names",
                t("The first row has the field names"),
                columns.named,
                cx,
                |columns, named| columns.named = named,
            ))
            .child(self.check_box(
                "import-empty",
                t("Leave out empty values"),
                columns.leave_out_empty,
                cx,
                |columns, leave_out| columns.leave_out_empty = leave_out,
            ))
    }

    fn render_form(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        // A text cannot be BSON, which is the last one.
        let formats = &FORMAT_NAMES[..FORMAT_NAMES.len() - usize::from(self.pasted)];
        let format = pick(
            "import-format",
            t("Format"),
            formats,
            self.format,
            cx,
            |this: &mut Self, ix, window, cx| {
                this.format = ix;
                this.read(false, window, cx);
            },
        );
        let existing = [t("Skip it"), t("Replace it"), t("Stop the import")];
        let existing = existing
            .iter()
            .enumerate()
            .map(|(ix, name)| Radio::new(("existing", ix)).label(*name));
        let collection = self.collection(cx);
        v_flex()
            .id("import-form")
            .w(px(360.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p(px(16.))
            .gap(px(14.))
            .border_r_1()
            .border_color(cx.theme().border)
            .child(self.render_source(cx))
            .when(self.place.collection.is_empty(), |form| {
                form.child(
                    v_flex()
                        .flex_none()
                        .gap(px(5.))
                        .child(div().text_color(muted).child(t("Into the collection")))
                        .child(
                            TextInput::new(&self.into)
                                .id("import-into")
                                .aria_label(t("Into the collection")),
                        ),
                )
            })
            .child(h_flex().flex_none().child(format))
            .when(FORMATS[self.format] == Format::Csv, |form| {
                form.child(self.render_columns(cx))
            })
            .child(
                v_flex()
                    .flex_none()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_color(muted)
                            .child(t("If a document with the same _id is there")),
                    )
                    .child(
                        RadioGroup::vertical("import-existing")
                            .flex_none()
                            .selected_index(Some(self.existing))
                            .children(existing)
                            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                                this.existing = *ix;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.asks_for_name() && !collection.is_empty(), |form| {
                form.child(
                    v_flex()
                        .flex_none()
                        .gap(px(6.))
                        .child(tf("Type {name} to confirm.", &[("name", &collection)]))
                        .child(
                            TextInput::new(&self.name)
                                .id("import-confirm")
                                .aria_label(t("Collection name"))
                                .font_family(mono),
                        ),
                )
            })
    }

    fn render_preview(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let note = |note: &'static str| {
            div()
                .id("import-note")
                .role(Role::Status)
                .aria_label(note)
                .test_support()
                .p(px(16.))
                .text_color(muted)
                .child(note)
                .into_any_element()
        };
        let chosen = self.import(cx).is_some();
        let (hint, shown) = match &self.shown {
            Some(Shown::Table(table)) => (
                t("Pick a type beside each field name"),
                DataTable::new(table).bordered(false).into_any_element(),
            ),
            Some(Shown::Text(editor)) => (
                "",
                Editor::new(editor)
                    .readonly(true)
                    .bordered(false)
                    .aria_label(t("Preview"))
                    .font_family(cx.theme().mono_font_family.clone())
                    .h(relative(1.))
                    .into_any_element(),
            ),
            None if self.error.is_some() => ("", note(t("There is nothing to show."))),
            None if chosen => ("", note(t("Reading"))),
            None if self.pasted => ("", note(t("Paste documents or a table on the left."))),
            None => ("", note(t("Choose a file to see what is in it."))),
        };
        let misfits = self.found.as_ref().and_then(|found| {
            let first = found.first_as_text.as_ref()?;
            let value: String = first.value.chars().take(40).collect();
            let it = match found.as_text {
                1 => t("It will be imported as text.").into(),
                count => tf(
                    "{count} values like this will be imported as text.",
                    &[("count", &count.to_string())],
                ),
            };
            let (line, field) = (first.line.to_string(), first.column.to_string());
            let values = [("line", &*line), ("value", &value), ("field", &field)];
            let first = tf("Line {line} has \"{value}\" in {field}.", &values);
            Some(SharedString::from(format!("{first} {it}")))
        });
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .h(px(44.))
                    .flex_none()
                    .px(px(16.))
                    .gap(px(12.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(t("Preview")))
                    .child(div().text_color(muted).child(hint)),
            )
            .child(div().flex_1().min_h_0().child(shown))
            .children(misfits.map(|misfits| {
                div()
                    .id("import-misfits")
                    .role(Role::Status)
                    .aria_label(misfits.clone())
                    .test_support()
                    .flex_none()
                    .p(px(16.))
                    .text_color(cx.theme().warning)
                    .child(misfits)
            }))
    }

    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        let error = match &state {
            _ if self.error.is_some() => self.error.as_ref(),
            Some((State::Failed(error), _)) => Some(error),
            _ => None,
        };
        if let Some(error) = error {
            return alert("import-error", error).into_any_element();
        }
        let text: SharedString = match (state, &self.found) {
            (Some((_, status)), _) => status,
            (None, Some(found)) if found.documents == 0 => {
                t("There are no documents in it.").into()
            }
            (None, None) if self.counted > 0 => tf(
                "Reading, {documents} so far",
                &[("documents", &documents(self.counted))],
            )
            .into(),
            _ => t("It goes on in the background.").into(),
        };
        div()
            .id("import-status")
            .role(Role::Status)
            .aria_label(text.clone())
            .test_support()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    }
}

/// What became of the documents, in words.
fn outcome(done: Done) -> String {
    let mut parts = vec![match done.added {
        0 if done.replaced == 0 => t("Nothing added").into(),
        count => tf("{documents} added", &[("documents", &documents(count))]),
    }];
    if done.replaced > 0 {
        parts.push(tf(
            "{count} replaced",
            &[("count", &done.replaced.to_string())],
        ));
    }
    if done.skipped > 0 {
        parts.push(tf(
            "{count} skipped",
            &[("count", &done.skipped.to_string())],
        ));
    }
    match done.as_text {
        0 => {}
        1 => parts.push(t("1 value kept as text").into()),
        count => parts.push(tf(
            "{count} values kept as text",
            &[("count", &count.to_string())],
        )),
    }
    parts.join(", ")
}

impl Render for ImportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match &self.found {
            Some(found) => tf(
                "Import {documents}",
                &[("documents", &documents(found.documents))],
            ),
            None => t("Import").into(),
        };
        let into = match self.place.collection.is_empty() {
            true => self.place.database.clone(),
            false => self.place.to_string(),
        };
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .child(
                        Button::new("close-import")
                            .ghost()
                            .small()
                            .icon(IconName::ArrowLeft)
                            .accessibility_label(t("Back"))
                            .tooltip(t("Back"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(ImportEvent::Closed))),
                    )
                    .child(title(tf("Import into {place}", &[("place", &into)]))),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.render_form(cx))
                    .child(self.render_preview(cx)),
            )
            .child(
                h_flex()
                    .h(px(52.))
                    .flex_none()
                    .px(px(16.))
                    .gap(px(16.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().min_w_0().child(self.render_status(cx)))
                    .child(
                        Button::new("start-import")
                            .primary()
                            .icon(IconName::Upload)
                            .label(label)
                            .disabled(!self.is_ready(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                    ),
            )
    }
}
