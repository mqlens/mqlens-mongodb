//! One document beside the results, to read, change, add or delete.

use crate::completion::{Completion, Known};
use crate::engine;
use crate::highlight;
use crate::language::{t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, InputEvent},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, EventEmitter, IntoElement, Role, SharedString, Subscription, Task, Window, div,
    px,
};
use gpui_kit::{Entity, relative};
use mqlens_core::complete;
use mqlens_core::connect::Connection;
use mqlens_core::edit::Opened;
use std::fmt;
use std::rc::Rc;
use std::sync::Arc;

/// Where a document is, or will be.
#[derive(Clone)]
pub struct Place {
    pub connection: Arc<Connection>,
    pub database: String,
    pub collection: String,
    /// Not so for a view, or a read-only connection.
    pub writable: bool,
    pub is_view: bool,
}

impl Place {
    /// Whether its indexes and rules can be changed.
    pub fn may_shape(&self) -> bool {
        self.writable && self.connection.may_shape()
    }
}

impl fmt::Display for Place {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}", self.database, self.collection)
    }
}

pub struct DocumentView {
    place: Place,
    /// Nothing for a new document.
    opened: Option<Arc<Opened>>,
    editor: Entity<EditorState>,
    before: SharedString,
    error: Option<SharedString>,
    writing: Option<Task<()>>,
    /// Whether the next one opened is to be compared with this one.
    comparing: bool,
    _enter: Subscription,
}

pub enum DocumentEvent {
    /// The collection is not what it was, and the document is done with.
    Written,
    Closed,
}

impl EventEmitter<DocumentEvent> for DocumentView {}

impl DocumentView {
    pub fn new(
        place: Place,
        opened: Option<Opened>,
        known: Known,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let before: SharedString = match &opened {
            Some(opened) => opened.text.clone().into(),
            None => "{\n  \n}".into(),
        };
        let editor = cx.new(|cx| {
            EditorState::new(window, cx)
                .soft_wrap(false)
                .default_value(before.clone())
        });
        editor.update(cx, |editor, cx| {
            editor.set_highlighter_factory(highlight::factory(), cx);
            editor.lsp_mut().completion_provider = Some(Rc::new(Completion {
                place: complete::Place::Document,
                known,
            }));
        });
        let enter = cx.subscribe_in(&editor, window, |this, _, event, _, cx| {
            if matches!(
                event,
                InputEvent::PressEnter {
                    secondary: true,
                    ..
                }
            ) {
                this.save(cx);
            }
        });
        Self {
            place,
            opened: opened.map(Arc::new),
            editor,
            before,
            error: None,
            writing: None,
            comparing: false,
            _enter: enter,
        }
    }

    pub fn is_changed(&self, cx: &App) -> bool {
        self.writing.is_some() || self.editor.read(cx).value() != self.before
    }

    /// The stored document and its name, if the next one opened is to be
    /// compared with it.
    pub fn compared(&self, cx: &App) -> Option<(SharedString, Arc<Opened>)> {
        let opened = self.opened.clone().filter(|_| self.comparing)?;
        let name = match self.is_changed(cx) {
            true => tf("{name} as stored", &[("name", &opened.id_text())]),
            false => opened.id_text().to_string(),
        };
        Some((name.into(), opened))
    }

    pub fn end_compare(&mut self, cx: &mut Context<Self>) {
        self.comparing = false;
        cx.notify();
    }

    fn can_edit(&self) -> bool {
        let kept = self
            .opened
            .as_ref()
            .is_some_and(|o| o.cannot_edit.is_some());
        self.place.writable && !kept
    }

    fn save(&mut self, cx: &mut Context<Self>) {
        if !self.can_edit() || self.writing.is_some() {
            return;
        }
        let text = self.editor.read(cx).value().to_string();
        let (place, opened) = (self.place.clone(), self.opened.clone());
        self.write(cx, async move {
            let (connection, database, collection) =
                (&place.connection, &place.database, &place.collection);
            match opened {
                Some(opened) => {
                    connection
                        .save_document(database, collection, &opened, &text)
                        .await
                }
                None => {
                    connection
                        .insert_document(database, collection, &text)
                        .await
                }
            }
        });
    }

    fn delete(&mut self, cx: &mut Context<Self>) {
        let Some(opened) = self.opened.clone().filter(|_| self.writing.is_none()) else {
            return;
        };
        let place = self.place.clone();
        self.write(cx, async move {
            place
                .connection
                .delete_document(&place.database, &place.collection, &opened)
                .await
        });
    }

