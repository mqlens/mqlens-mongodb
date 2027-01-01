//! Writing the documents of a collection to a file.

use crate::document::Place;
use crate::engine;
use crate::highlight;
use crate::language::{known, t, tf};
use crate::tasks::{State, Tasks, documents};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    radio::{Radio, RadioGroup},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, EventEmitter, FontWeight, IntoElement, Role,
    SharedString, Subscription, Task, Window, div, px, relative, uniform_list,
};
use mqlens_core::export::options::{ExportOptions, JsonMode, XlsxAlign};
use mqlens_core::export::{Export, Format, Source, fields_of, text_of};
use mqlens_core::query_text::Document;
use std::collections::HashSet;
use std::path::PathBuf;

/// How many documents the preview shows, and how much of them.
const SHOWN: usize = 12;
const SHOWN_CHARS: usize = 100_000;

const FORMATS: [(Format, &str, &str); 5] = [
    (Format::Csv, "CSV", "csv"),
    (Format::Json, "JSON", "json"),
    (Format::JsonLines, "JSON, a document on each line", "ndjson"),
    (Format::Bson, "BSON", "bson"),
    (Format::Excel, "Excel", "xlsx"),
];

/// Documents to choose from.
pub struct Choice {
    pub name: &'static str,
    pub source: Source,
}

pub struct ExportView {
    place: Place,
    choices: Vec<Choice>,
    /// How many documents each has, once known.
    counts: Vec<Option<u64>>,
    chosen: usize,
    format: usize,
    options: ExportOptions,
    /// The first documents, and the fields they have.
    sample: Vec<Document>,
    fields: Vec<SharedString>,
    ticked: HashSet<SharedString>,
    preview: Entity<EditorState>,
    /// Why there is no preview.
    note: Option<SharedString>,
    most: Entity<InputState>,
    path: Entity<InputState>,
    /// The file that was agreed to replace.
    agreed: Option<PathBuf>,
    error: Option<SharedString>,
    tasks: Entity<Tasks>,
    /// The number of the task that was started last.
    task: Option<usize>,
    _counting: Vec<Task<()>>,
    _sampling: Task<()>,
    _watching: [Subscription; 2],
}

/// To go back to where the export was asked for.
pub struct Closed;

impl EventEmitter<Closed> for ExportView {}

fn is_top(field: &str) -> bool {
    !field.contains('.')
}

/// Asks before the file at `path` is lost.
pub fn ask_to_replace(
    path: PathBuf,
    window: &mut Window,
    cx: &mut App,
    agreed: impl Fn(&mut App) + 'static,
) {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let title: SharedString = tf("Replace {name}?", &[("name", &name)]).into();
    let agreed = std::rc::Rc::new(agreed);
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let agreed = agreed.clone();
        dialog
            .confirm()
            .title(title.clone())
            .description(t(
                "There is a file with this name. What it holds will be lost.",
            ))
            .ok_text(t("Replace"))
            .cancel_text(t("Keep it"))
            .on_ok(move |_, _, cx| {
                agreed(cx);
                true
            })
    });
}

