//! Making, renaming and dropping collections, views and databases.

use crate::engine;
use crate::highlight;
use crate::language::{known, t, tf};
use crate::workspace::alert;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogId,
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EventEmitter, IntoElement, Role, SharedString, Subscription, Task,
    Window, div, px, relative,
};
use mqlens_core::collections::Kind;
use mqlens_core::connect::Connection;
use std::sync::Arc;

#[derive(Clone)]
pub enum What {
    /// A collection, in a new database if none is named.
    Collection(Option<String>),
    View {
        database: String,
        source: String,
        pipeline: String,
    },
    Rename(Thing),
    Drop(Thing),
}

/// What there is to rename or drop, with its database.
#[derive(Clone)]
pub enum Thing {
    Database(String),
    Collection(String, String),
    View(String, String),
    Bucket(String, String),
}

impl Thing {
    fn name(&self) -> &str {
        match self {
            Thing::Database(name)
            | Thing::Collection(_, name)
            | Thing::View(_, name)
            | Thing::Bucket(_, name) => name,
        }
    }
}

/// It is done.
pub struct Changed {
    /// The database to look into now, unless it is gone.
    pub database: Option<String>,
    /// What is new in it, as the tree has it.
    pub made: Option<String>,
}

pub struct ChangeView {
    connection: Arc<Connection>,
    what: What,
    name: Entity<InputState>,
    database: Entity<InputState>,
    kind: usize,
    time: Entity<InputState>,
    sensor: Entity<InputState>,
    unit: usize,
    size: Entity<InputState>,
    most: Entity<InputState>,
    order: Entity<InputState>,
    source: Entity<InputState>,
    pipeline: Entity<EditorState>,
    confirm: Entity<InputState>,
    /// Whether something is lost that was typed but not saved.
    unsaved: bool,
    held: Option<SharedString>,
    error: Option<SharedString>,
    working: bool,
    dialog: Option<DialogId>,
    _measuring: Task<()>,
    _typing: Vec<Subscription>,
}

impl EventEmitter<Changed> for ChangeView {}

const UNITS: [(&str, &str); 3] = [
    ("Seconds", "seconds"),
    ("Minutes", "minutes"),
    ("Hours", "hours"),
];

