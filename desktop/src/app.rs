//! The main window: the vault gate, then the saved connections.

use crate::theme::danger_text;
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _, TitleBar,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, Image, ImageFormat, IntoElement, Role,
    SharedString, Subscription, Window, div, img, px, rgb,
};
use mqlens_core::profiles::{ConnectionMode, ConnectionProfile, VaultStatus};
use mqlens_core::store::ConfigFolder;
use mqlens_core::summary::summarize;
use std::sync::Arc;

pub struct MqLens {
    folder: Arc<ConfigFolder>,
    logo: Arc<Image>,
    screen: Screen,
}

enum Screen {
    /// There is no vault, or its file cannot be read.
    NoVault {
        title: SharedString,
        detail: SharedString,
    },
    Locked(Gate),
    Connections(Vec<Row>),
}

struct Gate {
    password: Entity<InputState>,
    opening: bool,
    error: Option<SharedString>,
    _enter: Subscription,
}

/// What the list shows. The profile itself, with its credentials, is dropped.
struct Row {
    name: SharedString,
    hosts: SharedString,
    topology: SharedString,
    sign_in: SharedString,
    safeguard: Option<SharedString>,
    color: Hsla,
}

impl Row {
    fn new(profile: &ConnectionProfile) -> Self {
        let summary = summarize(profile);
        Self {
            name: profile.name.clone().into(),
            hosts: summary.hosts.into(),
            topology: summary.topology.into(),
            sign_in: summary.sign_in.into(),
            safeguard: match profile.connection_mode {
                ConnectionMode::Normal => None,
                ConnectionMode::ConfirmDestructive => Some("Confirm destructive".into()),
                ConnectionMode::ReadOnly => Some("Read-only".into()),
            },
            color: profile
                .color_tag
                .as_deref()
                .and_then(parse_color)
                .unwrap_or(rgb(0x45C3DD).into()),
        }
    }

    /// The row as a screen reader says it.
    fn label(&self) -> SharedString {
        let mut parts = vec![&self.name, &self.hosts, &self.topology, &self.sign_in];
        parts.extend(&self.safeguard);
        parts.retain(|part| !part.is_empty());
        parts
            .iter()
            .map(|part| part.as_ref())
            .collect::<Vec<&str>>()
            .join(", ")
            .into()
    }
}

fn parse_color(hex: &str) -> Option<Hsla> {
    let digits = hex.strip_prefix('#').filter(|digits| digits.len() == 6)?;
    u32::from_str_radix(digits, 16)
        .ok()
        .map(|value| rgb(value).into())
}

impl MqLens {
    pub fn new(folder: ConfigFolder, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let screen = match folder.status() {
            Ok(VaultStatus::Uninitialized) => Screen::NoVault {
                title: "No MQLens vault on this computer yet".into(),
                detail: "Set up MQLens with the current app first. This preview opens the vault that app creates.".into(),
            },
            Ok(_) => Screen::Locked(Gate::new(window, cx)),
            Err(error) => Screen::NoVault {
                title: "MQLens could not read the vault".into(),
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
            let profiles = folder.unlock(&password)?.profiles()?;
            Ok::<_, String>(profiles.iter().map(Row::new).collect())
        });
        cx.spawn_in(window, async move |this, cx| {
            let opened = opened.await;
            this.update_in(cx, |this, window, cx| {
                match opened {
                    Ok(rows) => this.screen = Screen::Connections(rows),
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
                "Unlock MQLens".into(),
                "Your connections are encrypted on this computer.".into(),
                cx,
            ))
            .child(
                v_flex()
                    .gap(px(6.))
                    .child(
                        div()
                            .font_weight(FontWeight::MEDIUM)
                            .child("Master password"),
                    )
                    .child(
                        Input::new(&gate.password)
                            .id("master-password")
                            .aria_label("Master password")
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
                            .text_color(danger_text())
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
                        "Opening the vault"
                    } else {
                        "Unlock"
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
            "That password did not open the vault.".into()
        } else {
            format!("MQLens could not open the vault: {error}").into()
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

fn render_connections(rows: &[Row], cx: &App) -> AnyElement {
    let muted = cx.theme().muted_foreground;
    v_flex()
        .size_full()
        .rounded(px(12.))
        .bg(cx.theme().group_box)
        .child(
            h_flex()
                .h(px(52.))
                .px(px(16.))
                .gap(px(10.))
                .border_b_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_size(px(17.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child("Connections"),
                )
                .child(div().text_color(muted).child(rows.len().to_string())),
        )
        .child(
            v_flex()
                .id("connections")
                .role(Role::List)
                .aria_label("Connections")
                .test_support()
                .flex_1()
                .min_h_0()
                .overflow_y_scroll()
                .p(px(8.))
                .children(
                    rows.iter()
                        .enumerate()
                        .map(|(ix, row)| render_row(ix, row, cx)),
                )
                .when(rows.is_empty(), |list| {
                    list.child(
                        div()
                            .p(px(16.))
                            .text_color(muted)
                            .child("No saved connections yet."),
                    )
                }),
        )
        .into_any_element()
}

fn render_row(ix: usize, row: &Row, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    h_flex()
        .id(("connection", ix))
        .role(Role::ListItem)
        .aria_label(row.label())
        .test_support()
        .h(px(54.))
        .flex_none()
        .px(px(10.))
        .gap(px(12.))
        .rounded(px(8.))
        .hover(|style| style.bg(theme.list_hover))
        .child(
            h_flex()
                .size(px(30.))
                .flex_none()
                .justify_center()
                .rounded(px(8.))
                .bg(row.color.opacity(0.16))
                .text_color(row.color)
                .child(Icon::new(IconName::Server).with_size(px(15.))),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w_0()
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(row.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child(row.hosts.clone()),
                ),
        )
        .child(div().w(px(200.)).truncate().child(row.topology.clone()))
        .child(
            div()
                .w(px(140.))
                .truncate()
                .text_color(theme.muted_foreground)
                .child(row.sign_in.clone()),
        )
        .child(
            div()
                .w(px(160.))
                .children(row.safeguard.clone().map(|safeguard| {
                    h_flex()
                        .gap(px(6.))
                        .child(Icon::new(IconName::ShieldCheck).with_size(px(13.)))
                        .child(safeguard)
                })),
        )
}

impl Render for MqLens {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (content, status) = match &self.screen {
            Screen::NoVault { title, detail } => {
                (self.render_no_vault(title, detail, cx), "No vault")
            }
            Screen::Locked(gate) => (self.render_gate(gate, cx), "Vault locked"),
            Screen::Connections(rows) => (render_connections(rows, cx), "Vault unlocked"),
        };
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(TitleBar::new().child(div().font_weight(FontWeight::MEDIUM).child("MQLens")))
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
                    .child(status)
                    .child("MQLens 1.5 preview, read-only"),
            )
    }
}
