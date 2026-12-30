//! Changing or deleting every document a query finds, beside the results.

use crate::completion::{Completion, Known};
use crate::document::{Place, unless_unsaved};
use crate::engine;
use crate::highlight;
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EventEmitter, IntoElement, Role, SharedString, Subscription, Task,
    Window, div, px, relative,
};
use mqlens_core::complete;
use mqlens_core::connect::Find;
use std::rc::Rc;

const NEW_UPDATE: &str = "{\n  $set: {  }\n}";

pub struct ManyView {
    place: Place,
    query: Find,
    /// The update being written, or nothing to delete.
    update: Option<Entity<EditorState>>,
    /// How many documents it is about, once counted.
    count: Option<u64>,
    /// The name typed to confirm.
    name: Entity<InputState>,
    error: Option<SharedString>,
    writing: Option<Task<()>>,
    _counting: Task<()>,
    _typed: Vec<Subscription>,
}

pub enum ManyEvent {
    /// What was done.
    Done(SharedString),
    Closed,
}

impl EventEmitter<ManyEvent> for ManyView {}

fn documents(count: u64) -> String {
    match count {
        1 => "1 document".into(),
        _ => format!("{count} documents"),
    }
}

impl ManyView {
    pub fn new(
        place: Place,
        query: Find,
        deletes: bool,
        known: Known,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut typed = Vec::new();
        let update = (!deletes).then(|| {
            let editor = cx.new(|cx| {
                let mut editor = EditorState::new(window, cx)
                    .soft_wrap(false)
                    .default_value(NEW_UPDATE);
                editor.set_highlighter_factory(highlight::factory(), cx);
                editor.lsp_mut().completion_provider = Some(Rc::new(Completion {
                    place: complete::Place::Update,
                    known,
                }));
                editor
            });
            typed.push(cx.subscribe_in(&editor, window, Self::on_input));
            editor
        });
        let name = cx.new(|cx| InputState::new(window, cx).placeholder(place.collection.clone()));
        typed.push(cx.subscribe_in(&name, window, Self::on_input));
        let mut this = Self {
            place,
            query,
            update,
            count: None,
            name,
            error: None,
            writing: None,
            _counting: Task::ready(()),
            _typed: typed,
        };
        this.count(cx);
        this
    }

    fn on_input<T>(
        &mut self,
        _: &Entity<T>,
        event: &InputEvent,
        _: &mut Window,
        cx: &mut Context<Self>,
    ) {
        if matches!(
            event,
            InputEvent::PressEnter {
                secondary: true,
                ..
            }
        ) {
            self.apply(cx);
        }
        // The button waits for the right name.
        cx.notify();
    }