    fn write(
        &mut self,
        cx: &mut Context<Self>,
        work: impl Future<Output = Result<(), String>> + Send + 'static,
    ) {
        let work = engine::run(work);
        self.error = None;
        self.writing = Some(cx.spawn(async move |this, cx| {
            let written = work.await;
            this.update(cx, |this, cx| {
                this.writing = None;
                match written {
                    Ok(()) => cx.emit(DocumentEvent::Written),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn ask_to_delete(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let Some(opened) = &self.opened else {
            return;
        };
        // The row picked in the table may be another one by now.
        let place = self.place.to_string();
        let what = tf(
            "{name} in {place}. This cannot be undone.",
            &[("name", &opened.id_text()), ("place", &place)],
        );
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let this = this.clone();
            dialog
                .confirm()
                .title(t("Delete this document?"))
                .description(what.clone())
                .ok_text(t("Delete document"))
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| this.delete(cx));
                    true
                })
        });
    }
}

/// Goes on with `then`, after asking first if that loses `unsaved` typing.
pub fn unless_unsaved<T: 'static>(
    this: &mut T,
    unsaved: bool,
    window: &mut Window,
    cx: &mut Context<T>,
    then: impl Fn(&mut T, &mut Window, &mut Context<T>) + 'static,
) {
    if !unsaved {
        return then(this, window, cx);
    }
    let (this, then) = (cx.entity(), Rc::new(then));
    window.open_alert_dialog(cx, move |dialog, _, _| {
        let (this, then) = (this.clone(), then.clone());
        dialog
            .confirm()
            .title(t("Discard your changes?"))
            .description(t("What is not saved or finished yet will be lost."))
            .ok_text(t("Discard changes"))
            .ok_variant(ButtonVariant::Danger)
            .cancel_text(t("Keep editing"))
            .on_ok(move |_, window, cx| {
                this.update(cx, |this, cx| then(this, window, cx));
                true
            })
    });
}

impl Render for DocumentView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let writing = self.writing.is_some();
        let can_edit = self.can_edit();
        let muted = cx.theme().muted_foreground;
        let note = self.opened.as_ref().and_then(|o| o.cannot_edit.clone());
        let note = note.filter(|_| self.place.writable);
        let heading = if self.opened.is_none() {
            t("New document")
        } else {
            t("Document")
        };
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .gap(px(4.))
                    .child(title(heading))
                    .child(div().flex_1())
                    .when(self.opened.is_some(), |this| {
                        this.child(
                            Button::new("compare-document")
                                .ghost()
                                .small()
                                .icon(IconName::GitCompareArrows)
                                .accessibility_label(t("Compare with another document"))
                                .tooltip(t("Compare with another document"))
                                .selected(self.comparing)
                                .on_click(cx.listener(|this, _, _, cx| {
                                    this.comparing = !this.comparing;
                                    cx.notify();
                                })),
                        )
                    })
                    .child(
                        Button::new("close-document")
                            .ghost()
                            .small()
                            .icon(IconName::X)
                            .accessibility_label(t("Close document"))
                            .tooltip(t("Close document"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                let unsaved = this.is_changed(cx);
                                unless_unsaved(this, unsaved, window, cx, |_, _, cx| {
                                    cx.emit(DocumentEvent::Closed)
                                });
                            })),
                    ),
            )
            .when(self.comparing, |this| {
                let hint = t("Open the document to compare this one with.");
                this.child(
                    div()
                        .id("compare-hint")
                        .role(Role::Status)
                        .aria_label(hint)
                        .test_support()
                        .flex_none()
                        .px(px(16.))
                        .py(px(8.))
                        .border_b_1()
                        .border_color(cx.theme().border)
                        .text_color(cx.theme().primary)
                        .child(hint),
                )
            })
            .child(
                div()
                    .id("document")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(&self.editor)
                            .readonly(!can_edit || writing)
                            .bordered(false)
                            .aria_label(t("Document"))
                            .font_family(cx.theme().mono_font_family.clone())
                            .h(relative(1.)),
                    ),
            )
            .when(self.error.is_some() || note.is_some(), |this| {
                this.child(
                    v_flex()
                        .flex_none()
                        .p(px(16.))
                        .gap(px(8.))
                        .children(self.error.as_ref().map(|e| alert("document-error", e)))
                        .children(note.map(|note| div().text_color(muted).child(note))),
                )
            })
            .when(self.place.writable, |this| {
                this.child(
                    h_flex()
                        .h(px(52.))
                        .flex_none()
                        .px(px(16.))
                        .gap(px(8.))
                        .justify_between()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(div().when(self.opened.is_some(), |this| {
                            this.child(
                                Button::new("delete")
                                    .ghost()
                                    .icon(IconName::Trash)
                                    .label(t("Delete"))
                                    .disabled(writing)
                                    .on_click(cx.listener(|this, _, window, cx| {
                                        this.ask_to_delete(window, cx)
                                    })),
                            )
                        }))
                        .when(can_edit, |this| {
                            this.child(
                                Button::new("save")
                                    .primary()
                                    .label(if self.opened.is_some() {
                                        t("Save changes")
                                    } else {
                                        t("Insert document")
                                    })
                                    .loading(writing)
                                    .on_click(cx.listener(|this, _, _, cx| this.save(cx))),
                            )
                        }),
                )
            })
    }
}
