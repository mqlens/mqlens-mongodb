//! Exporting saved connections, to share them or to move them.

use crate::engine;
use crate::highlight;
use crate::language::{t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Editor, EditorState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, ClipboardItem, Context, Entity, EventEmitter, IntoElement, Role, SharedString,
    Task, Window, div, px, relative,
};
use mqlens_core::profiles::ConnectionProfile;
use mqlens_core::share::{Share, all, one, resolve_srv_seed_list, save};
use std::collections::{BTreeSet, HashMap};
use std::sync::Arc;

pub struct Closed;

pub struct ShareView {
    profiles: Vec<Arc<ConnectionProfile>>,
    picked: BTreeSet<usize>,
    share: Share,
    /// Whether to list the hosts of names that need DNS.
    hosts: bool,
    /// What DNS says about such a connection, or nothing yet.
    found: HashMap<usize, Option<Result<String, String>>>,
    preview: Entity<EditorState>,
    /// What to copy or save, or why there is nothing.
    text: Result<String, SharedString>,
    /// Where it was saved.
    saved: Option<SharedString>,
    error: Option<SharedString>,
    saving: Option<Task<()>>,
}

impl EventEmitter<Closed> for ShareView {}

impl ShareView {
    pub fn new(
        profiles: Vec<Arc<ConnectionProfile>>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let preview = cx.new(|cx| {
            let mut preview = EditorState::new(window, cx).soft_wrap(true);
            preview.set_highlighter_factory(highlight::factory(), cx);
            preview
        });
        let mut this = Self {
            picked: (0..profiles.len()).collect(),
            profiles,
            share: Share {
                passwords: false,
                settings: true,
            },
            hosts: false,
            found: HashMap::new(),
            preview,
            text: Ok(String::new()),
            saved: None,
            error: None,
            saving: None,
        };
        this.refresh(window, cx);
        this
    }

    fn needs_dns(&self, ix: usize) -> bool {
        let uri = self.profiles[ix].uri.trim().to_ascii_lowercase();
        uri.starts_with("mongodb+srv://")
    }

    /// Asks DNS about what is picked and not known yet.
    fn look_up(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let unknown = self.picked.iter().copied();
        let unknown: Vec<_> = unknown
            .filter(|ix| self.needs_dns(*ix) && !self.found.contains_key(ix))
            .collect();
        for ix in unknown {
            self.found.insert(ix, None);
            let uri = self.profiles[ix].uri.trim().to_string();
            let asked = engine::run(async move { resolve_srv_seed_list(&uri).await });
            cx.spawn_in(window, async move |this, cx| {
                let found = asked.await;
                this.update_in(cx, |this, window, cx| {
                    this.found.insert(ix, Some(found));
                    this.refresh(window, cx);
                })
                .ok();
            })
            .detach();
        }
    }

    fn write(&self) -> Result<String, SharedString> {
        let mut chosen = Vec::new();
        for ix in &self.picked {
            let mut profile = (*self.profiles[*ix]).clone();
            if self.hosts && self.needs_dns(*ix) {
                profile.uri = match self.found.get(ix) {
                    Some(Some(Ok(uri))) => uri.clone(),
                    Some(Some(Err(error))) => {
                        return Err(format!("{}: {error}", profile.name).into());
                    }
                    _ => return Ok(String::new()),
                };
            }
            chosen.push(profile);
        }
        let text = match chosen.as_slice() {
            [] => Ok(String::new()),
            [profile] => {
                one(&profile.uri, self.share).map_err(|error| format!("{}: {error}", profile.name))
            }
            _ => all(&chosen, self.share),
        };
        text.map_err(SharedString::from)
    }

