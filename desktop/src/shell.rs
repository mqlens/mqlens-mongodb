//! Writing scripts and running them in MongoDB's own shell.

use crate::document::unless_unsaved;
use crate::engine;
use crate::highlight;
use crate::language::{t, tf};
use crate::results::Results;
use crate::tools::Tool;
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Enter, InputEvent},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, PathPromptOptions, Role,
    SharedString, Subscription, Task, Window, div, point, px, relative,
};
use mqlens_core::connect::Connection;
use mqlens_core::shell::Shell;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::unbounded_channel;

/// Of what the shell said, in bytes.
const KEPT: usize = 512 * 1024;

pub struct Closed;

enum State {
    /// For mongosh to be found.
    Waiting,
    Starting(#[allow(dead_code)] Task<()>),
    Ready(Arc<Shell>),
    Running(Arc<Shell>, #[allow(dead_code)] Task<()>),
    /// Why there is no shell.
    Ended(SharedString),
}

pub struct ShellView {
    connection: Arc<Connection>,
    /// Where it starts.
    start: String,
    /// Where it is now.
    database: SharedString,
    tool: Entity<Tool>,
    state: State,
    script: Entity<EditorState>,
    /// The script as it was in its file.
    opened: SharedString,
    said: String,
    console: Entity<EditorState>,
    results: Entity<Results>,
    /// How many documents the last script ended with, as the tab says it.
    found: Option<SharedString>,
    shows_console: bool,
    took: Option<Duration>,
    error: Option<SharedString>,
    _changes: Vec<Subscription>,
}

impl EventEmitter<Closed> for ShellView {}

impl Drop for ShellView {
    fn drop(&mut self) {
        self.end();
    }
}

impl ShellView {
    pub fn new(
        connection: Arc<Connection>,
        database: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tool = cx.new(|cx| Tool::of("mongosh", &connection, cx));
        let script = cx.new(|cx| {
            let mut script =
                EditorState::new(window, cx).placeholder("db.collection.find({}).limit(20)");
            script.set_highlighter_factory(highlight::factory(), cx);
            script
        });
        let changes = vec![
            // A script that is busy would not notice.
            cx.on_app_quit(|this, _| {
                this.end();
                async {}
            }),
            cx.observe_in(&tool, window, |this, _, window, cx| {
                if matches!(this.state, State::Waiting) {
                    this.begin(window, cx);
                }
            }),
            cx.subscribe_in(&script, window, |this, _, event, window, cx| {
                if matches!(
                    event,
                    InputEvent::PressEnter {
                        secondary: true,
                        ..
                    }
                ) {
                    this.run(true, window, cx);
                }
            }),
        ];
        let theirs = connection.is_shared();
        let mut this = Self {
            connection,
            start: database.into(),
            database: database.to_string().into(),
            tool,
            state: State::Waiting,
            script,
            opened: SharedString::default(),
            said: String::new(),
            console: cx.new(|cx| {
                EditorState::new(window, cx)
                    .soft_wrap(true)
                    .line_number(false)
            }),
            results: cx.new(|_| Results::new(t("What the script found"))),
            found: None,
            shows_console: false,
            took: None,
            error: None,
            _changes: changes,
        };
        // There is nothing to look for.
        if theirs {
            this.begin(window, cx);
        }
        this
    }

    /// Ends the shell even if a script keeps it busy.
    fn end(&self) {
        if let State::Ready(shell) | State::Running(shell, _) = &self.state {
            shell.stop();
        }
    }

    /// Starts a shell, in place of the one there is.
    fn begin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(program) = self.tool.read(cx).path() else {
            return cx.notify();
        };
        let (connection, database) = (self.connection.clone(), self.start.clone());
        let started =
            engine::run(async move { connection.shell(&program, &database).await.map(Arc::new) });
        let starting = cx.spawn_in(window, async move |this, cx| {
            let started = started.await;
            this.update(cx, |this, cx| {
                this.state = match started {
                    Ok(shell) => State::Ready(shell),
                    Err(error) => State::Ended(error.into()),
                };
                cx.notify();
            })
            .ok();
        });
        self.state = State::Starting(starting);
        self.database = self.start.clone().into();
        (self.took, self.error) = (None, None);
        cx.notify();
    }

    fn restart(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.say(
            &format!(
                "{}\n",
                t("The shell was stopped and started again. Its variables are gone.")
            ),
            window,
            cx,
        );
        self.begin(window, cx);
    }

    fn stop(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.end();
        self.restart(window, cx);
    }

    /// Adds to the console.
    fn say(&mut self, text: &str, window: &mut Window, cx: &mut Context<Self>) {
        self.said.push_str(text);
        if self.said.len() > KEPT {
            let from = self.said.len() - KEPT;
            let line = self.said.as_bytes()[from..]
                .iter()
                .position(|b| *b == b'\n');
            if let Some(line) = line {
                self.said.drain(..=from + line);
            }
        }
        self.show_said(window, cx);
    }

    fn show_said(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let said = self.said.clone();
        self.console.update(cx, |console, cx| {
            console.set_value(said, window, cx);
            // As far down as it goes.
            console.set_scroll_offset(point(px(0.), px(-1e7)), cx);
        });
        cx.notify();
    }

    /// Runs the script, or `one` part: what is selected, or else the statement
    /// at the cursor.
    fn run(&mut self, one: bool, window: &mut Window, cx: &mut Context<Self>) {
        let State::Ready(shell) = &self.state else {
            return;
        };
        let shell = shell.clone();
        let editor = self.script.read(cx);
        let (whole, selected) = (editor.value(), editor.selected_value());
        let (script, at) = match (one, selected.trim().is_empty()) {
            (false, _) => (whole, None),
            (true, false) => (selected, None),
            (true, true) => (whole, Some(editor.cursor())),
        };
        if script.trim().is_empty() {
            return;
        }
        let (tell, mut told) = unbounded_channel();
        let begun = Instant::now();
        let work = engine::run({
            let shell = shell.clone();
            async move {
                let said = |line: String| {
                    tell.send(line).ok();
                };
                shell.run(&script, at, &said).await
            }
        });
        let running = cx.spawn_in(window, async move |this, cx| {
            // Ends with the work, which holds the other end.
            while let Some(line) = told.recv().await {
                let mut lines = line + "\n";
                while let Ok(line) = told.try_recv() {
                    lines.push_str(&line);
                    lines.push('\n');
                }
                this.update_in(cx, |this, window, cx| this.say(&lines, window, cx))
                    .ok();
            }
            let ran = work.await;
            this.update_in(cx, |this, window, cx| {
                let State::Running(shell, _) = &this.state else {
                    return;
                };
                let shell = shell.clone();
                match ran {
                    Ok(ran) => {
                        this.state = State::Ready(shell);
                        this.database = ran.database.into();
                        this.took = Some(begun.elapsed());
                        this.error = ran
                            .failed
                            .then(|| t("The script stopped with an error.").into());
                        this.shows_console = ran.page.is_none();
                        this.found = ran.page.as_ref().map(|page| {
                            let count = page.documents.len().to_string();
                            let count = [("count", count.as_str())];
                            match page.more {
                                true => tf("Results, first {count}", &count),
                                false => tf("Results, {count}", &count),
                            }
                            .into()
                        });
                        this.results.update(cx, |results, cx| match ran.page {
                            Some(page) => results.show(page, 0, window, cx),
                            None => results.clear(cx),
                        });
                    }
                    Err(error) => this.state = State::Ended(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
        self.state = State::Running(shell, running);
        (self.took, self.error) = (None, None);
        cx.notify();
    }

    fn open(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(paths))) => Ok(paths.into_iter().next()),
                Ok(Err(error)) => Err(error.to_string()),
                // Nothing was chosen.
                _ => return,
            };
            let text = match path {
                Ok(Some(path)) => engine::run(async move { read(&path) }).await,
                Ok(None) => return,
                Err(error) => Err(error),
            };
            this.update_in(cx, |this, window, cx| match text {
                Ok(text) => {
                    let typed = this.script.read(cx).value();
                    let unsaved = !typed.trim().is_empty() && typed != this.opened;
                    unless_unsaved(this, unsaved, window, cx, move |this, window, cx| {
                        this.script
                            .update(cx, |script, cx| script.set_value(text.clone(), window, cx));
                        this.opened = text.clone().into();
                        this.error = None;
                        cx.notify();
                    });
                }
                Err(error) => {
                    this.error = Some(error.into());
                    cx.notify();
                }
            })
            .ok();
        })
        .detach();
    }

    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        if let State::Ended(error) = &self.state {
            return alert("shell-error", error).into_any_element();
        }
        if let Some(error) = &self.error {
            return alert("shell-error", error).into_any_element();
        }
        let asks = self.connection.asks_for_name();
        let (text, color): (SharedString, _) = match (&self.state, self.took) {
            (State::Running(..), _) => (t("Running").into(), cx.theme().muted_foreground),
            (State::Ready(_), Some(took)) => {
                let text = match took.as_millis() {
                    ms @ ..10_000 => tf("Finished in {count} ms", &[("count", &ms.to_string())]),
                    ms => tf(
                        "Finished in {count} s",
                        &[("count", &(ms / 1000).to_string())],
                    ),
                };
                (text.into(), cx.theme().muted_foreground)
            }
            (State::Ready(_), None) if asks => (
                t("Ready. Nothing asks before a script changes or deletes data.").into(),
                cx.theme().warning,
            ),
            (State::Ready(_), None) if self.connection.is_shared() => (
                t("Ready. It runs on the MQLens Server, which is where its files are.").into(),
                cx.theme().success,
            ),
            (State::Ready(_), None) => (t("Ready").into(), cx.theme().success),
            _ => (t("Starting mongosh").into(), cx.theme().muted_foreground),
        };
        div()
            .id("shell-status")
            .role(Role::Status)
            .aria_label(text.clone())
            .test_support()
            .truncate()
            .text_color(color)
            .child(text)
            .into_any_element()
    }

    fn render_buttons(&self, cx: &Context<Self>) -> impl IntoElement {
        let idle = matches!(self.state, State::Ready(_));
        let running = matches!(self.state, State::Running(..));
        h_flex()
            .flex_none()
            .gap(px(8.))
            .child(
                Button::new("open-script")
                    .ghost()
                    .small()
                    .icon(IconName::FolderOpen)
                    .label(t("Open script"))
                    .on_click(cx.listener(|this, _, window, cx| this.open(window, cx))),
            )
            .child(
                Button::new("restart-shell")
                    .ghost()
                    .small()
                    .icon(IconName::RotateCw)
                    .label(t("Restart"))
                    .disabled(!idle && !matches!(self.state, State::Ended(_)))
                    .on_click(cx.listener(|this, _, window, cx| this.restart(window, cx))),
            )
            .child(match running {
                true => Button::new("stop-shell")
                    .danger()
                    .small()
                    .icon(IconName::Square)
                    .label(t("Stop"))
                    .on_click(cx.listener(|this, _, window, cx| this.stop(window, cx))),
                false => Button::new("run-shell")
                    .primary()
                    .small()
                    .icon(IconName::Play)
                    .label(t("Run"))
                    .tooltip(t(
                        "Run all of it (Shift+Enter). Ctrl+Enter runs one statement.",
                    ))
                    .disabled(!idle)
                    .on_click(cx.listener(|this, _, window, cx| this.run(false, window, cx))),
            })
    }

    fn render_output(&self, cx: &Context<Self>) -> impl IntoElement {
        let mono = cx.theme().mono_font_family.clone();
        let found = self.found.clone().unwrap_or(t("Results").into());
        let tab = |id: &'static str, name: SharedString, icon, console: bool| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .label(name.clone())
                .accessibility_label(name)
                .selected(self.shows_console == console)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.shows_console = console;
                    cx.notify();
                }))
        };
        let nothing = match self.took {
            Some(_) => t("The script did not end with documents. The console has what it said."),
            None => t("The documents a script ends with are shown here."),
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .flex_none()
                    .h(px(44.))
                    .px(px(16.))
                    .gap(px(8.))
                    .border_b_1()
                    .border_color(cx.theme().border)
                    .child(tab("show-results", found, IconName::Table2, false))
                    .child(tab(
                        "show-console",
                        t("Console").into(),
                        IconName::SquareTerminal,
                        true,
                    ))
                    .child(div().flex_1().min_w_0().child(self.render_status(cx)))
                    .child(match self.shows_console {
                        true => Button::new("clear-console")
                            .ghost()
                            .small()
                            .icon(IconName::Eraser)
                            .label(t("Clear"))
                            .on_click(cx.listener(|this, _, window, cx| {
                                this.said.clear();
                                this.show_said(window, cx);
                            }))
                            .into_any_element(),
                        false => Results::render_views(&self.results, cx).into_any_element(),
                    }),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(match (self.shows_console, &self.found) {
                        (true, _) => Editor::new(&self.console)
                            .readonly(true)
                            .bordered(false)
                            .aria_label(t("What the shell said"))
                            .font_family(mono)
                            .h(relative(1.))
                            .into_any_element(),
                        (false, Some(_)) => self.results.clone().into_any_element(),
                        (false, None) => div()
                            .p(px(16.))
                            .text_color(cx.theme().muted_foreground)
                            .child(nothing)
                            .into_any_element(),
                    }),
            )
    }
}