impl ChangeView {
    /// Asks for what is needed in a dialog.
    pub fn open(
        connection: Arc<Connection>,
        what: What,
        unsaved: bool,
        window: &mut Window,
        cx: &mut App,
    ) -> Entity<Self> {
        let title: SharedString = match &what {
            What::Collection(None) => t("New database").into(),
            What::Collection(Some(database)) => {
                tf("New collection in {database}", &[("database", database)]).into()
            }
            What::View { database, .. } => {
                tf("New view in {database}", &[("database", database)]).into()
            }
            What::Rename(thing) => tf("Rename {name}", &[("name", thing.name())]).into(),
            What::Drop(thing) => tf("Drop {name}?", &[("name", thing.name())]).into(),
        };
        let view = cx.new(|cx| Self::new(connection, what, unsaved, window, cx));
        let shown = view.clone();
        let dialog = window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(520.))
                .overlay_closable(false)
                // Enter would close it with nothing done.
                .on_ok(|_, _, _| false)
                .child(shown.clone())
        });
        view.update(cx, |this, cx| {
            this.dialog = Some(dialog);
            let first = match &this.what {
                What::Collection(None) => &this.database,
                What::Drop(_) => &this.confirm,
                _ => &this.name,
            };
            first.update(cx, |input, cx| input.focus(window, cx));
        });
        view
    }

    fn new(
        connection: Arc<Connection>,
        what: What,
        unsaved: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut typing = Vec::new();
        let mut input = |text: &str, placeholder: &'static str| {
            let text = text.to_string();
            let input = cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(placeholder)
                    .default_value(text)
            });
            typing.push(cx.subscribe_in(
                &input,
                window,
                |this: &mut Self, _, event, window, cx| {
                    if matches!(event, InputEvent::PressEnter { .. }) {
                        this.apply(window, cx);
                    }
                    // The button waits for the right name.
                    cx.notify();
                },
            ));
            input
        };
        let (name, source, pipeline) = match &what {
            What::Rename(thing) => (thing.name(), "", ""),
            What::View {
                source, pipeline, ..
            } => ("", source.as_str(), pipeline.as_str()),
            _ => ("", "", ""),
        };
        let pipeline = pipeline.to_string();
        let mut this = Self {
            name: input(name, ""),
            database: input("", ""),
            kind: 0,
            time: input("", "at"),
            sensor: input("", t("No field")),
            unit: 0,
            size: input("", "100"),
            most: input("", t("Any number")),
            order: input("", "{ locale: \"en\", strength: 2 }"),
            source: input(source, ""),
            confirm: input("", ""),
            pipeline: cx.new(|cx| {
                let mut editor = EditorState::new(window, cx)
                    .soft_wrap(false)
                    .default_value(pipeline);
                editor.set_highlighter_factory(highlight::factory(), cx);
                editor
            }),
            connection,
            what,
            unsaved,
            held: None,
            error: None,
            working: false,
            dialog: None,
            _measuring: Task::ready(()),
            _typing: typing,
        };
        this.measure(cx);
        this
    }

    /// Finds out what goes with a drop.
    fn measure(&mut self, cx: &mut Context<Self>) {
        let (database, collection) = match &self.what {
            What::Drop(Thing::Database(database)) => (database.clone(), None),
            What::Drop(Thing::Collection(database, name)) => (database.clone(), Some(name.clone())),
            _ => return,
        };
        let connection = self.connection.clone();
        let held =
            engine::run(async move { connection.held(&database, collection.as_deref()).await });
        self._measuring = cx.spawn(async move |this, cx| {
            // Not every server tells, and it can be dropped all the same.
            let Ok(held) = held.await else { return };
            this.update(cx, |this, cx| {
                this.held = Some(tf("It holds {held}.", &[("held", &known(&held))]).into());
                cx.notify();
            })
            .ok();
        });
    }

    /// The name to type first, where the connection asks for it.
    fn asked(&self) -> Option<&str> {
        match &self.what {
            What::Rename(thing) | What::Drop(thing) if self.connection.asks_for_name() => {
                Some(thing.name())
            }
            _ => None,
        }
    }

    fn can_apply(&self, cx: &App) -> bool {
        let typed = self.confirm.read(cx).value();
        !self.working && self.asked().is_none_or(|name| typed == name)
    }

    fn kind(&self, cx: &App) -> Result<Kind, String> {
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        Ok(match self.kind {
            0 => Kind::Standard,
            1 => {
                let time = text(&self.time);
                if time.is_empty() {
                    return Err(t("Type the field that holds the time.").into());
                }
                Kind::TimeSeries {
                    time,
                    source: text(&self.sensor),
                    unit: UNITS[self.unit].1,
                }
            }
            _ => {
                let size = text(&self.size).parse::<u32>().ok();
                let size = size
                    .filter(|size| *size > 0)
                    .ok_or(t("Type a size in MB."))?;
                let documents = match text(&self.most) {
                    most if most.is_empty() => None,
                    most => Some(most.parse().map_err(|_| t("Type a number of documents."))?),
                };
                Kind::Capped {
                    bytes: u64::from(size) * 1024 * 1024,
                    documents,
                }
            }
        })
    }

    fn apply(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_apply(cx) {
            return;
        }
        let kind = match self.kind(cx) {
            Ok(kind) => kind,
            Err(error) => {
                self.error = Some(error.into());
                return cx.notify();
            }
        };
        let text = |input: &Entity<InputState>| input.read(cx).value().trim().to_string();
        let (name, order, source) = (text(&self.name), text(&self.order), text(&self.source));
        let new_database = text(&self.database);
        if matches!(self.what, What::Collection(None)) && new_database.is_empty() {
            self.error = Some(t("Type a name for the database.").into());
            return cx.notify();
        }
        let pipeline = self.pipeline.read(cx).value().to_string();
        let (connection, what) = (self.connection.clone(), self.what.clone());
        let work = engine::run(async move {
            // It was typed, or need not be.
            let sure = true;
            let (database, made) = match what {
                What::Collection(database) => {
                    let database = database.unwrap_or(new_database);
                    connection
                        .create_collection(&database, &name, &kind, &order)
                        .await?;
                    (Some(database), Some(format!("Collections/{name}")))
                }
                What::View { database, .. } => {
                    connection
                        .create_view(&database, &name, &source, &pipeline)
                        .await?;
                    (Some(database), Some(format!("Views/{name}")))
                }
                What::Rename(Thing::Database(from)) => {
                    connection.rename_database(&from, &name, sure).await?;
                    (Some(name), None)
                }
                What::Rename(
                    Thing::Collection(database, from)
                    | Thing::View(database, from)
                    | Thing::Bucket(database, from),
                ) => {
                    connection
                        .rename_collection(&database, &from, &name, sure)
                        .await?;
                    (Some(database), Some(format!("Collections/{name}")))
                }
                What::Drop(Thing::Database(database)) => {
                    connection.drop_database(&database, sure).await?;
                    (None, None)
                }
                What::Drop(Thing::Bucket(database, name)) => {
                    connection.drop_bucket(&database, &name, sure).await?;
                    (Some(database), None)
                }
                What::Drop(Thing::Collection(database, name) | Thing::View(database, name)) => {
                    connection.drop_collection(&database, &name, sure).await?;
                    (Some(database), None)
                }
            };
            Ok(Changed { database, made })
        });
        self.error = None;
        self.working = true;
        // Seen through, also when the dialog is closed.
        let this = cx.entity();
        cx.spawn_in(window, async move |_, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                this.working = false;
                match done {
                    Ok(changed) => {
                        if let Some(dialog) = this.dialog {
                            window.close_dialog_by_id(dialog, cx);
                        }
                        cx.emit(changed);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
        cx.notify();
    }

    fn note(&self) -> Option<&'static str> {
        Some(match &self.what {
            What::Collection(None) => {
                t("MongoDB makes a database along with its first collection.")
            }
            What::Rename(Thing::Database(_)) => t(
                "The server moves every collection to the new name, which can take a while. Programs and roles that use the old name do not follow.",
            ),
            What::Rename(_) => t("Programs that use the old name do not follow."),
            What::Drop(Thing::Database(_)) => t(
                "This deletes the database and everything in it for everyone. MQLens cannot undo it.",
            ),
            What::Drop(Thing::Collection(..)) => t(
                "This deletes the collection and its indexes for everyone. MQLens cannot undo it.",
            ),
            What::Drop(Thing::View(..)) => {
                t("This deletes the view for everyone. The documents it shows stay where they are.")
            }
            What::Drop(Thing::Bucket(..)) => t(
                "This deletes the bucket and every file in it for everyone. MQLens cannot undo it.",
            ),
            _ => return None,
        })
    }

    fn render_kind(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let kinds = [
            (t("Standard"), t("Any documents.")),
            (
                t("Time series"),
                t("Measurements over time, stored in compact buckets."),
            ),
            (
                t("Capped"),
                t("A fixed size that drops the oldest documents."),
            ),
        ];
        let about = kinds[self.kind].1;
        // A server makes only the first.
        let any = !self.connection.is_shared();
        let kinds = kinds.into_iter().enumerate().map(|(ix, (name, _))| {
            Button::new(("kind", ix))
                .outline()
                .small()
                .label(name)
                .selected(self.kind == ix)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.kind = ix;
                    cx.notify();
                }))
        });
        let units = UNITS.into_iter().enumerate().map(|(ix, (name, _))| {
            Button::new(("unit", ix))
                .outline()
                .small()
                .label(known(name))
                .selected(self.unit == ix)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.unit = ix;
                    cx.notify();
                }))
        });
        v_flex()
            .gap(px(12.))
            .when(any, |this| {
                this.child(h_flex().gap(px(8.)).children(kinds))
                    .child(div().text_color(muted).child(about))
            })
            .when(self.kind == 1, |this| {
                this.child(field("change-time", t("Field with the time"), &self.time))
                    .child(field(
                        "change-sensor",
                        t("Field that tells the sources apart"),
                        &self.sensor,
                    ))
                    .child(
                        v_flex()
                            .gap(px(6.))
                            .child(t("Measurements are apart by"))
                            .child(h_flex().gap(px(8.)).children(units)),
                    )
            })
            .when(self.kind == 2, |this| {
                this.child(field("change-size", t("Size in MB"), &self.size))
                    .child(field("change-most", t("Most documents"), &self.most))
            })
            .when(any, |this| {
                this.child(field(
                    "change-order",
                    t("Text order (collation), or empty to compare by byte. It cannot change later."),
                    &self.order,
                ))
            })
    }
}

