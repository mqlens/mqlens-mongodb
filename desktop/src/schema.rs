//! What fields the documents of a collection have, and the rules they must keep.

use crate::document::{Place, unless_unsaved};
use crate::documents::Documents;
use crate::engine;
use crate::highlight;
use crate::language::{t, tf};
use crate::tasks::documents;
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, InputEvent},
    menu::{DropdownMenu as _, PopupMenuItem},
    table::{DataTable, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, Role, SharedString, Subscription,
    Task, Window, div, px, relative,
};
use mqlens_core::connect::Page;
use mqlens_core::query_text::to_text;
use mqlens_core::schema::{FieldStat, Rules, SchemaReport, rules_from};

/// How many documents the rules are made from.
const MOST: usize = 1000;

pub struct SchemaView {
    place: Place,
    /// Whether the rules are on show instead of the fields.
    on_rules: bool,
    size: usize,
    first: bool,
    fields: Option<Entity<TableState<Documents>>>,
    summary: SharedString,
    fields_error: Option<SharedString>,
    /// As the server has them, once read. Until then nothing can replace them.
    rules: Option<Rules>,
    text: Entity<EditorState>,
    level: String,
    action: String,
    rules_error: Option<SharedString>,
    /// What checking or applying the rules came to.
    done: Option<SharedString>,
    working: Option<Task<()>>,
    /// Whether that work is a write, which is seen through.
    writing: bool,
    _sampling: Task<()>,
    _reading: Task<()>,
    _typing: Subscription,
}

/// To go back to the documents.
pub struct Closed;

impl EventEmitter<Closed> for SchemaView {}

/// A type as the shell names it.
fn type_name(name: &str) -> &str {
    match name {
        "double" => "Double",
        "string" => "String",
        "object" => "Object",
        "array" => "Array",
        "bool" => "Boolean",
        "null" => "Null",
        "int" => "Int32",
        "long" => "Int64",
        "binary" => "Binary",
        "objectId" => "ObjectId",
        "date" => "Date",
        "decimal" => "Decimal128",
        "timestamp" => "Timestamp",
        "regex" => "Pattern",
        other => other,
    }
}

/// `part` of `all` in percent. Only all of them make 100%.
fn percent(part: usize, all: usize) -> String {
    match part * 100 / all.max(1) {
        0 => t("under 1%").into(),
        percent => tf("{percent}%", &[("percent", &percent.to_string())]),
    }
}

fn row(field: &FieldStat, sampled: usize) -> Vec<String> {
    let types = field.types.iter().map(|kind| {
        let name = type_name(&kind.type_name);
        match field.types.len() {
            1 => name.to_string(),
            _ => format!("{name} {}", percent(kind.count, field.presence)),
        }
    });
    vec![
        field.path.clone(),
        types.collect::<Vec<_>>().join(", "),
        percent(field.presence, sampled),
        field.enum_values.clone().unwrap_or_default().join(", "),
    ]
}

impl SchemaView {
    pub fn new(place: Place, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let text = cx.new(|cx| {
            let mut text = EditorState::new(window, cx).soft_wrap(false);
            text.set_highlighter_factory(highlight::factory(), cx);
            text
        });
        let typing = cx.subscribe(&text, |this, _, event, cx| {
            if matches!(event, InputEvent::Change) {
                this.done = None;
                cx.notify();
            }
        });
        let mut this = Self {
            place,
            on_rules: false,
            size: 1000,
            first: false,
            fields: None,
            summary: "".into(),
            fields_error: None,
            rules: None,
            text,
            level: String::new(),
            action: String::new(),
            rules_error: None,
            done: None,
            working: None,
            writing: false,
            _sampling: Task::ready(()),
            _reading: Task::ready(()),
            _typing: typing,
        };
        this.sample(window, cx);
        if !this.place.is_view {
            this.read_rules(window, cx);
        }
        this
    }

    /// The rules as they are on screen.
    fn typed(&self, cx: &App) -> Rules {
        Rules {
            text: self.text.read(cx).value().to_string(),
            level: self.level.clone(),
            action: self.action.clone(),
        }
    }

