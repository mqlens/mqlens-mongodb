//! Finding MongoDB's own programs, which dump and restore need.

use crate::engine;
use crate::workspace::alert;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::{
    ActiveTheme as _,
    button::{Button, ButtonVariants as _},
    h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, FontWeight, Global, IntoElement, PathPromptOptions, Role, SharedString, Task,
    Window, div, px,
};
use mqlens_core::mongotools::{ToolInfo, locate_tool, managed_tools};
use std::path::{Path, PathBuf};

const DOWNLOAD: &str = "https://www.mongodb.com/try/download/database-tools";

/// Where to look before the folders of `PATH`.
#[derive(Clone, Default)]
struct Folders {
    /// The settings folder, where today's app installs them.
    config: Option<PathBuf>,
    chosen: Option<PathBuf>,
}

impl Global for Folders {}

pub fn init(config: &Path, cx: &mut App) {
    cx.default_global::<Folders>().config = Some(config.into());
}

enum State {
    Looking,
    Missing,
    Ready(ToolInfo),
}

/// One of the tools. Shows what to do as long as it is missing.
pub struct Tool {
    name: &'static str,
    state: State,
    error: Option<SharedString>,
    looking: Option<Task<()>>,
}

impl Tool {
    pub fn new(name: &'static str, cx: &mut Context<Self>) -> Self {
        let mut this = Self {
            name,
            state: State::Looking,
            error: None,
            looking: None,
        };
        this.look(None, cx);
        this
    }

    /// The program, once it is found.
    pub fn path(&self) -> Option<String> {
        match &self.state {
            State::Ready(tool) => Some(tool.path.clone()),
            _ => None,
        }
    }

    /// Such as `mongodump 100.17.0`.
    pub fn version(&self) -> Option<String> {
        match &self.state {
            State::Ready(tool) => Some(tool.version.replace(" version:", "")),
            _ => None,
        }
    }

    /// Looks in `chosen` first, if it is given, and remembers it if it is there.
    fn look(&mut self, chosen: Option<PathBuf>, cx: &mut Context<Self>) {
        self.error = None;
        let (name, folders) = (self.name, cx.default_global::<Folders>().clone());
        let folder = chosen.clone();
        let found = engine::run(async move {
            let find = move || {
                let folder = folder.or(folders.chosen);
                let folder = folder.map(|folder| folder.to_string_lossy().into_owned());
                let managed = folders.config.as_deref().and_then(managed_tools);
                locate_tool(name, folder.as_deref(), managed.as_deref())
            };
            let found = tokio::task::spawn_blocking(find).await;
            found.map_err(|error| error.to_string())
        });
        self.looking = Some(cx.spawn(async move |this, cx| {
            let found = found.await.ok().flatten();
            this.update(cx, |this, cx| {
                this.state = match (found, &chosen) {
                    (Some(tool), _) => {
                        if chosen.is_some() {
                            cx.default_global::<Folders>().chosen = chosen;
                        }
                        State::Ready(tool)
                    }
                    (None, Some(folder)) => {
                        let folder = folder.display();
                        let error = format!("There is no working {} in {folder}.", this.name);
                        this.error = Some(error.into());
                        State::Missing
                    }
                    (None, None) => State::Missing,
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn choose(&mut self, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: false,
            directories: true,
            multiple: false,
            prompt: None,
        });
        cx.spawn(async move |this, cx| {
            let chosen = chosen.await;
            this.update(cx, |this, cx| match chosen {
                Ok(Ok(Some(folders))) => this.look(folders.into_iter().next(), cx),
                Ok(Err(error)) => {
                    this.error = Some(error.to_string().into());
                    cx.notify();
                }
                // Nothing was chosen.
                _ => {}
            })
            .ok();
        })
        .detach();
    }
}

impl Render for Tool {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let pane = v_flex().flex_1().min_h_0().p(px(24.)).gap(px(12.));
        if !matches!(self.state, State::Missing) {
            return pane.child(
                div()
                    .text_color(muted)
                    .child(format!("Looking for {}", self.name)),
            );
        }
        let needs: SharedString = format!(
            "This needs {}, which comes with MongoDB's Database Tools.",
            self.name
        )
        .into();
        pane.child(
            div()
                .id("tool-missing")
                .role(Role::Status)
                .aria_label(needs.clone())
                .test_support()
                .font_weight(FontWeight::MEDIUM)
                .child(needs),
        )
        .child(
            div()
                .text_color(muted)
                .child("If they are on this computer already, choose the folder they are in."),
        )
        .children(self.error.as_ref().map(|error| alert("tools-error", error)))
        .child(
            h_flex()
                .gap(px(8.))
                .child(
                    Button::new("choose-tools")
                        .primary()
                        .label("Choose the folder")
                        .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
                )
                .child(
                    Button::new("download-tools")
                        .outline()
                        .label("Get them from mongodb.com")
                        .on_click(|_, _, cx| cx.open_url(DOWNLOAD)),
                )
                .child(
                    Button::new("look-for-tools")
                        .ghost()
                        .label("Look again")
                        .on_click(cx.listener(|this, _, _, cx| this.look(None, cx))),
                ),
        )
    }
}
