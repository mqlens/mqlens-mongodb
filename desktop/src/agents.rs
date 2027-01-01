//! Lets AI agents on this computer use the connections that are shared with
//! them, and asks before one of them writes.

use crate::assistant::saved;
use crate::engine;
use crate::highlight;
use crate::language::{known, t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogId,
    h_flex,
    input::{Editor, EditorState, Input, InputState},
    switch::Switch,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, ClipboardItem, Context, Entity, IntoElement, Role, SharedString, Task, Window,
    div, px,
};
use mqlens_core::mcp::{ANSWER_WITHIN, Affects, Agents, Call, Event, Server, Write, new_token};
use mqlens_core::profiles::ConnectionProfile;
use std::collections::VecDeque;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::oneshot;

const MOST_CALLS: usize = 200;
/// A click under way when the question opens was meant for something else.
const ALLOW_AFTER: Duration = Duration::from_secs(1);

pub struct AgentsView {
    pub agents: Arc<Agents>,
    /// The names of the connections agents may use.
    names: SharedString,
    /// Agents are let in while this is there.
    server: Option<Server>,
    starting: Option<Task<()>>,
    token: String,
    /// Whether the token can be read on the page.
    showing: bool,
    port: Entity<InputState>,
    error: Option<SharedString>,
    /// The last one first.
    calls: VecDeque<Call>,
    _listening: Task<()>,
}

impl AgentsView {
    pub fn new(
        profiles: Vec<ConnectionProfile>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let names: Vec<_> = profiles.iter().filter(|p| p.mcp_enabled).collect();
        let names: Vec<_> = names.iter().map(|profile| profile.name.as_str()).collect();
        let names = names.join(", ").into();
        let (agents, mut events) = Agents::new(env!("CARGO_PKG_VERSION"), profiles);
        let listening = cx.spawn_in(window, async move |this, cx| {
            while let Some(event) = events.recv().await {
                let told = this.update_in(cx, |this, window, cx| match event {
                    Event::Write(write) => ask(write, window, cx),
                    Event::Called(call) => {
                        this.calls.push_front(call);
                        this.calls.truncate(MOST_CALLS);
                        cx.notify();
                    }
                });
                if told.is_err() {
                    return;
                }
            }
        });
        // Agents that know the one of today's app get in here as well.
        let saved = saved(cx).unwrap_or_default();
        let port = saved.mcp_port.to_string();
        let token = Some(saved.mcp_token.clone()).filter(|token| !token.is_empty());
        Self {
            agents,
            names,
            server: None,
            starting: None,
            token: token.unwrap_or_else(new_token),
            showing: false,
            port: cx.new(|cx| InputState::new(window, cx).default_value(port)),
            error: None,
            calls: VecDeque::new(),
            _listening: listening,
        }
    }

    pub fn is_on(&self) -> bool {
        self.server.is_some()
    }

