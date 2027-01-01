//! The main window: the vault gate, then the saved connections.

use crate::assistant;
use crate::language::{self, t, tf};
use crate::theme::{self, danger_text};
use crate::workspace::Workspace;
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, Image, ImageFormat, IntoElement, Role,
    SharedString, Subscription, Window, div, img, px,
};
use mqlens_core::profiles::VaultStatus;
use mqlens_core::store::ConfigFolder;
use std::sync::Arc;

pub struct MqLens {
    folder: Arc<ConfigFolder>,
    logo: Arc<Image>,
    screen: Screen,
    /// "light", "dark" or "system", as saved in today's app.
    theme: String,
    _appearance: Subscription,
}

enum Screen {
    /// There is no vault, or its file cannot be read.
    NoVault {
        title: SharedString,
        detail: SharedString,
    },
    Locked(Gate),
    Unlocked(Entity<Workspace>),
}

struct Gate {
    password: Entity<InputState>,
    opening: bool,
    error: Option<SharedString>,
    _enter: Subscription,
}

impl MqLens {
    pub fn new(folder: ConfigFolder, window: &mut Window, cx: &mut Context<Self>) -> Self {
        theme::follow("", window, cx);
        language::follow("");
        let screen = match folder.status() {
            Ok(VaultStatus::Uninitialized) => Screen::NoVault {
                title: t("No MQLens vault on this computer yet").into(),
                detail: t("Set up MQLens with the current app first. This preview opens the vault that app creates.").into(),
            },
            Ok(_) => Screen::Locked(Gate::new(window, cx)),
            Err(error) => Screen::NoVault {
                title: t("MQLens could not read the vault").into(),
                detail: format!("{} ({error})", folder.path().display()).into(),
            },
        };
        Self {
            folder: Arc::new(folder),
            logo: Arc::new(Image::from_bytes(
                ImageFormat::Png,
                include_bytes!("../../src-tauri/icons/128x128.png").to_vec(),
            )),
            screen,
            // The vault holds the choice, so until it opens the computer decides.
            theme: String::new(),
            _appearance: cx.observe_window_appearance(window, |this, window, cx| {
                theme::follow(&this.theme, window, cx)
            }),
        }
    }

    fn unlock(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Screen::Locked(gate) = &mut self.screen else {
            return;
        };
        let password = gate.password.read(cx).value();
        if gate.opening || password.is_empty() {
            return;
        }
        gate.opening = true;
        gate.error = None;
        cx.notify();

        let folder = self.folder.clone();
        let opened = cx.background_spawn(async move {
            let vault = folder.unlock(&password)?;
            Ok::<_, String>((vault.profiles()?, vault.server_accounts(), vault.settings()))
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = opened.await;
            this.update_in(cx, |this, window, cx| {
                match opened {
                    Ok((profiles, servers, settings)) => {
                        // Unreadable settings are the assistant's to tell.
                        if let Ok(settings) = &settings {
                            this.theme = settings.appearance.mode.clone();
                            theme::follow(&this.theme, window, cx);
                            language::follow(&settings.locale);
                        }
                        assistant::init(settings, cx);
                        this.screen = Screen::Unlocked(
                            cx.new(|cx| Workspace::new(profiles, servers, window, cx)),
                        );
                    }
                    Err(error) => {
                        if let Screen::Locked(gate) = &mut this.screen {
                            gate.refuse(error, window, cx);
                        }
                    }
                }
                cx.notify();
            })
            // The window was closed while the vault was opening.
            .ok();
        })
        .detach();
    }

    fn panel(&self, cx: &App) -> gpui_kit::Div {
        v_flex()
            .w(px(400.))
            .p(px(36.))
            .gap(px(22.))
            .rounded(px(12.))
            .bg(cx.theme().group_box)
            .child(img(self.logo.clone()).size(px(44.)))
    }