    fn refresh(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.saved, self.error) = (None, None);
        if self.hosts {
            self.look_up(window, cx);
        }
        self.text = self.write();
        let text = self.text.clone().unwrap_or_default();
        self.preview
            .update(cx, |preview, cx| preview.set_value(text, window, cx));
        cx.notify();
    }

    /// Whether there is something to copy or save.
    fn is_ready(&self) -> bool {
        self.text.as_ref().is_ok_and(|text| !text.is_empty())
    }

    fn copy(&mut self, cx: &mut Context<Self>) {
        if let Ok(text) = &self.text {
            cx.write_to_clipboard(ClipboardItem::new_string(text.clone()));
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Ok(text) = self.text.clone() else {
            return;
        };
        let home = std::env::home_dir().unwrap_or_default();
        let name = match self.picked.len() {
            1 => "connection.txt",
            _ => "connections.json",
        };
        // The system asks about replacing a file.
        let chosen = cx.prompt_for_new_path(&home, Some(name));
        self.saving = Some(cx.spawn_in(window, async move |this, cx| {
            let path = match chosen.await {
                Ok(Ok(Some(path))) => Ok(path),
                Ok(Err(error)) => Err(error.to_string()),
                // Nothing was chosen.
                _ => return,
            };
            let done = match path {
                Ok(path) => {
                    let name = path.file_name().unwrap_or_default().to_string_lossy();
                    let done = tf("Saved to {name}.", &[("name", &name)]);
                    engine::run(async move { save(&path, &format!("{text}\n")).map(|()| done) })
                        .await
                }
                Err(error) => Err(error),
            };
            this.update(cx, |this, cx| {
                (this.saved, this.error) = match done {
                    Ok(done) => (Some(done.into()), None),
                    Err(error) => (None, Some(error.into())),
                };
                cx.notify();
            })
            .ok();
        }));
    }

    fn status(&self) -> SharedString {
        if let Some(saved) = &self.saved {
            return saved.clone();
        }
        let tunnel = |ix: &usize| {
            let ssh = self.profiles[*ix].ssh.as_ref();
            ssh.is_some_and(|ssh| ssh.enabled)
        };
        match (self.picked.len(), self.share.passwords) {
            (0, _) => t("Choose a connection.").into(),
            (count, _) if !self.is_ready() => {
                let text = match count {
                    1 => t("Asking DNS about its hosts."),
                    _ => t("Asking DNS about their hosts."),
                };
                text.into()
            }
            (1, passwords) => {
                let text = match passwords {
                    true => t("1 connection, with its password."),
                    false => t("1 connection, without its password."),
                };
                match self.picked.iter().any(tunnel) {
                    true => format!("{text} {}", t("Its SSH tunnel is left out.")).into(),
                    false => text.into(),
                }
            }
            (count, true) => tf(
                "{count} connections, with passwords. Whoever has this can use them.",
                &[("count", &count.to_string())],
            )
            .into(),
            (count, false) => tf(
                "{count} connections, without passwords.",
                &[("count", &count.to_string())],
            )
            .into(),
        }
    }

    fn render_form(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let every = self.picked.len() == self.profiles.len();
        let check = |id: &'static str, name: &'static str, on: bool, set: fn(&mut Self, bool)| {
            Checkbox::new(id)
                .label(name)
                .checked(on)
                .on_click(cx.listener(move |this, on: &bool, window, cx| {
                    set(this, *on);
                    this.refresh(window, cx);
                }))
        };
        let rows = self.profiles.iter().enumerate().map(|(ix, profile)| {
            Checkbox::new(("share-pick", ix))
                .label(profile.name.clone())
                .checked(self.picked.contains(&ix))
                .on_click(cx.listener(move |this, on: &bool, window, cx| {
                    match on {
                        true => this.picked.insert(ix),
                        false => this.picked.remove(&ix),
                    };
                    this.refresh(window, cx);
                }))
        });
        let dns = self.picked.iter().any(|ix| self.needs_dns(*ix));
        v_flex()
            .w(px(300.))
            .flex_none()
            .h_full()
            .p(px(16.))
            .gap(px(12.))
            .border_r_1()
            .border_color(cx.theme().border)
            .child(check(
                "share-passwords",
                t("Include passwords"),
                self.share.passwords,
                |this, on| this.share.passwords = on,
            ))
            .child(check(
                "share-settings",
                t("Include connection settings"),
                self.share.settings,
                |this, on| this.share.settings = on,
            ))
            .when(dns || self.hosts, |form| {
                form.child(check(
                    "share-hosts",
                    t("List hosts instead of the DNS name"),
                    self.hosts,
                    |this, on| {
                        this.hosts = on;
                        // It may work the next time.
                        this.found.retain(|_, found| !matches!(found, Some(Err(_))));
                    },
                ))
            })
            .child(
                h_flex()
                    .flex_none()
                    .justify_between()
                    .child(div().text_color(muted).child(tf(
                        "Connections, {picked} of {total}",
                        &[
                            ("picked", &self.picked.len().to_string()),
                            ("total", &self.profiles.len().to_string()),
                        ],
                    )))
                    .child(
                        Button::new("share-all")
                            .link()
                            .small()
                            .label(if every {
                                t("Select none")
                            } else {
                                t("Select all")
                            })
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.picked = match every {
                                    true => BTreeSet::new(),
                                    false => (0..this.profiles.len()).collect(),
                                };
                                this.refresh(window, cx);
                            })),
                    ),
            )
            .child(
                v_flex()
                    .id("share-list")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .gap(px(8.))
                    .children(rows),
            )
    }

    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        let error = self.error.as_ref().or(self.text.as_ref().err());
        if let Some(error) = error {
            return alert("share-error", error).into_any_element();
        }
        let text = self.status();
        div()
            .id("share-status")
            .role(Role::Status)
            .aria_label(text.clone())
            .test_support()
            .text_color(match self.share.passwords && self.saved.is_none() {
                true => cx.theme().warning,
                false => cx.theme().muted_foreground,
            })
            .child(text)
            .into_any_element()
    }
}

impl Render for ShareView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .child(
                        Button::new("close-share")
                            .ghost()
                            .small()
                            .icon(IconName::ArrowLeft)
                            .accessibility_label(t("Back"))
                            .tooltip(t("Back"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
                    )
                    .child(title(t("Export connections"))),
            )
            .child(
                h_flex()
                    .flex_1()
                    .min_h_0()
                    .items_start()
                    .child(self.render_form(cx))
                    .child(
                        div().flex_1().min_w_0().h_full().p(px(8.)).child(
                            Editor::new(&self.preview)
                                .readonly(true)
                                .bordered(false)
                                .aria_label(t("Preview"))
                                .font_family(cx.theme().mono_font_family.clone())
                                .h(relative(1.)),
                        ),
                    ),
            )
            .child(
                h_flex()
                    .min_h(px(52.))
                    .flex_none()
                    .px(px(16.))
                    .py(px(8.))
                    .gap(px(8.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(div().flex_1().min_w_0().child(self.render_status(cx)))
                    .child(
                        Button::new("share-save")
                            .outline()
                            .label(t("Save to a file"))
                            .disabled(!self.is_ready())
                            .on_click(cx.listener(|this, _, window, cx| this.save(window, cx))),
                    )
                    .child(
                        Button::new("share-copy")
                            .primary()
                            .label(t("Copy"))
                            .disabled(!self.is_ready())
                            .on_click(cx.listener(|this, _, _, cx| this.copy(cx))),
                    ),
            )
    }
}