    fn turn(&mut self, on: bool, cx: &mut Context<Self>) {
        (self.server, self.starting, self.error) = (None, None, None);
        cx.notify();
        if !on {
            return;
        }
        let typed = self.port.read(cx).value();
        // Without one, any that is free will do.
        let port = match (typed.trim(), saved(cx).map(|saved| saved.mcp_port)) {
            ("0", Ok(0)) => 0,
            (typed, _) => match typed.parse::<u16>() {
                Ok(port) if port > 0 => port,
                _ => {
                    self.error = Some(t("Type a port from 1 to 65535.").into());
                    return;
                }
            },
        };
        let starting = Server::start(port, self.token.clone(), self.agents.clone());
        let starting = engine::run(starting);
        self.starting = Some(cx.spawn(async move |this, cx| {
            let started = starting.await;
            this.update(cx, |this, cx| {
                this.starting = None;
                match started {
                    Ok(server) => this.server = Some(server),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    fn ask_for_new_token(&self, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let this = this.clone();
            dialog
                .confirm()
                .title(t("Make a new token?"))
                .description(
                    t("Agents with the old one are shut out until you set them up again. The new one lasts until you close MQLens."),
                )
                .ok_text(t("Make new token"))
                .on_ok(move |_, _, cx| {
                    this.update(cx, |this, cx| {
                        this.token = new_token();
                        let on = this.is_on();
                        this.turn(on, cx);
                    });
                    true
                })
        });
    }

    fn address(&self, cx: &App) -> String {
        match &self.server {
            Some(server) => server.address(),
            None => format!("http://127.0.0.1:{}/mcp", self.port.read(cx).value()),
        }
    }

    /// What sets up Claude Code, with `token` in it.
    fn command(&self, token: &str, cx: &App) -> SharedString {
        let address = self.address(cx);
        let header = format!("--header \"Authorization: Bearer {token}\"");
        format!("claude mcp add --transport http mqlens {address} {header}").into()
    }

    /// What sets up Cursor and most others.
    fn settings(&self, cx: &App) -> String {
        let bearer = format!("Bearer {}", self.token);
        let server = serde_json::json!({
            "url": self.address(cx), "headers": { "Authorization": bearer },
        });
        let settings = serde_json::json!({ "mcpServers": { "mqlens": server } });
        serde_json::to_string_pretty(&settings).unwrap_or_default()
    }

    fn render_setup(&self, cx: &Context<Self>) -> impl IntoElement {
        let shown = if self.showing {
            self.token.as_str()
        } else {
            "••••••••"
        };
        let command = self.command(shown, cx);
        let button =
            |id: &'static str, label: &'static str| Button::new(id).outline().small().label(label);
        section(t("Connect an agent"))
            .child(
                div()
                    .id("agents-command")
                    .role(Role::Code)
                    .aria_label(command.clone())
                    .test_support()
                    .p(px(12.))
                    .rounded(cx.theme().radius)
                    .bg(cx.theme().muted)
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.5))
                    .child(command),
            )
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(
                        button("copy-command", t("Copy for Claude Code")).on_click(cx.listener(
                            |this, _, _, cx| {
                                let command = this.command(&this.token, cx).to_string();
                                cx.write_to_clipboard(ClipboardItem::new_string(command));
                            },
                        )),
                    )
                    .child(
                        button("copy-settings", t("Copy for Cursor and others")).on_click(
                            cx.listener(|this, _, _, cx| {
                                let settings = this.settings(cx);
                                cx.write_to_clipboard(ClipboardItem::new_string(settings));
                            }),
                        ),
                    )
                    .child(
                        button(
                            "show-token",
                            if self.showing {
                                t("Hide token")
                            } else {
                                t("Show token")
                            },
                        )
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.showing ^= true;
                            cx.notify();
                        })),
                    )
                    .child(button("new-token", t("New token")).on_click(
                        cx.listener(|this, _, window, cx| this.ask_for_new_token(window, cx)),
                    )),
            )
    }

    fn render_call(&self, ix: usize, call: &Call, cx: &App) -> AnyElement {
        let said = match call.ok {
            true => known(&call.said),
            false => call.said.clone(),
        };
        let parts = [call.tool, &call.place, &said];
        let parts = parts.iter().filter(|part| !part.is_empty());
        let label = parts.copied().collect::<Vec<_>>().join(", ");
        h_flex()
            .id(("agent-call", ix))
            .role(Role::ListItem)
            .aria_label(label)
            .test_support()
            .py(px(8.))
            .gap(px(12.))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                div()
                    .w(px(130.))
                    .flex_none()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.5))
                    .child(call.tool),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .child(call.place.clone()),
            )
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .when(!call.ok, |this| {
                        this.text_color(crate::theme::danger_text(cx))
                    })
                    .child(said),
            )
            .into_any_element()
    }
}

fn section(name: &'static str) -> gpui_kit::Div {
    v_flex().gap(px(10.)).child(title(name))
}

