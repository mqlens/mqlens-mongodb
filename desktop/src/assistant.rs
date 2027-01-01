//! Asks an AI provider for a query on one collection, beside its documents.

use crate::completion::Known;
use crate::document::Place;
use crate::engine;
use crate::highlight;
use crate::language::{t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, InputEvent},
    menu::{DropdownMenu as _, PopupMenuItem},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, ClipboardItem, Context, Entity, EventEmitter, Focusable as _, Global, IntoElement, Role,
    ScrollHandle, SharedString, Subscription, Task, Window, div, px,
};
use mqlens_core::ai::ChatTurn;
use mqlens_core::assistant::{Answer, Query, Question, ask, providers};
use mqlens_core::settings::AppSettings;
use std::sync::Arc;

/// What today's app saved, or why it could not be read.
struct Saved(Result<Arc<AppSettings>, SharedString>);

impl Global for Saved {}

pub fn init(settings: Result<AppSettings, String>, cx: &mut App) {
    cx.set_global(Saved(settings.map(Arc::new).map_err(Into::into)));
}

pub fn saved(cx: &App) -> Result<Arc<AppSettings>, SharedString> {
    match cx.try_global::<Saved>() {
        Some(Saved(saved)) => saved.clone(),
        None => Ok(Arc::default()),
    }
}

pub enum AssistantEvent {
    Closed,
    Use { query: Query, run: bool },
}

impl EventEmitter<AssistantEvent> for AssistantView {}

pub struct AssistantView {
    place: Place,
    known: Known,
    /// The id and name of who answers.
    provider: Option<(String, SharedString)>,
    turns: Vec<Turn>,
    question: Entity<EditorState>,
    asking: Option<Task<()>>,
    error: Option<SharedString>,
    scroll: ScrollHandle,
    _typing: Subscription,
}

struct Turn {
    asked: SharedString,
    answer: Answer,
    query: Entity<EditorState>,
    lines: usize,
    /// Whether what it thought is on show.
    open: bool,
}

/// As it is shown, and copied.
fn text_of(query: &Query) -> String {
    match query {
        Query::Find { filter, sort } => {
            let filter = if filter.is_empty() { "{}" } else { filter };
            let sort = (!sort.is_empty()).then(|| format!("\n// Sort\n{sort}"));
            format!("{filter}{}", sort.unwrap_or_default())
        }
        Query::Pipeline(text) | Query::Script(text) => text.clone(),
    }
}

