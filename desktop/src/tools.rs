//! Finding MongoDB's own programs, which dump and restore need.

use crate::engine;
use crate::language::{t, tf};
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
use mqlens_core::connect::Connection;
use mqlens_core::mongotools::{ToolInfo, locate_tool, managed_tools};
use std::collections::HashMap;
use std::path::{Path, PathBuf};

/// Where to look before the folders of `PATH`.
#[derive(Clone, Default)]
struct Folders {
    /// The settings folder, where today's app installs them.
    config: Option<PathBuf>,
    /// For each package.
    chosen: HashMap<&'static str, PathBuf>,
}

impl Global for Folders {}

pub fn init(config: &Path, cx: &mut App) {
    cx.default_global::<Folders>().config = Some(config.into());
}

enum State {
    Looking,
    Missing,
    Ready(ToolInfo),
    /// The MQLens Server has its own.
    Theirs,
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

    /// The one that works on `connection`.
    pub fn of(name: &'static str, connection: &Connection, cx: &mut Context<Self>) -> Self {
        if !connection.is_shared() {
            return Self::new(name, cx);
        }
        Self {
            name,
            state: State::Theirs,
            error: None,
            looking: None,
        }
    }

    /// The program, once it is found. A server needs none from here.
    pub fn path(&self) -> Option<String> {
        match &self.state {
            State::Ready(tool) => Some(tool.path.clone()),
            State::Theirs => Some(String::new()),
            _ => None,
        }
    }

    /// Such as `mongodump 100.17.0`.
    pub fn version(&self) -> Option<String> {
        match &self.state {
            State::Ready(tool) => Some(tool.version.replace(" version:", "")),
            State::Theirs => Some(t("Runs on the MQLens Server").into()),
            _ => None,
        }
    }

    /// What it comes with, as today's app names the folder, and where to get it.
    fn package(&self) -> (&'static str, &'static str) {
        match self.name {
            "mongosh" => ("mongosh", "https://www.mongodb.com/try/download/shell"),
            _ => (
                "database-tools",
                "https://www.mongodb.com/try/download/database-tools",
            ),
        }
    }

    /// Looks in `chosen` first, if it is given, and remembers it if it is there.
    fn look(&mut self, chosen: Option<PathBuf>, cx: &mut Context<Self>) {
        self.error = None;
        let (name, folders) = (self.name, cx.default_global::<Folders>().clone());
        let (package, _) = self.package();
        let folder = chosen.clone();
        let found = engine::run(async move {
            let find = move || {
                let folder = folder.or(folders.chosen.get(package).cloned());
                let folder = folder.map(|folder| folder.to_string_lossy().into_owned());
                let managed = folders.config.as_deref();
                let managed = managed.and_then(|config| managed_tools(config, package));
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
                        if let Some(folder) = chosen {
                            let folders = cx.default_global::<Folders>();
                            folders.chosen.insert(package, folder);
                        }
                        State::Ready(tool)
                    }
                    (None, Some(folder)) => {
                        let folder = folder.display().to_string();
                        let error = tf(
                            "There is no working {name} in {folder}.",
                            &[("name", this.name), ("folder", &folder)],
                        );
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
                    .child(tf("Looking for {name}", &[("name", self.name)])),
            );
        }
        let (package, download) = self.package();
        let needs: SharedString = match package {
            "mongosh" => t("This needs mongosh, MongoDB's own shell.").into(),
            _ => tf(
                "This needs {name}, which comes with MongoDB's Database Tools.",
                &[("name", self.name)],
            )
            .into(),
        };
        pane.child(
            div()
                .id("tool-missing")
                .role(Role::Status)
                .aria_label(needs.clone())
                .test_support()
                .font_weight(FontWeight::MEDIUM)
                .child(needs),
        )
        .child(div().text_color(muted).child(match package {
            "mongosh" => t("If it is on this computer already, choose the folder it is in."),
            _ => t("If they are on this computer already, choose the folder they are in."),
        }))
        .children(self.error.as_ref().map(|error| alert("tools-error", error)))
        .child(
            h_flex()
                .gap(px(8.))
                .child(
                    Button::new("choose-tools")
                        .primary()
                        .label(t("Choose the folder"))
                        .on_click(cx.listener(|this, _, _, cx| this.choose(cx))),
                )
                .child(
                    Button::new("download-tools")
                        .outline()
                        .label(match package {
                            "mongosh" => t("Get it from mongodb.com"),
                            _ => t("Get them from mongodb.com"),
                        })
                        .on_click(move |_, _, cx| cx.open_url(download)),
                )
                .child(
                    Button::new("look-for-tools")
                        .ghost()
                        .label(t("Look again"))
                        .on_click(cx.listener(|this, _, _, cx| this.look(None, cx))),
                ),
        )
    }
}