    pub fn is_changed(&self, cx: &App) -> bool {
        let rules = self.rules.as_ref();
        self.writing || rules.is_some_and(|rules| *rules != self.typed(cx))
    }

    fn sample(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (place, size, first) = (self.place.clone(), self.size, self.first);
        let read = engine::run(async move {
            let schema = place
                .connection
                .schema(&place.database, &place.collection, size, first);
            schema.await
        });
        self.fields_error = None;
        self.summary = t("Reading documents").into();
        self._sampling = cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                this.summary = "".into();
                match read {
                    Ok(report) => this.show_fields(&report, window, cx),
                    Err(error) => {
                        this.fields = None;
                        this.fields_error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn show_fields(&mut self, report: &SchemaReport, window: &mut Window, cx: &mut Context<Self>) {
        self.summary = match report.sampled {
            0 => t("There are no documents to read").into(),
            sampled => {
                let fields = match report.fields.len() {
                    1 => t("1 field").into(),
                    count => tf("{count} fields", &[("count", &count.to_string())]),
                };
                let documents = documents(sampled as u64);
                let values = [("documents", &*documents), ("fields", &fields)];
                tf("{documents} read, {fields}", &values).into()
            }
        };
        let rows = report.fields.iter().map(|field| row(field, report.sampled));
        let page = Page {
            columns: [t("Field"), t("Types"), t("Present"), t("Values")]
                .map(String::from)
                .into(),
            rows: rows.collect(),
            documents: Vec::new(),
            more: false,
        };
        let widths = [240., 240., 90., 400.];
        self.fields = Some(cx.new(|cx| {
            TableState::new(Documents::new(page).widths(&widths), window, cx).sortable(false)
        }));
    }

    fn read_rules(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let place = self.place.clone();
        let read = engine::run(async move {
            place
                .connection
                .rules(&place.database, &place.collection)
                .await
        });
        self._reading = cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                match read {
                    Ok(rules) => {
                        this.text.update(cx, |text, cx| {
                            text.set_value(rules.text.clone(), window, cx)
                        });
                        (this.level, this.action) = (rules.level.clone(), rules.action.clone());
                        this.rules = Some(rules);
                    }
                    Err(error) => this.rules_error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
    }

    /// Does `work`, and then `then` with what it gives.
    fn work<T: Send + 'static>(
        &mut self,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl FnOnce(&mut Self, T, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let work = engine::run(work);
        (self.rules_error, self.done) = (None, None);
        self.working = Some(cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                (this.working, this.writing) = (None, false);
                match done {
                    Ok(done) => then(this, done, window, cx),
                    Err(error) => this.rules_error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn check(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (place, rules) = (self.place.clone(), self.typed(cx));
        let text = rules.text.clone();
        let work = async move {
            let (database, collection) = (&place.database, &place.collection);
            let count = place.connection.count_breaking(database, collection, &text);
            count.await
        };
        self.work(work, window, cx, move |this, count, _, cx| {
            // It says nothing about what was typed meanwhile.
            if this.typed(cx).text == rules.text {
                this.done = Some(match count {
                    0 => t("Every stored document keeps these rules.").into(),
                    1 => t("1 stored document breaks these rules. It stays as it is.").into(),
                    _ => tf(
                        "{count} stored documents break these rules. They stay as they are.",
                        &[("count", &count.to_string())],
                    )
                    .into(),
                });
            }
        });
    }

    fn generate(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unsaved = self.is_changed(cx);
        unless_unsaved(self, unsaved, window, cx, |this, window, cx| {
            let (place, before) = (this.place.clone(), this.typed(cx).text);
            let work = async move {
                let (database, collection) = (&place.database, &place.collection);
                let schema = place.connection.schema(database, collection, MOST, false);
                schema.await.map(|report| to_text(&rules_from(&report)))
            };
            this.work(work, window, cx, move |this, made, window, cx| {
                if this.typed(cx).text == before {
                    this.text
                        .update(cx, |text, cx| text.set_value(made, window, cx));
                }
            });
        });
    }

    fn can_apply(&self, cx: &App) -> bool {
        self.working.is_none() && self.is_changed(cx)
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_apply(cx) {
            return;
        }
        let (place, rules) = (self.place.clone(), self.typed(cx));
        let applied = rules.clone();
        let work = async move {
            let (database, collection) = (&place.database, &place.collection);
            place
                .connection
                .set_rules(database, collection, &rules)
                .await
        };
        self.work(work, window, cx, move |this, (), _, _| {
            this.rules = Some(applied);
            this.done = Some(t("The rules were applied.").into());
        });
        self.writing = true;
    }

    fn render_fields(&self, cx: &Context<Self>) -> AnyElement {
        let view = cx.weak_entity();
        let sizes = [100, 250, 500, 1000].map(|size| (documents(size as u64), size));
        let ways = [(t("Random sample"), false), (t("First documents"), true)];
        let (size, first) = (self.size, self.first);
        let at_most = tf("Up to {count} documents", &[("count", &size.to_string())]);
        let summary = self.summary.clone();
        v_flex()
            .size_full()
            .child(
                h_flex()
                    .flex_none()
                    .px(px(16.))
                    .py(px(10.))
                    .gap(px(8.))
                    .child(
                        Button::new("sample-way")
                            .outline()
                            .small()
                            .label(if first { ways[1].0 } else { ways[0].0 })
                            .dropdown_caret(true)
                            .dropdown_menu({
                                let view = view.clone();
                                move |menu, _, _| {
                                    ways.into_iter().fold(menu, |menu, (name, way)| {
                                        let view = view.clone();
                                        let item = PopupMenuItem::new(name).checked(way == first);
                                        menu.item(item.on_click(move |_, window, cx| {
                                            view.update(cx, |this, cx| {
                                                this.first = way;
                                                this.sample(window, cx);
                                            })
                                            .ok();
                                        }))
                                    })
                                }
                            }),
                    )
                    .child(
                        Button::new("sample-size")
                            .outline()
                            .small()
                            .label(at_most)
                            .dropdown_caret(true)
                            .dropdown_menu(move |menu, _, _| {
                                sizes.iter().cloned().fold(menu, |menu, (name, choice)| {
                                    let view = view.clone();
                                    let item = PopupMenuItem::new(name).checked(choice == size);
                                    menu.item(item.on_click(move |_, window, cx| {
                                        view.update(cx, |this, cx| {
                                            this.size = choice;
                                            this.sample(window, cx);
                                        })
                                        .ok();
                                    }))
                                })
                            }),
                    ),
            )
            .children(self.fields_error.as_ref().map(|error| {
                div()
                    .px(px(16.))
                    .pb(px(10.))
                    .child(alert("schema-error", error))
            }))
            .child(
                div().flex_1().min_h_0().children(
                    self.fields
                        .as_ref()
                        .map(|fields| DataTable::new(fields).bordered(false)),
                ),
            )
            .child(
                h_flex()
                    .h(px(42.))
                    .flex_none()
                    .px(px(16.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .id("schema-summary")
                            .role(Role::Status)
                            .aria_label(summary.clone())
                            .test_support()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    ),
            )
            .into_any_element()
    }

    fn render_rules(&self, cx: &Context<Self>) -> AnyElement {
        let working = self.working.is_some();
        let can_change = self.place.may_shape() && self.rules.is_some();
        let choice = |id: &'static str, name: &'static str, chosen: bool| {
            let said = if chosen {
                tf("{name}, chosen", &[("name", name)])
            } else {
                name.into()
            };
            Button::new(id)
                .outline()
                .small()
                .label(name)
                .accessibility_label(said)
                .selected(chosen)
                .disabled(!can_change || self.writing)
        };
        let level = |id, name, level: &'static str| {
            choice(id, name, self.level == level).on_click(cx.listener(move |this, _, _, cx| {
                this.level = level.into();
                this.done = None;
                cx.notify();
            }))
        };
        let action = |id, name, action: &'static str| {
            choice(id, name, self.action == action).on_click(cx.listener(move |this, _, _, cx| {
                this.action = action.into();
                this.done = None;
                cx.notify();
            }))
        };
        let group = |name: &'static str| {
            h_flex()
                .gap(px(8.))
                .child(div().w(px(220.)).flex_none().child(name))
        };
        v_flex()
            .size_full()
            .child(
                div().id("rules").test_support().flex_1().min_h_0().child(
                    Editor::new(&self.text)
                        .readonly(!can_change || self.writing)
                        .bordered(false)
                        .aria_label(t("Rules"))
                        .font_family(cx.theme().mono_font_family.clone())
                        .h(relative(1.)),
                ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .p(px(16.))
                    .gap(px(12.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .when(self.rules.is_some(), |this| {
                        this.child(
                            group(t("Which writes are checked"))
                                .child(level("level-strict", t("Every write"), "strict"))
                                .child(level(
                                    "level-moderate",
                                    t("New and already valid documents"),
                                    "moderate",
                                ))
                                .child(level("level-off", t("None"), "off")),
                        )
                        .child(
                            group(t("When a write breaks a rule"))
                                .child(action("action-error", t("Reject it"), "error"))
                                .child(action(
                                    "action-warn",
                                    t("Allow it and log a warning"),
                                    "warn",
                                )),
                        )
                    })
                    .children(self.rules_error.as_ref().map(|e| alert("rules-error", e)))
                    .children(self.done.as_ref().map(|done| {
                        div()
                            .id("rules-done")
                            .role(Role::Status)
                            .aria_label(done.clone())
                            .test_support()
                            .child(done.clone())
                    })),
            )
            .when(self.rules.is_some(), |this| {
                this.child(
                    h_flex()
                        .h(px(52.))
                        .flex_none()
                        .px(px(16.))
                        .gap(px(8.))
                        .justify_end()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .when(can_change, |this| {
                            this.child(
                                Button::new("generate-rules")
                                    .outline()
                                    .label(t("Generate from schema"))
                                    .disabled(working)
                                    .on_click(
                                        cx.listener(|this, _, window, cx| {
                                            this.generate(window, cx)
                                        }),
                                    ),
                            )
                        })
                        .child(
                            Button::new("check-rules")
                                .outline()
                                .label(t("Check stored documents"))
                                .disabled(working)
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.check(window, cx)),
                                ),
                        )
                        .when(can_change, |this| {
                            this.child(
                                Button::new("apply-rules")
                                    .primary()
                                    .label(t("Apply rules"))
                                    .loading(self.writing)
                                    .disabled(!self.can_apply(cx))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.apply(window, cx)),
                                    ),
                            )
                        }),
                )
            })
            .into_any_element()
    }
}

impl Render for SchemaView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let tab = |id: &'static str, name: &'static str, on_rules: bool| {
            Button::new(id)
                .ghost()
                .small()
                .label(name)
                .selected(self.on_rules == on_rules)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.on_rules = on_rules;
                    cx.notify();
                }))
        };
        let tabs = h_flex()
            .gap(px(4.))
            .child(tab("show-fields", t("Fields"), false))
            .child(tab("show-rules", t("Validation rules"), true));
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(tf(
                        "Schema of {place}",
                        &[("place", &self.place.to_string())],
                    )))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(12.))
                            .when(!self.place.is_view, |this| this.child(tabs))
                            .child(
                                Button::new("show-documents")
                                    .ghost()
                                    .small()
                                    .icon(IconName::Table2)
                                    .label(t("Documents"))
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        let unsaved = this.is_changed(cx);
                                        unless_unsaved(this, unsaved, window, cx, |this, _, cx| {
                                            // A write that has begun is seen through.
                                            if !this.writing {
                                                cx.emit(Closed)
                                            }
                                        })
                                    })),
                            ),
                    ),
            )
            .child(div().flex_1().min_h_0().child(if self.on_rules {
                self.render_rules(cx)
            } else {
                self.render_fields(cx)
            }))
    }
}