impl AssistantView {
    pub fn new(place: Place, known: Known, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let question = cx.new(|cx| {
            EditorState::new(window, cx)
                .line_number(false)
                .folding(false)
                .indent_guides(false)
                .soft_wrap(true)
                .submit_on_enter(true)
                .placeholder(t("Describe the query you need"))
        });
        let typing = cx.subscribe_in(&question, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { shift: false, .. }) {
                this.send(window, cx);
            }
        });
        let provider = saved(cx).ok().and_then(|saved| {
            let mut all = providers(&saved).into_iter();
            all.find(|provider| provider.id == saved.ai_provider)
                .map(|provider| (provider.id, provider.name.into()))
        });
        Self {
            place,
            known,
            provider,
            turns: Vec::new(),
            question,
            asking: None,
            error: None,
            scroll: ScrollHandle::new(),
            _typing: typing,
        }
    }

    pub fn focus(&self, window: &mut Window, cx: &mut App) {
        let question = self.question.focus_handle(cx);
        window.focus(&question, cx);
    }

    fn send(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (Some((provider, _)), Ok(settings)) = (self.provider.clone(), saved(cx)) else {
            return;
        };
        let asked = self.question.read(cx).value();
        if self.asking.is_some() || asked.trim().is_empty() {
            return;
        }
        let place = self.place.clone();
        let fields = self.known.borrow().names();
        let turn = |role: &str, content: &str| ChatTurn {
            role: role.into(),
            content: content.into(),
        };
        let earlier: Vec<_> = self
            .turns
            .iter()
            .flat_map(|t| [turn("user", &t.asked), turn("assistant", &t.answer.said)])
            .collect();
        let prompt = asked.clone();
        let answer = engine::run(async move {
            let question = Question {
                database: &place.database,
                collection: &place.collection,
                fields: &fields,
                earlier: &earlier,
                prompt: prompt.trim(),
                script: false,
            };
            ask(&settings, &provider, question).await
        });
        self.error = None;
        self.asking = Some(cx.spawn_in(window, async move |this, cx| {
            let answer = answer.await;
            this.update_in(cx, |this, window, cx| {
                this.asking = None;
                match answer {
                    Ok(answer) => this.add(asked, answer, window, cx),
                    Err(error) => this.error = Some(error.into()),
                }
                this.scroll.scroll_to_bottom();
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn add(
        &mut self,
        asked: SharedString,
        answer: Answer,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let text = text_of(&answer.query);
        let lines = text.lines().count();
        let query = cx.new(|cx| {
            let mut query = EditorState::new(window, cx)
                .line_number(false)
                .folding(false)
                .soft_wrap(true)
                .default_value(text);
            query.set_highlighter_factory(highlight::factory(), cx);
            query
        });
        // What was typed since is for the next one.
        if self.question.read(cx).value() == asked {
            self.question
                .update(cx, |question, cx| question.set_value("", window, cx));
        }
        self.turns.push(Turn {
            asked,
            answer,
            query,
            lines,
            open: false,
        });
    }

    fn render_provider(&self, cx: &Context<Self>) -> impl IntoElement {
        let offered = saved(cx).map_or_else(|_| Vec::new(), |saved| providers(&saved));
        let chosen = self.provider.clone();
        let view = cx.weak_entity();
        let name = chosen.as_ref().map(|(_, name)| name.clone());
        Button::new("choose-provider")
            .ghost()
            .small()
            .label(name.unwrap_or(t("Choose a provider").into()))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                offered.iter().fold(menu, |menu, provider| {
                    let (id, name) = (provider.id.clone(), SharedString::from(&provider.name));
                    let is_chosen = chosen.as_ref().is_some_and(|(chosen, _)| *chosen == id);
                    let view = view.clone();
                    let item = PopupMenuItem::new(name.clone()).checked(is_chosen);
                    menu.item(item.on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| {
                            this.provider = Some((id.clone(), name.clone()));
                            cx.notify();
                        })
                        .ok();
                    }))
                })
            })
    }

    fn render_turn(&self, ix: usize, turn: &Turn, cx: &Context<Self>) -> impl IntoElement {
        let text = SharedString::from(&turn.answer.text);
        let button = |id: &'static str, run: bool| {
            Button::new((id, ix))
                .small()
                .on_click(cx.listener(move |this, _, _, cx| {
                    let query = this.turns[ix].answer.query.clone();
                    cx.emit(AssistantEvent::Use { query, run });
                }))
        };
        let muted = cx.theme().muted_foreground;
        v_flex()
            .gap(px(12.))
            .child(
                h_flex().justify_end().child(
                    div()
                        .max_w(px(320.))
                        .px(px(12.))
                        .py(px(8.))
                        .rounded(px(10.))
                        .bg(cx.theme().accent)
                        .child(turn.asked.clone()),
                ),
            )
            .children(turn.answer.thoughts.as_ref().map(|thoughts| {
                v_flex()
                    .items_start()
                    .gap(px(6.))
                    .child(
                        Button::new(("show-thoughts", ix))
                            .ghost()
                            .xsmall()
                            .label(if turn.open {
                                t("Hide its notes")
                            } else {
                                t("Show its notes")
                            })
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.turns[ix].open ^= true;
                                cx.notify();
                            })),
                    )
                    .when(turn.open, |this| {
                        this.child(
                            div()
                                .id(("thoughts", ix))
                                .role(Role::Note)
                                .aria_label(thoughts.clone())
                                .test_support()
                                .text_color(muted)
                                .child(thoughts.clone()),
                        )
                    })
            }))
            .child(
                div()
                    .id(("answer", ix))
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .test_support()
                    .child(text),
            )
            .child(
                Editor::new(&turn.query)
                    .readonly(true)
                    .aria_label(t("Query"))
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.5))
                    // A long line wraps, so there is room for some more.
                    .h(px((turn.lines.min(11) + 2) as f32 * 20.)),
            )
            .child(
                h_flex()
                    .gap(px(8.))
                    .child(
                        button("run-answer", true)
                            .primary()
                            .icon(IconName::Play)
                            .label(t("Insert and run")),
                    )
                    .child(button("use-answer", false).outline().label(t("Insert")))
                    .child(
                        Button::new(("copy-answer", ix))
                            .ghost()
                            .small()
                            .icon(IconName::Copy)
                            .accessibility_label(t("Copy"))
                            .tooltip(t("Copy"))
                            .on_click(cx.listener(move |this, _, _, cx| {
                                let text = text_of(&this.turns[ix].answer.query);
                                cx.write_to_clipboard(ClipboardItem::new_string(text));
                            })),
                    ),
            )
    }

    /// Who is told what, before anyone is.
    fn note(&self, cx: &App) -> SharedString {
        match (saved(cx), &self.provider) {
            (Err(error), _) => {
                format!("{} {error}", t("MQLens could not read the AI settings.")).into()
            }
            (_, Some((_, name))) => tf(
                "Your question and the names of the fields go to {name}, but no documents.",
                &[("name", name)],
            )
            .into(),
            _ => t("Choose who is to answer. More providers can be set up in the current MQLens.")
                .into(),
        }
    }
}