impl ExportView {
    /// `choices` has at least one, and `chosen` is one of them.
    pub fn new(
        place: Place,
        choices: Vec<Choice>,
        chosen: usize,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let preview = cx.new(|cx| {
            let mut preview = EditorState::new(window, cx).soft_wrap(false);
            preview.set_highlighter_factory(highlight::factory(), cx);
            preview
        });
        // What a collection may be called, a file may not.
        let name = place
            .collection
            .replace(|c: char| c.is_control() || r#"/\:*?"<>|"#.contains(c), "_");
        let folder = std::env::home_dir().unwrap_or_default();
        let file = folder.join(format!("{name}.csv"));
        let path = cx.new(|cx| {
            InputState::new(window, cx).default_value(file.to_string_lossy().into_owned())
        });
        let most = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("All"))
                .validate(|typed, _| typed.is_empty() || typed.parse::<u32>().is_ok())
        });
        let tasks = Tasks::all(cx);
        let watching = [
            cx.subscribe_in(&most, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.refresh(window, cx);
                }
            }),
            cx.observe(&tasks, |_, _, cx| cx.notify()),
        ];
        let mut this = Self {
            counts: choices.iter().map(|_| None).collect(),
            place,
            choices,
            chosen,
            format: 0,
            options: ExportOptions::default(),
            sample: Vec::new(),
            fields: Vec::new(),
            ticked: HashSet::new(),
            preview,
            note: None,
            most,
            path,
            agreed: None,
            error: None,
            tasks,
            task: None,
            _counting: Vec::new(),
            _sampling: Task::ready(()),
            _watching: watching,
        };
        this._counting = (0..this.choices.len())
            .filter_map(|ix| this.count(ix, cx))
            .collect();
        this.read(window, cx);
        this
    }

    fn count(&mut self, ix: usize, cx: &mut Context<Self>) -> Option<Task<()>> {
        let (query, skip) = match &self.choices[ix].source {
            Source::Documents(documents) => {
                self.counts[ix] = Some(documents.len() as u64);
                return None;
            }
            Source::Find { query, skip, .. } => (query.clone(), *skip),
            Source::Pipeline(_) => return None,
        };
        let place = self.place.clone();
        let count = engine::run(async move {
            let (database, collection) = (&place.database, &place.collection);
            place.connection.count(database, collection, &query).await
        });
        Some(cx.spawn(async move |this, cx| {
            // It can be exported without a count too.
            let count = count.await.ok();
            this.update(cx, |this, cx| {
                this.counts[ix] = count.map(|count| count.saturating_sub(skip));
                cx.notify();
            })
            .ok();
        }))
    }

    /// Reads the first of the chosen documents.
    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (place, export) = (self.place.clone(), self.export(cx));
        let read = engine::run(async move {
            let sample = place.connection.export_sample(&export).await?;
            let fields = fields_of(&sample);
            Ok((sample, fields))
        });
        (self.sample, self.fields) = Default::default();
        self.ticked.clear();
        self.show(t("Reading documents").into(), window, cx);
        self._sampling = cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| match read {
                Ok((sample, fields)) => {
                    this.sample = sample;
                    this.fields = fields.into_iter().map(Into::into).collect();
                    this.tick_all(true);
                    if this.sample.is_empty() {
                        this.show(t("There are no documents.").into(), window, cx);
                    }
                    this.refresh(window, cx);
                }
                Err(error) => this.show(error.into(), window, cx),
            })
            .ok();
        });
    }

    /// All fields are those that are in no other.
    fn tick_all(&mut self, all: bool) {
        let fields = self.fields.iter().filter(|field| all && is_top(field));
        self.ticked = fields.cloned().collect();
    }

    fn has_all(&self) -> bool {
        let top = self.fields.iter().filter(|field| is_top(field)).count();
        self.ticked.len() == top && self.ticked.iter().all(|field| is_top(field))
    }

    /// What is asked for on screen.
    fn export(&self, cx: &App) -> Export {
        let mut source = self.choices[self.chosen].source.clone();
        if let Source::Find { most, .. } = &mut source {
            *most = self.most.read(cx).value().parse().ok();
        }
        let ticked = self
            .fields
            .iter()
            .filter(|field| self.ticked.contains(*field));
        let ticked = ticked.map(|field| field.to_string()).collect();
        Export {
            database: self.place.database.clone(),
            collection: self.place.collection.clone(),
            source,
            format: FORMATS[self.format].0,
            options: ExportOptions {
                // Documents after the first ones may have other fields.
                fields: (!self.has_all()).then_some(ticked),
                ..self.options.clone()
            },
        }
    }

    /// Shows `note` where the preview would be.
    fn show(&mut self, note: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.note = Some(note);
        self.preview
            .update(cx, |preview, cx| preview.set_value("", window, cx));
        cx.notify();
    }

    /// How many documents the preview shows.
    fn shown(&self, cx: &App) -> usize {
        let total = self.total(cx).unwrap_or(u64::MAX);
        SHOWN
            .min(self.sample.len())
            .min(total.try_into().unwrap_or(SHOWN))
    }

    /// Writes the preview for what is chosen now.
    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if self.sample.is_empty() {
            return;
        }
        let export = self.export(cx);
        let shown = &self.sample[..self.shown(cx)];
        match text_of(shown, export.format, &export.options) {
            Ok(text) => {
                let text: String = text.chars().take(SHOWN_CHARS).collect();
                self.note = None;
                self.preview
                    .update(cx, |preview, cx| preview.set_value(text, window, cx));
            }
            Err(error) => self.show(error.into(), window, cx),
        }
    }

    fn change(
        &mut self,
        change: impl FnOnce(&mut ExportOptions),
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        change(&mut self.options);
        self.refresh(window, cx);
    }

    fn choose_format(&mut self, format: usize, window: &mut Window, cx: &mut Context<Self>) {
        let path = self.path.read(cx).value();
        if let Some(name) = path.strip_suffix(FORMATS[self.format].2) {
            let path = format!("{name}{}", FORMATS[format].2);
            self.path
                .update(cx, |input, cx| input.set_value(path, window, cx));
        }
        self.format = format;
        self.refresh(window, cx);
    }

    fn browse(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let typed = PathBuf::from(self.path.read(cx).value().to_string());
        let home = std::env::home_dir().unwrap_or_default();
        let folder = typed.parent().filter(|folder| folder.is_dir());
        let name = typed.file_name().map(|name| name.to_string_lossy());
        let chosen = cx.prompt_for_new_path(folder.unwrap_or(&home), name.as_deref());
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            this.update_in(cx, |this, window, cx| {
                match chosen {
                    Ok(Ok(Some(path))) => {
                        let text = path.to_string_lossy().into_owned();
                        this.path
                            .update(cx, |input, cx| input.set_value(text, window, cx));
                        this.error = None;
                        // The system has asked about replacing it.
                        this.agreed = Some(path);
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

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        self.error = None;
        let path = PathBuf::from(self.path.read(cx).value().to_string());
        if !path.is_absolute() || path.is_dir() {
            self.error = Some(t("Type the whole path of a file, or choose one.").into());
            return;
        }
        if self.agreed.take().as_ref() != Some(&path) && path.exists() {
            let this = cx.entity();
            ask_to_replace(path.clone(), window, cx, move |cx| {
                this.update(cx, |this, cx| this.write(path.clone(), cx));
            });
            return;
        }
        self.write(path, cx);
    }

    fn write(&mut self, path: PathBuf, cx: &mut Context<Self>) {
        let (place, export) = (self.place.clone(), self.export(cx));
        let format = match FORMATS[self.format] {
            (Format::JsonLines, ..) => t("JSON lines"),
            (_, name, _) => name,
        };
        let name = tf(
            "Export {place} to {format}",
            &[("place", &place.to_string()), ("format", format)],
        );
        let (total, file) = (self.total(cx), path.clone());
        let task = self.tasks.update(cx, |tasks, cx| {
            tasks.start(name, total, Some(file), cx, |tell| async move {
                let tell = |done| {
                    tell.send(done).ok();
                };
                let done = place.connection.export(&export, &path, &tell).await?;
                Ok(documents(done))
            })
        });
        self.task = Some(task);
        cx.notify();
    }

    /// How many documents there will be, if that is known.
    fn total(&self, cx: &App) -> Option<u64> {
        let count = self.counts[self.chosen];
        match self.export(cx).source {
            Source::Find { most, .. } => {
                count.map(|count| most.map_or(count, |most| most.min(count)))
            }
            _ => count,
        }
    }

    /// How the last export stands.
    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        let error = match &state {
            _ if self.error.is_some() => self.error.as_ref(),
            Some((State::Failed(error), _)) => Some(error),
            _ => None,
        };
        if let Some(error) = error {
            return alert("export-error", error).into_any_element();
        }
        let text: SharedString = match state {
            None => t("It goes on in the background.").into(),
            Some((State::Finished(_), done)) => {
                let one = done.starts_with("1 ");
                let done = [("documents", done.as_ref())];
                match one {
                    true => tf("{documents} is in the file.", &done),
                    false => tf("{documents} are in the file.", &done),
                }
                .into()
            }
            Some((_, status)) => status,
        };
        div()
            .id("export-status")
            .role(Role::Status)
            .aria_label(text.clone())
            .test_support()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    }

    fn check(
        &self,
        id: &'static str,
        name: &'static str,
        checked: bool,
        cx: &Context<Self>,
        change: impl Fn(&mut ExportOptions, bool) + 'static,
    ) -> Checkbox {
        let change = cx.listener(move |this, checked: &bool, window, cx| {
            this.change(|options| change(options, *checked), window, cx)
        });
        Checkbox::new(id)
            .label(name)
            .checked(checked)
            .on_click(change)
    }

    fn render_options(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let (csv, excel) = (&self.options.csv, &self.options.xlsx);
        match FORMATS[self.format].0 {
            Format::Bson => Vec::new(),
            Format::Json | Format::JsonLines => {
                let exact = self.options.json_mode == JsonMode::Canonical;
                let exact = self.check(
                    "export-exact",
                    t("Write the type of every number"),
                    exact,
                    cx,
                    |options, exact| {
                        options.json_mode = match exact {
                            true => JsonMode::Canonical,
                            false => JsonMode::Relaxed,
                        }
                    },
                );
                vec![exact.into_any_element()]
            }
            Format::Csv => {
                const MARKS: [&str; 4] = [",", ";", "\t", "|"];
                const ENDS: [&str; 2] = ["\n", "\r\n"];
                const QUOTES: [&str; 2] = ["\"", "'"];
                let at = |all: &[&str], one: &str| all.iter().position(|other| *other == one);
                let names = self.check(
                    "export-names",
                    t("Start with the field names"),
                    csv.include_headers,
                    cx,
                    |options, names| options.csv.include_headers = names,
                );
                let nulls = self.check(
                    "export-nulls",
                    t("Leave null values empty"),
                    csv.null_as_empty,
                    cx,
                    |options, empty| options.csv.null_as_empty = empty,
                );
                let marks = h_flex()
                    .gap(px(10.))
                    .child(pick(
                        "export-separator",
                        t("Separator"),
                        &["Comma", "Semicolon", "Tab", "Bar"],
                        at(&MARKS, &csv.delimiter).unwrap_or(0),
                        cx,
                        |this: &mut Self, ix, window, cx| {
                            this.change(|to| to.csv.delimiter = MARKS[ix].into(), window, cx)
                        },
                    ))
                    .child(pick(
                        "export-quote",
                        t("Quotes"),
                        &["Double", "Single"],
                        at(&QUOTES, &csv.quote).unwrap_or(0),
                        cx,
                        |this: &mut Self, ix, window, cx| {
                            this.change(|to| to.csv.quote = QUOTES[ix].into(), window, cx)
                        },
                    ))
                    .child(pick(
                        "export-ending",
                        t("Line ending"),
                        &["LF", "CRLF"],
                        at(&ENDS, &csv.record_separator).unwrap_or(0),
                        cx,
                        |this: &mut Self, ix, window, cx| {
                            this.change(|to| to.csv.record_separator = ENDS[ix].into(), window, cx)
                        },
                    ));
                vec![
                    names.into_any_element(),
                    nulls.into_any_element(),
                    marks.into_any_element(),
                ]
            }
            Format::Excel => {
                const SIDES: [XlsxAlign; 3] =
                    [XlsxAlign::Left, XlsxAlign::Center, XlsxAlign::Right];
                let side = SIDES.iter().position(|side| *side == excel.alignment);
                let names = self.check(
                    "export-names",
                    t("Start with the field names"),
                    excel.include_headers,
                    cx,
                    |options, names| options.xlsx.include_headers = names,
                );
                let bold = self.check(
                    "export-bold",
                    t("Make the field names bold"),
                    excel.bold_headers,
                    cx,
                    |options, bold| options.xlsx.bold_headers = bold,
                );
                let fit = self.check(
                    "export-fit",
                    t("Fit the columns to what they hold"),
                    excel.auto_size,
                    cx,
                    |options, fit| options.xlsx.auto_size = fit,
                );
                let align = pick(
                    "export-align",
                    t("Alignment"),
                    &["Left", "Center", "Right"],
                    side.unwrap_or(0),
                    cx,
                    |this: &mut Self, ix, window, cx| {
                        this.change(|to| to.xlsx.alignment = SIDES[ix], window, cx)
                    },
                );
                vec![
                    names.into_any_element(),
                    bold.into_any_element(),
                    fit.into_any_element(),
                    h_flex().child(align).into_any_element(),
                ]
            }
        }
    }

    fn render_fields(&self, cx: &Context<Self>) -> impl IntoElement {
        let all = self.has_all();
        let list = uniform_list(
            "export-fields",
            self.fields.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                let row = |ix: usize| {
                    let field = this.fields[ix].clone();
                    let depth = field.matches('.').count();
                    let toggle = {
                        let field = field.clone();
                        cx.listener(move |this, ticked: &bool, window, cx| {
                            match ticked {
                                true => this.ticked.insert(field.clone()),
                                false => this.ticked.remove(&field),
                            };
                            this.refresh(window, cx);
                        })
                    };
                    h_flex().h(px(26.)).pl(px(18. * depth as f32)).child(
                        Checkbox::new(("field", ix))
                            .checked(this.ticked.contains(&field))
                            .label(field)
                            .on_click(toggle),
                    )
                };
                range.map(row).collect::<Vec<_>>()
            }),
        );
        v_flex()
            .flex_1()
            .min_h(px(120.))
            .gap(px(6.))
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_color(cx.theme().muted_foreground).child(tf(
                        "Fields, {picked} of {total}",
                        &[
                            ("picked", &self.ticked.len().to_string()),
                            ("total", &self.fields.len().to_string()),
                        ],
                    )))
                    .child(
                        Button::new("fields-all")
                            .link()
                            .small()
                            .label(if all {
                                t("Select none")
                            } else {
                                t("Select all")
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.tick_all(!all);
                                this.refresh(window, cx);
                            })),
                    ),
            )
            .child(list.flex_1())
    }

    fn render_form(&self, cx: &Context<Self>) -> impl IntoElement {
        let choices = self.choices.iter().enumerate().map(|(ix, choice)| {
            let label = match self.counts[ix] {
                Some(count) => format!("{}, {}", choice.name, documents(count)),
                None => choice.name.to_string(),
            };
            Radio::new(("what", ix)).label(label)
        });
        let limits = matches!(self.choices[self.chosen].source, Source::Find { .. });
        let formats = &[
            FORMATS[0].1,
            FORMATS[1].1,
            FORMATS[2].1,
            FORMATS[3].1,
            FORMATS[4].1,
        ];
        v_flex()
            .w(px(360.))
            .flex_none()
            .h_full()
            .p(px(16.))
            .gap(px(12.))
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                RadioGroup::vertical("export-what")
                    .flex_none()
                    .selected_index(Some(self.chosen))
                    .children(choices)
                    .on_click(cx.listener(|this, ix: &usize, window, cx| {
                        this.chosen = *ix;
                        this.read(window, cx);
                    })),
            )
            .when(limits, |form| {
                form.child(
                    h_flex()
                        .gap(px(10.))
                        .child(
                            div()
                                .text_color(cx.theme().muted_foreground)
                                .child(t("No more than")),
                        )
                        .child(
                            div().w(px(120.)).child(
                                Input::new(&self.most)
                                    .id("export-most")
                                    .aria_label(t("No more than")),
                            ),
                        ),
                )
            })
            .child(div().h(px(54.)).flex_none().child(pick(
                "export-format",
                t("Format"),
                formats,
                self.format,
                cx,
                Self::choose_format,
            )))
            .children(self.render_options(cx))
            .child(self.render_fields(cx))
    }

    fn render_preview(&self, cx: &Context<Self>) -> impl IntoElement {
        let read = matches!(self.choices[self.chosen].source, Source::Documents(_));
        let shown = self.shown(cx) as u64;
        let copy = if read {
            t("Copy all")
        } else {
            t("Copy preview")
        };
        let preview = match &self.note {
            Some(note) => div()
                .id("export-note")
                .role(Role::Status)
                .aria_label(note.clone())
                .test_support()
                .p(px(16.))
                .text_color(cx.theme().muted_foreground)
                .child(note.clone())
                .into_any_element(),
            None => Editor::new(&self.preview)
                .readonly(true)
                .bordered(false)
                .aria_label(t("Preview"))
                .font_family(cx.theme().mono_font_family.clone())
                .h(relative(1.))
                .into_any_element(),
        };
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .h(px(44.))
                    .flex_none()
                    .px(px(16.))
                    .gap(px(8.))
                    .child(div().font_weight(FontWeight::MEDIUM).child(t("Preview")))
                    .when(self.note.is_none(), |head| {
                        head.child(
                            div()
                                .flex_1()
                                .text_color(cx.theme().muted_foreground)
                                .child(tf(
                                    "The first {documents}",
                                    &[("documents", &documents(shown))],
                                )),
                        )
                        .child(
                            Button::new("copy-export")
                                .ghost()
                                .small()
                                .icon(IconName::Copy)
                                .label(copy)
                                .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                        )
                    }),
            )
            .child(div().flex_1().min_h_0().child(preview))
            .child(
                v_flex()
                    .flex_none()
                    .p(px(16.))
                    .gap(px(5.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(t("Save as")),
                    )
                    .child(
                        h_flex()
                            .gap(px(8.))
                            .child(
                                div().flex_1().min_w_0().child(
                                    Input::new(&self.path)
                                        .id("export-path")
                                        .aria_label(t("Save as"))
                                        .font_family(cx.theme().mono_font_family.clone()),
                                ),
                            )
                            .child(
                                Button::new("export-browse")
                                    .outline()
                                    .label(t("Browse"))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.browse(window, cx)),
                                    ),
                            ),
                    ),
            )
    }

    /// Copies all documents that were read already, or else the preview.
    fn copy(&mut self, cx: &mut Context<Self>) {
        let export = self.export(cx);
        let text = match &export.source {
            Source::Documents(documents) => text_of(documents, export.format, &export.options),
            _ => Ok(self.preview.read(cx).value().to_string()),
        };
        match text {
            Ok(text) => cx.write_to_clipboard(ClipboardItem::new_string(text)),
            Err(error) => self.error = Some(error.into()),
        }
        cx.notify();
    }
}