impl Render for AgentsView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let on = self.is_on() || self.starting.is_some();
        let address: SharedString = match &self.server {
            Some(server) => tf(
                "Agents on this computer connect at {address}.",
                &[("address", &server.address().to_string())],
            ),
            None if on => t("Starting.").into(),
            None => t("Agents cannot use MQLens.").into(),
        }
        .into();
        let muted = cx.theme().muted_foreground;
        let names = if self.names.is_empty() {
            t("None").into()
        } else {
            self.names.clone()
        };
        panel(cx).size_full().child(bar(cx).child(title(t("AI agents")))).child(
            v_flex()
                .id("agents")
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(20.))
                .gap(px(28.))
                .child(
                    v_flex()
                        .gap(px(10.))
                        .child(
                            h_flex()
                                .justify_between()
                                .gap(px(16.))
                                .child(
                                    v_flex()
                                        .min_w_0()
                                        .gap(px(4.))
                                        .child(t("Let AI agents use MQLens until it closes"))
                                        .child(
                                            div()
                                                .id("agents-address")
                                                .role(Role::Status)
                                                .aria_label(address.clone())
                                                .test_support()
                                                .text_color(muted)
                                                .child(address),
                                        ),
                                )
                                .child(
                                    Switch::new("agents-on")
                                        .checked(on)
                                        .accessibility_label(t("Let AI agents use MQLens"))
                                        .on_change(cx.listener(|this, on: &bool, _, cx| {
                                            this.turn(*on, cx)
                                        })),
                                ),
                        )
                        .children(self.error.as_ref().map(|error| alert("agents-error", error)))
                        .child(
                            h_flex()
                                .gap(px(10.))
                                .child(t("Port"))
                                .child(
                                    div().w(px(100.)).child(
                                        Input::new(&self.port)
                                            .id("agents-port")
                                            .aria_label(t("Port"))
                                            .disabled(on),
                                    ),
                                ),
                        ),
                )
                .child(self.render_setup(cx))
                .child(
                    section(t("Connections agents can use"))
                        .child(
                            div()
                                .id("shared-connections")
                                .role(Role::Note)
                                .aria_label(names.clone())
                                .test_support()
                                .child(names),
                        )
                        .child(div().text_color(muted).child(
                            t("You choose them in the current MQLens, with “Expose to MCP agents”. MQLens asks you before an agent writes."),
                        )),
                )
                .child(
                    section(t("Recent calls"))
                        .when(self.calls.is_empty(), |this| {
                            this.child(div().text_color(muted).child(t("No agent has called yet.")))
                        })
                        .child(
                            v_flex().children(
                                self.calls
                                    .iter()
                                    .enumerate()
                                    .map(|(ix, call)| self.render_call(ix, call, cx)),
                            ),
                        ),
                ),
        )
    }
}

/// A write that waits for the person.
struct WriteView {
    what: SharedString,
    text: Entity<EditorState>,
    lines: usize,
    /// What has to be typed first.
    type_name: Option<(SharedString, Entity<InputState>)>,
    asked: Instant,
    answer: Option<oneshot::Sender<bool>>,
    dialog: Option<DialogId>,
    _waiting: Task<()>,
}

/// Asks the person about `write`, until it is decided or nobody waits any more.
pub fn ask(write: Write, window: &mut Window, cx: &mut App) {
    let view = cx.new(|cx| WriteView::new(write, window, cx));
    let shown = view.clone();
    let dialog = window.open_dialog(cx, move |dialog, _, _| {
        let closed = shown.clone();
        dialog
            .title(t("An agent wants to change data"))
            .w(px(560.))
            .overlay_closable(false)
            // It may open while something else is typed: Enter is no answer.
            .on_ok(|_, _, _| false)
            .on_close(move |_, _, cx| closed.update(cx, |this, _| this.decide(false)))
            .child(shown.clone())
    });
    view.update(cx, |this, _| this.dialog = Some(dialog));
}