fn read(path: &std::path::Path) -> Result<String, String> {
    let text = std::fs::read(path).map_err(|e| {
        tf(
            "The file could not be read: {error}",
            &[("error", &e.to_string())],
        )
    })?;
    let text = String::from_utf8(text).map_err(|_| t("This file is not text."))?;
    Ok(text.trim_start_matches('\u{feff}').replace("\r\n", "\n"))
}

impl Render for ShellView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let found = self.tool.read(cx).path().is_some();
        let page = panel(cx).size_full().child(
            bar(cx)
                .child(
                    Button::new("close-shell")
                        .ghost()
                        .small()
                        .icon(IconName::ArrowLeft)
                        .accessibility_label(t("Back"))
                        .tooltip(t("Back"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
                )
                .child(
                    div()
                        .id("shell-database")
                        .role(Role::Heading)
                        .aria_label(self.database.clone())
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .child(title(self.database.clone())),
                )
                .when(found, |bar| bar.child(self.render_buttons(cx))),
        );
        if !found {
            return page.child(self.tool.clone());
        }
        let shell = cx.entity().downgrade();
        page.child(
            div()
                .id("shell-script")
                .test_support()
                .flex_1()
                .min_h_0()
                .py(px(8.))
                // Before the editor starts a new line.
                .capture_action(move |enter: &Enter, window: &mut Window, cx: &mut App| {
                    if enter.shift && !enter.secondary {
                        cx.stop_propagation();
                        shell
                            .update(cx, |this, cx| this.run(false, window, cx))
                            .ok();
                    }
                })
                .child(
                    Editor::new(&self.script)
                        .bordered(false)
                        .aria_label(t("Script"))
                        .font_family(cx.theme().mono_font_family.clone())
                        .h(relative(1.)),
                ),
        )
        .child(self.render_output(cx))
    }
}