/// A button that opens a menu of `names`.
pub fn pick<V: 'static>(
    id: &'static str,
    about: &'static str,
    names: &'static [&'static str],
    chosen: usize,
    cx: &Context<V>,
    choose: impl Fn(&mut V, usize, &mut Window, &mut Context<V>) + Clone + 'static,
) -> AnyElement {
    let view = cx.weak_entity();
    v_flex()
        .flex_1()
        .gap(px(5.))
        .child(div().text_color(cx.theme().muted_foreground).child(about))
        .child(
            Button::new(id)
                .outline()
                .w_full()
                .label(known(names[chosen]))
                .accessibility_label(format!("{about}, {}", known(names[chosen])))
                .dropdown_caret(true)
                .dropdown_menu(move |menu, _, _| {
                    names.iter().enumerate().fold(menu, |menu, (ix, name)| {
                        let (view, choose) = (view.clone(), choose.clone());
                        let item = PopupMenuItem::new(known(name)).checked(ix == chosen);
                        menu.item(item.on_click(move |_, window, cx| {
                            view.update(cx, |this, cx| choose(this, ix, window, cx))
                                .ok();
                        }))
                    })
                }),
        )
        .into_any_element()
}

impl Render for ExportView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let label = match self.total(cx) {
            Some(total) => tf("Export {documents}", &[("documents", &documents(total))]),
            None => t("Export").into(),
        };
        let nothing = !self.fields.is_empty() && self.ticked.is_empty();
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .child(
                        Button::new("close-export")
                            .ghost()
                            .small()
                            .icon(IconName::ArrowLeft)
                            .accessibility_label(t("Back"))
                            .tooltip(t("Back"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
                    )
                    .child(title(tf(
                        "Export {place}",
                        &[("place", &self.place.to_string())],
                    ))),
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
                        Button::new("start-export")
                            .primary()
                            .icon(IconName::Download)
                            .label(label)
                            .disabled(nothing)
                            .on_click(cx.listener(|this, _, window, cx| this.start(window, cx))),
                    ),
            )
    }
}