    fn render_no_vault(&self, title: &SharedString, detail: &SharedString, cx: &App) -> AnyElement {
        self.panel(cx)
            .id("no-vault")
            .role(Role::Group)
            .aria_label(title.clone())
            .test_support()
            .child(heading(title.clone(), detail.clone(), cx))
            .into_any_element()
    }

    fn render_gate(&self, gate: &Gate, cx: &Context<Self>) -> AnyElement {
        self.panel(cx)
            .child(heading(
                t("Unlock MQLens").into(),
                t("Your connections are encrypted on this computer.").into(),
                cx,
            ))
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child(t("Master password")),
                    )
                    .child(
                        Input::new(&gate.password)
                            .id("master-password")
                            .aria_label(t("Master password"))
                            .mask_toggle()
                            .disabled(gate.opening)
                            .large(),
                    )
                    .children(gate.error.clone().map(|error| {
                        div()
                            .id("unlock-error")
                            .role(Role::Alert)
                            .aria_label(error.clone())
                            .test_support()
                            .text_color(danger_text(cx))
                            .child(error)
                    })),
            )
            .child(
                Button::new("unlock")
                    .primary()
                    .large()
                    .w_full()
                    .h(px(36.))
                    .label(if gate.opening {
                        t("Opening the vault")
                    } else {
                        t("Unlock")
                    })
                    .loading(gate.opening)
                    .on_click(cx.listener(|this, _, window, cx| this.unlock(window, cx))),
            )
            .into_any_element()
    }
}

impl Gate {
    fn new(window: &mut Window, cx: &mut Context<MqLens>) -> Self {
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        password.update(cx, |input, cx| input.focus(window, cx));
        let enter = cx.subscribe_in(&password, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.unlock(window, cx);
            }
        });
        Self {
            password,
            opening: false,
            error: None,
            _enter: enter,
        }
    }

    fn refuse(&mut self, error: String, window: &mut Window, cx: &mut Context<MqLens>) {
        self.opening = false;
        self.error = Some(if error == "incorrect master password" {
            t("That password did not open the vault.").into()
        } else {
            tf(
                "MQLens could not open the vault: {error}",
                &[("error", &error)],
            )
            .into()
        });
        self.password.update(cx, |input, cx| {
            input.set_value("", window, cx);
            input.focus(window, cx);
        });
    }
}

fn heading(title: SharedString, detail: SharedString, cx: &App) -> impl IntoElement {
    v_flex()
        .gap(px(6.))
        .child(
            div()
                .text_size(px(26.))
                .line_height(px(32.))
                .font_weight(FontWeight::SEMIBOLD)
                .child(title),
        )
        .child(div().text_color(cx.theme().muted_foreground).child(detail))
}

impl Render for MqLens {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (content, status) = match &self.screen {
            Screen::NoVault { title, detail } => {
                (self.render_no_vault(title, detail, cx), t("No vault"))
            }
            Screen::Locked(gate) => (self.render_gate(gate, cx), t("Vault locked")),
            Screen::Unlocked(workspace) => {
                (workspace.clone().into_any_element(), t("Vault unlocked"))
            }
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(
                TitleBar::new()
                    .child(div().font_weight(FontWeight::MEDIUM).child("MQLens"))
                    // Linux closes the window here without asking anyone.
                    .on_close_window(cx.listener(|this, _, window, cx| {
                        let may_close = match &this.screen {
                            Screen::Unlocked(workspace) => {
                                workspace.update(cx, |this, cx| this.may_close(window, cx))
                            }
                            _ => true,
                        };
                        if may_close {
                            window.remove_window();
                        }
                    })),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .justify_center()
                    .px(px(8.))
                    .child(content),
            )
            .child(
                h_flex()
                    .h(px(28.))
                    .px(px(14.))
                    .justify_between()
                    .text_size(px(11.5))
                    .text_color(cx.theme().muted_foreground)
                    .child(
                        div()
                            .id("status")
                            .role(Role::Status)
                            .aria_label(status)
                            .test_support()
                            .child(status),
                    )
                    .child(t("MQLens 1.5 preview")),
            )
    }
}