impl WriteView {
    fn new(write: Write, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let Write {
            tool,
            connection,
            namespace,
            what: text,
            affects,
            type_name,
            answer,
        } = write;
        let mut what = tf(
            "An agent wants to use {tool} on {place}, {connection}.",
            &[
                ("tool", tool),
                ("place", &namespace),
                ("connection", &connection),
            ],
        );
        match affects {
            Affects::New => {}
            Affects::About(count) => {
                let count = crate::tasks::documents(count);
                what = format!(
                    "{what} {}",
                    tf("It is about {documents}.", &[("documents", &count)])
                );
            }
            Affects::Unknown => {
                let all = t("MQLens could not count the documents, so it may be all of them.");
                what = format!("{what} {all}");
            }
        }
        let type_name = type_name.map(|name| {
            let input = cx.new(|cx| InputState::new(window, cx));
            cx.observe(&input, |_, _, cx| cx.notify()).detach();
            (name.into(), input)
        });
        let waiting = cx.spawn_in(window, async move |this, cx| {
            loop {
                cx.background_executor()
                    .timer(Duration::from_millis(250))
                    .await;
                let gone = this.update_in(cx, |this, window, cx| {
                    let gone = this.answer.as_ref().is_none_or(|answer| answer.is_closed());
                    if gone {
                        this.close(window, cx);
                    }
                    cx.notify();
                    gone
                });
                if gone.unwrap_or(true) {
                    return;
                }
            }
        });
        Self {
            what: what.into(),
            lines: text.lines().count(),
            text: cx.new(|cx| {
                let mut editor = EditorState::new(window, cx)
                    .line_number(false)
                    .default_value(text);
                editor.set_highlighter_factory(highlight::factory(), cx);
                editor
            }),
            type_name,
            asked: Instant::now(),
            answer: Some(answer),
            dialog: None,
            _waiting: waiting,
        }
    }

    fn decide(&mut self, allowed: bool) {
        if let Some(answer) = self.answer.take() {
            // Nobody may wait for it any more.
            let _ = answer.send(allowed);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut App) {
        if let Some(dialog) = self.dialog {
            window.close_dialog_by_id(dialog, cx);
        }
    }
}

impl Render for WriteView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let typed = self
            .type_name
            .as_ref()
            .is_none_or(|(name, input)| input.read(cx).value() == *name);
        let may_allow = typed && self.asked.elapsed() >= ALLOW_AFTER;
        let left = ANSWER_WITHIN.saturating_sub(self.asked.elapsed()).as_secs();
        let button = |id: &'static str, allowed: bool| {
            Button::new(id).on_click(cx.listener(move |this, _, window, cx| {
                this.decide(allowed);
                this.close(window, cx);
            }))
        };
        v_flex()
            .gap(px(14.))
            .child(
                div()
                    .id("agent-write")
                    .role(Role::Status)
                    .aria_label(self.what.clone())
                    .test_support()
                    .child(self.what.clone()),
            )
            .child(
                Editor::new(&self.text)
                    .readonly(true)
                    .aria_label(t("What it would write"))
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.5))
                    .h(px((self.lines.min(12) + 2) as f32 * 20.)),
            )
            .child(div().text_color(cx.theme().muted_foreground).child(tf(
                "Allow it only if you asked for this. It is refused on its own in {count} seconds.",
                &[("count", &left.to_string())],
            )))
            .children(self.type_name.as_ref().map(|(name, input)| {
                let label = tf("Type {name} to allow it", &[("name", name)]);
                v_flex()
                    .gap(px(6.))
                    .child(label.clone())
                    .child(Input::new(input).id("write-name").aria_label(label))
            }))
            .child(
                h_flex()
                    .justify_end()
                    .gap(px(8.))
                    .child(button("refuse-write", false).outline().label(t("Refuse")))
                    .child(
                        button("allow-write", true)
                            .primary()
                            .label(t("Allow once"))
                            .disabled(!may_allow),
                    ),
            )
    }
}