    fn count(&mut self, cx: &mut Context<Self>) {
        let (place, query) = (self.place.clone(), self.query.clone());
        let count = engine::run(async move {
            let (database, collection) = (&place.database, &place.collection);
            place
                .connection
                .count_exactly(database, collection, &query)
                .await
        });
        self._counting = cx.spawn(async move |this, cx| {
            let count = count.await;
            this.update(cx, |this, cx| {
                match count {
                    Ok(count) => this.count = Some(count),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
    }

    pub fn is_changed(&self, cx: &App) -> bool {
        let update = self.update.as_ref();
        self.writing.is_some() || update.is_some_and(|update| update.read(cx).value() != NEW_UPDATE)
    }

    /// Whether the name was typed, where the connection asks for it.
    fn is_confirmed(&self, cx: &App) -> bool {
        self.name.read(cx).value() == self.place.collection.as_str()
    }

    fn can_apply(&self, cx: &App) -> bool {
        self.writing.is_none()
            && self.count.is_some_and(|count| count > 0)
            && (!self.place.connection.asks_for_name() || self.is_confirmed(cx))
    }

    fn apply(&mut self, cx: &mut Context<Self>) {
        if !self.can_apply(cx) {
            return;
        }
        let update = self.update.as_ref();
        let update = update.map(|update| update.read(cx).value().to_string());
        let deletes = update.is_none();
        let (place, query, confirmed) = (
            self.place.clone(),
            self.query.clone(),
            self.is_confirmed(cx),
        );
        let work = engine::run(async move {
            let (connection, database, collection) =
                (&place.connection, &place.database, &place.collection);
            match update {
                Some(update) => {
                    connection
                        .update_many(database, collection, &query, &update, confirmed)
                        .await
                }
                None => {
                    connection
                        .delete_many(database, collection, &query, confirmed)
                        .await
                }
            }
        });
        self.error = None;
        self.writing = Some(cx.spawn(async move |this, cx| {
            let done = work.await;
            this.update(cx, |this, cx| {
                this.writing = None;
                match done {
                    Ok(count) => {
                        let what = if deletes { "deleted" } else { "changed" };
                        let done = format!("{} {what}.", documents(count));
                        cx.emit(ManyEvent::Done(done.into()));
                    }
                    Err(error) => {
                        this.error = Some(error.into());
                        // It may have stopped half way.
                        this.count(cx);
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Which documents this is about.
    fn target(&self) -> SharedString {
        let what = if self.update.is_some() {
            "changes"
        } else {
            "deletes"
        };
        let Some(count) = self.count else {
            return if self.error.is_some() {
                "The documents could not be counted."
            } else {
                "Counting documents"
            }
            .into();
        };
        match (self.query.filter_text(), count) {
            (_, 0) => "No documents match.".into(),
            (None, 1) => format!("This {what} the only document in the collection.").into(),
            (None, _) => {
                format!("This {what} every document in the collection, all {count} of them.").into()
            }
            (Some(filter), 1) => {
                format!("This {what} the only document that matches {filter}.").into()
            }
            (Some(filter), _) => {
                format!("This {what} all {count} documents that match {filter}, on every page.")
                    .into()
            }
        }
    }
}

impl Render for ManyView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let writing = self.writing.is_some();
        let deletes = self.update.is_none();
        let target = self.target();
        let asks = self.place.connection.asks_for_name();
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let verb = if deletes { "Delete" } else { "Update" };
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(format!("{verb} many")))
                    .child(
                        Button::new("close-many")
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .accessibility_label("Close")
                            .tooltip("Close")
                            .on_click(cx.listener(|this, _, window, cx| {
                                let unsaved = this.is_changed(cx);
                                unless_unsaved(this, unsaved, window, cx, |_, _, cx| {
                                    cx.emit(ManyEvent::Closed)
                                });
                            })),
                    ),
            )
            .child(
                div()
                    .id("many-target")
                    .role(Role::Status)
                    .aria_label(target.clone())
                    .test_support()
                    .flex_none()
                    .max_h(px(140.))
                    .overflow_y_scroll()
                    .p(px(16.))
                    .child(target),
            )
            .child(
                div()
                    .id("many-update")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .children(self.update.as_ref().map(|update| {
                        Editor::new(update)
                            .readonly(writing)
                            .bordered(false)
                            .aria_label("Update")
                            .font_family(mono.clone())
                            .h(relative(1.))
                    })),
            )
            .child(
                v_flex()
                    .flex_none()
                    .p(px(16.))
                    .gap(px(12.))
                    .children(self.error.as_ref().map(|e| alert("many-error", e)))
                    .when(asks, |this| {
                        this.child(
                            v_flex()
                                .gap(px(6.))
                                .child(format!("Type {} to confirm.", self.place.collection))
                                .child(
                                    Input::new(&self.name)
                                        .id("confirm-name")
                                        .aria_label("Collection name")
                                        .font_family(mono),
                                ),
                        )
                    })
                    .when(deletes, |this| {
                        this.child(div().text_color(muted).child("This cannot be undone."))
                    }),
            )
            .child(
                h_flex()
                    .h(px(52.))
                    .flex_none()
                    .px(px(16.))
                    .justify_end()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        Button::new("apply-many")
                            .danger()
                            .label(match self.count {
                                Some(count) => format!("{verb} {}", documents(count)),
                                None => verb.into(),
                            })
                            .loading(writing)
                            .disabled(!self.can_apply(cx))
                            .on_click(cx.listener(|this, _, _, cx| this.apply(cx))),
                    ),
            )
    }
}