impl Render for AssistantView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let note = self.note(cx);
        let icon = |id: &'static str, name: &'static str, icon| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .accessibility_label(name)
                .tooltip(name)
        };
        let send = if self.asking.is_some() {
            Button::new("stop-asking")
                .danger()
                .small()
                .label(t("Stop"))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.asking = None;
                    cx.notify();
                }))
        } else {
            Button::new("send")
                .primary()
                .small()
                .icon(IconName::ArrowUp)
                .label(t("Send"))
                .on_click(cx.listener(|this, _, window, cx| this.send(window, cx)))
        };
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(t("Assistant")))
                    .child(
                        h_flex()
                            .flex_none()
                            .child(icon("new-chat", t("New chat"), IconName::Plus).on_click(
                                cx.listener(|this, _, window, cx| {
                                    this.turns.clear();
                                    (this.asking, this.error) = (None, None);
                                    this.focus(window, cx);
                                    cx.notify();
                                }),
                            ))
                            .child(icon("close-assistant", t("Close"), IconName::X).on_click(
                                cx.listener(|_, _, _, cx| cx.emit(AssistantEvent::Closed)),
                            )),
                    ),
            )
            .child(
                v_flex()
                    .id("chat")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .track_scroll(&self.scroll)
                    .p(px(16.))
                    .gap(px(24.))
                    .children(
                        self.turns
                            .iter()
                            .enumerate()
                            .map(|(ix, turn)| self.render_turn(ix, turn, cx)),
                    )
                    .children(self.asking.as_ref().map(|_| {
                        div()
                            .text_color(cx.theme().muted_foreground)
                            .child(t("Waiting for the answer"))
                    }))
                    .children(
                        self.error
                            .as_ref()
                            .map(|error| alert("assistant-error", error)),
                    ),
            )
            .child(
                v_flex()
                    .flex_none()
                    .p(px(16.))
                    .gap(px(10.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div().id("question").test_support().child(
                            Editor::new(&self.question)
                                .aria_label(t("Question"))
                                .h(px(76.)),
                        ),
                    )
                    .child(
                        h_flex()
                            .justify_between()
                            .child(self.render_provider(cx))
                            .child(send),
                    )
                    .child(
                        div()
                            .id("assistant-note")
                            .role(Role::Note)
                            .aria_label(note.clone())
                            .test_support()
                            .text_size(px(12.))
                            .text_color(cx.theme().muted_foreground)
                            .child(note),
                    ),
            )
    }
}