fn field(
    id: &'static str,
    name: impl Into<SharedString>,
    input: &Entity<InputState>,
) -> impl IntoElement {
    let name = name.into();
    v_flex()
        .gap(px(6.))
        .child(name.clone())
        .child(Input::new(input).id(id).aria_label(name))
}

impl Render for ChangeView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (verb, danger) = match &self.what {
            What::Collection(None) => (t("Create database"), false),
            What::Collection(_) => (t("Create collection"), false),
            What::View { .. } => (t("Create view"), false),
            What::Rename(_) => (t("Rename"), false),
            What::Drop(Thing::Database(_)) => (t("Drop database"), true),
            What::Drop(Thing::Collection(..)) => (t("Drop collection"), true),
            What::Drop(Thing::View(..)) => (t("Drop view"), true),
            What::Drop(Thing::Bucket(..)) => (t("Drop bucket"), true),
        };
        let name = match &self.what {
            What::Drop(_) => None,
            What::Rename(_) => Some(t("New name")),
            What::Collection(None) => Some(t("First collection")),
            _ => Some(t("Name")),
        };
        let apply = Button::new("apply-change")
            .label(verb)
            .loading(self.working)
            .disabled(!self.can_apply(cx))
            .on_click(cx.listener(|this, _, window, cx| this.apply(window, cx)));
        let mono = cx.theme().mono_font_family.clone();
        v_flex()
            .gap(px(14.))
            .children(self.note())
            .children(self.held.clone().map(|held| {
                div()
                    .id("change-held")
                    .role(Role::Status)
                    .aria_label(held.clone())
                    .test_support()
                    .child(held)
            }))
            .when(self.unsaved, |this| {
                let lost = t("What you have not saved there is lost too.");
                this.child(
                    div()
                        .id("change-unsaved")
                        .role(Role::Status)
                        .aria_label(lost)
                        .test_support()
                        .child(lost),
                )
            })
            .when(matches!(self.what, What::Collection(None)), |this| {
                this.child(field("change-database", t("Database"), &self.database))
            })
            .children(name.map(|name| field("change-name", name, &self.name)))
            .when(matches!(self.what, What::Collection(_)), |this| {
                this.child(self.render_kind(cx))
            })
            .when(matches!(self.what, What::View { .. }), |this| {
                this.child(field("change-source", t("Reads from"), &self.source))
                    .child(
                        v_flex().gap(px(6.)).child(t("Pipeline")).child(
                            div()
                                .id("change-pipeline")
                                .test_support()
                                .h(px(180.))
                                .child(
                                    Editor::new(&self.pipeline)
                                        .aria_label(t("Pipeline"))
                                        .font_family(mono)
                                        .h(relative(1.)),
                                ),
                        ),
                    )
            })
            .children(self.asked().map(|name| {
                field(
                    "confirm-change",
                    tf("Type {name} to confirm.", &[("name", name)]),
                    &self.confirm,
                )
            }))
            .children(self.error.as_ref().map(|e| alert("change-error", e)))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(
                        Button::new("cancel-change")
                            .ghost()
                            .label(t("Cancel"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                if let Some(dialog) = this.dialog {
                                    window.close_dialog_by_id(dialog, cx);
                                }
                            })),
                    )
                    .child(if danger {
                        apply.danger()
                    } else {
                        apply.primary()
                    }),
            )
    }
}
