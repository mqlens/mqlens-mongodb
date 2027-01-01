//! The MQLens Servers added in today's app: signing in to one, and what it
//! shares. The sign-in is this app's own, and gone when it closes.

use crate::engine;
use crate::language::{t, tf};
use crate::theme::danger_text;
use crate::workspace::{Row, alert, cells, open_page};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Icon, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariants as _},
    dialog::DialogId,
    h_flex,
    input::{Input, InputEvent, InputState},
    spinner::Spinner,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, IntoElement, Role, SharedString,
    Subscription, Task, Window, div, px,
};
use mqlens_core::connect::Connection;
use mqlens_core::oidc::{BrowserOpener, OidcError};
use mqlens_core::server::accounts::{AuthMethod, ServerAccount};
use mqlens_core::server::signed_in::{SharedConnection, SignedIn, providers};
use std::collections::HashMap;
use std::sync::Arc;
use tokio::sync::mpsc::unbounded_channel;

pub struct ServerView {
    ix: usize,
    account: ServerAccount,
    signed_in: Option<Arc<SignedIn>>,
    /// Whether who signed in may manage the server.
    manages: bool,
    shared: Shared,
    /// By the id of the connection.
    links: HashMap<String, Link>,
    /// How it ended, when nobody here ended it.
    error: Option<SharedString>,
    _signing_in: Option<Subscription>,
    _quitting: Subscription,
}

#[derive(Clone)]
pub enum ServerEvent {
    Opened(SharedConnection, Arc<Connection>),
    /// By its id, also when the server took it away.
    Closed(String),
    /// The server is to be managed.
    Manage(Arc<SignedIn>, SharedString),
}

impl EventEmitter<ServerEvent> for ServerView {}

/// A shared connection that is not just closed.
enum Link {
    Failed(SharedString),
    Opening(#[allow(dead_code)] Task<()>),
    Open,
}

enum Shared {
    Busy(#[allow(dead_code)] Task<()>),
    Ready(Vec<SharedConnection>),
    Failed,
}

fn host(account: &ServerAccount) -> &str {
    let url = account.url.as_str();
    url.split_once("://").map_or(url, |(_, host)| host)
}

/// What the account may do with a connection, in words.
fn may(allows: &[String]) -> SharedString {
    let words = [
        ("read", t("read")),
        ("write", t("write")),
        ("ddl", t("change collections")),
        ("admin", t("administer")),
    ];
    let words: Vec<_> = words
        .iter()
        .filter(|(class, _)| allows.iter().any(|allowed| allowed == class))
        .map(|(_, word)| *word)
        .collect();
    match words.as_slice() {
        [] => t("Nothing").into(),
        [_, _, _, _] => t("Do everything").into(),
        [first @ .., last] => {
            let text = match first {
                [] => tf("Only {what}", &[("what", last)]),
                _ => tf(
                    "{first} and {last}",
                    &[("first", &first.join(t(", "))), ("last", last)],
                ),
            };
            let mut rest = text.chars();
            let first = rest.next().map(|first| first.to_uppercase().to_string());
            (first.unwrap_or_default() + rest.as_str()).into()
        }
    }
}

impl ServerView {
    pub fn new(ix: usize, account: ServerAccount, cx: &mut Context<Self>) -> Self {
        // Nothing keeps the session, so the server need not either.
        let quitting = cx.on_app_quit(|this, _| {
            let ended = this.end();
            async move {
                if let Some(ended) = ended {
                    let _ = ended.await;
                }
            }
        });
        Self {
            ix,
            account,
            signed_in: None,
            manages: false,
            shared: Shared::Failed,
            links: HashMap::new(),
            error: None,
            _signing_in: None,
            _quitting: quitting,
        }
    }

    fn sign_in(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let view = SignInView::open(self.account.clone(), window, cx);
        self._signing_in = Some(cx.subscribe(&view, |this, _, event: &SignedInTo, cx| {
            this.signed_in = Some(event.0.clone());
            this.read(cx);
        }));
    }

    fn end(&mut self) -> Option<impl Future<Output = Result<bool, String>> + use<>> {
        let session = self.signed_in.take()?;
        Some(engine::run(async move { session.sign_out().await }))
    }

    fn sign_out(&mut self, cx: &mut Context<Self>) {
        self.shared = Shared::Failed;
        self.error = None;
        self.close(|_| true, cx);
        if let Some(ended) = self.end() {
            cx.spawn(async move |this, cx| {
                if !ended.await.unwrap_or(false) {
                    this.update(cx, |this, cx| {
                        let error = "You are signed out here. The server did not answer, so it \
                                     ends the session later on its own.";
                        this.error = Some(error.into());
                        cx.notify();
                    })
                    .ok();
                }
            })
            .detach();
        }
        cx.notify();
    }

    /// Closes those that `goes`, or stops opening them.
    fn close(&mut self, goes: impl Fn(&str) -> bool, cx: &mut Context<Self>) {
        for (id, link) in self.links.extract_if(|id, _| goes(id)) {
            if matches!(link, Link::Open) {
                cx.emit(ServerEvent::Closed(id));
            }
        }
        cx.notify();
    }

    /// Connects, stops connecting, or disconnects.
    fn toggle(&mut self, shared: SharedConnection, cx: &mut Context<Self>) {
        if let Some(Link::Opening(_) | Link::Open) = self.links.get(&shared.id) {
            return self.close(|id| id == shared.id, cx);
        }
        let Some(session) = self.signed_in.clone() else {
            return;
        };
        let id = shared.id.clone();
        let asked = shared.clone();
        let opened = engine::run(async move { session.open(&asked).await });
        let opening = cx.spawn(async move |this, cx| {
            let opened = opened.await;
            this.update(cx, |this, cx| {
                let link = match opened {
                    Ok(connection) => {
                        let connection = Arc::new(connection);
                        cx.emit(ServerEvent::Opened(shared.clone(), connection));
                        Link::Open
                    }
                    Err(error) => Link::Failed(error.into()),
                };
                this.links.insert(shared.id, link);
                cx.notify();
            })
            .ok();
        });
        self.links.insert(id, Link::Opening(opening));
        cx.notify();
    }

    /// Lists what the server shares.
    pub fn read(&mut self, cx: &mut Context<Self>) {
        let Some(session) = self.signed_in.clone() else {
            return;
        };
        self.error = None;
        let listed = engine::run(async move {
            let manages = session.manages().await;
            Ok((session.connections().await?, manages))
        });
        self.shared = Shared::Busy(cx.spawn(async move |this, cx| {
            let listed = listed.await;
            this.update(cx, |this, cx| {
                this.shared = match listed {
                    Ok((shared, manages)) => {
                        this.manages = manages;
                        this.close(|id| shared.iter().all(|shared| shared.id != id), cx);
                        Shared::Ready(shared)
                    }
                    Err(error) => {
                        this.error = Some(error.into());
                        if this
                            .signed_in
                            .take_if(|session| session.is_ended())
                            .is_some()
                        {
                            this.close(|_| true, cx);
                        }
                        Shared::Failed
                    }
                };
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn render_shared(&self, cx: &Context<Self>) -> AnyElement {
        let note = |text: &'static str| {
            h_flex()
                .id(("server-note", self.ix))
                .role(Role::Status)
                .aria_label(text)
                .test_support()
                .px(px(10.))
                .pb(px(10.))
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element()
        };
        match &self.shared {
            _ if self.signed_in.is_none() => note(t(
                "Sign in to see the connections your team shares with you.",
            )),
            Shared::Busy(_) => note(t("Loading")),
            Shared::Failed => div().into_any_element(),
            Shared::Ready(shared) if shared.is_empty() => {
                note(t("Nobody has shared a connection with you yet."))
            }
            Shared::Ready(shared) => v_flex()
                .children(shared.iter().map(|shared| self.render_row(shared, cx)))
                .into_any_element(),
        }
    }

    fn render_row(
        &self,
        shared: &SharedConnection,
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let row = Row::shared(shared, may(&shared.allows));
        let named = |what| SharedString::from(format!("{what}/{}/{}", self.ix, shared.id));
        let link = self.links.get(&shared.id);
        let name = &[("name", shared.name.as_str())];
        let (action, label) = match link {
            None | Some(Link::Failed(_)) => (t("Connect"), tf("Connect to {name}", name)),
            Some(Link::Opening(_)) => (t("Cancel"), tf("Cancel connecting to {name}", name)),
            Some(Link::Open) => (t("Disconnect"), tf("Disconnect from {name}", name)),
        };
        let error = match link {
            Some(Link::Failed(error)) => Some(alert(named("shared-error"), error)),
            _ => None,
        };
        let one = shared.clone();
        div()
            .id(named("shared"))
            .role(Role::ListItem)
            .aria_label(row.label())
            .test_support()
            .flex_none()
            .px(px(10.))
            .rounded(px(8.))
            .hover(|style| style.bg(cx.theme().list_hover))
            .child(
                // As wide as in a saved one, which can be tested too.
                cells(&row, cx)
                    .child(div().w(px(64.)))
                    .child(
                        div()
                            .w(px(14.))
                            .when(matches!(link, Some(Link::Opening(_))), |slot| {
                                slot.child(Spinner::new().small())
                            }),
                    )
                    .child(
                        Button::new(named("connect-shared"))
                            .outline()
                            .small()
                            .w(px(96.))
                            .label(action)
                            .accessibility_label(label)
                            .on_click(cx.listener(move |this, _, _, cx| {
                                this.toggle(one.clone(), cx);
                            })),
                    ),
            )
            .children(error.map(|error| div().pl(px(42.)).pb(px(10.)).child(error)))
    }
}

impl Render for ServerView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ix = self.ix;
        let muted = cx.theme().muted_foreground;
        let who: SharedString = match &self.signed_in {
            Some(session) => tf("signed in as {email}", &[("email", session.email())]).into(),
            None => t("not signed in").into(),
        };
        let host = host(&self.account).to_string();
        let label = format!("{}, {host}, {who}", self.account.name);
        let name = &self.account.name;
        let button = |id: &'static str, text: &'static str, label: String| {
            Button::new((id, ix))
                .small()
                .label(text)
                .accessibility_label(label)
        };
        let buttons = match &self.signed_in {
            None => vec![
                button(
                    "server-sign-in",
                    t("Sign in"),
                    tf("Sign in to {name}", &[("name", name)]),
                )
                .outline()
                .on_click(cx.listener(|this, _, window, cx| this.sign_in(window, cx))),
            ],
            Some(session) => [
                self.manages.then(|| {
                    let (session, name) = (session.clone(), SharedString::from(name.clone()));
                    button(
                        "server-manage",
                        t("Manage"),
                        tf("Manage {name}", &[("name", &name)]),
                    )
                    .outline()
                    .on_click(cx.listener(move |_, _, _, cx| {
                        cx.emit(ServerEvent::Manage(session.clone(), name.clone()))
                    }))
                }),
                Some(
                    button(
                        "server-again",
                        t("Read again"),
                        tf("Read again what {name} shares", &[("name", name)]),
                    )
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.read(cx))),
                ),
                Some(
                    button(
                        "server-sign-out",
                        t("Sign out"),
                        tf("Sign out of {name}", &[("name", name)]),
                    )
                    .ghost()
                    .on_click(cx.listener(|this, _, _, cx| this.sign_out(cx))),
                ),
            ]
            .into_iter()
            .flatten()
            .collect(),
        };
        v_flex()
            .id(("server", ix))
            .role(Role::Group)
            .aria_label(label)
            .test_support()
            .flex_none()
            .pt(px(8.))
            .child(
                h_flex()
                    .h(px(40.))
                    .px(px(10.))
                    .gap(px(8.))
                    .child(
                        Icon::new(IconName::Building2)
                            .with_size(px(15.))
                            .text_color(muted),
                    )
                    .child(
                        div()
                            .truncate()
                            .font_weight(FontWeight::SEMIBOLD)
                            .child(name.clone()),
                    )
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(muted)
                            .child(format!("{host}, {who}")),
                    )
                    .children(buttons),
            )
            .children(self.error.as_ref().map(|error| {
                let error = alert(("server-error", ix), error);
                div().px(px(10.)).pb(px(10.)).child(error)
            }))
            .child(self.render_shared(cx))
    }
}

struct SignedInTo(Arc<SignedIn>);

struct SignInView {
    account: ServerAccount,
    password: Entity<InputState>,
    /// Those of the server, by id and name, for an account that uses them.
    providers: Option<Vec<(String, SharedString)>>,
    working: Option<Task<()>>,
    /// The sign-in page the browser was sent to.
    page: Option<SharedString>,
    error: Option<SharedString>,
    dialog: Option<DialogId>,
    _typing: Subscription,
}

impl EventEmitter<SignedInTo> for SignInView {}

impl SignInView {
    fn open(account: ServerAccount, window: &mut Window, cx: &mut App) -> Entity<Self> {
        let title = SharedString::from(tf("Sign in to {name}", &[("name", &account.name)]));
        let view = cx.new(|cx| Self::new(account, window, cx));
        let shown = view.clone();
        let dialog = window.open_dialog(cx, move |dialog, _, _| {
            dialog
                .title(title.clone())
                .w(px(440.))
                .overlay_closable(false)
                // Enter would close it with nothing done.
                .on_ok(|_, _, _| false)
                .child(shown.clone())
        });
        view.update(cx, |this, cx| {
            this.dialog = Some(dialog);
            match this.account.auth {
                AuthMethod::Password => this
                    .password
                    .update(cx, |input, cx| input.focus(window, cx)),
                AuthMethod::Oidc => this.find_providers(window, cx),
            }
        });
        view
    }

    fn new(account: ServerAccount, window: &mut Window, cx: &mut Context<Self>) -> Self {
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let typing = cx.subscribe_in(&password, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                this.submit(window, cx);
            }
            // The button waits for a password.
            cx.notify();
        });
        Self {
            account,
            password,
            providers: None,
            working: None,
            page: None,
            error: None,
            dialog: None,
            _typing: typing,
        }
    }

    fn find_providers(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.account.clone();
        let found = async move { providers(&account).await };
        self.work(found, window, cx, |this, found, _, _| {
            let found = found.into_iter();
            this.providers = Some(found.map(|found| (found.id, found.name.into())).collect());
        });
    }

    fn submit(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let password = self.password.read(cx).value();
        if self.working.is_some() || password.is_empty() {
            return;
        }
        let account = self.account.clone();
        let signed_in = async move { SignedIn::with_password(&account, &password).await };
        self.work(signed_in, window, cx, Self::done);
    }

    fn continue_with(&mut self, provider: String, window: &mut Window, cx: &mut Context<Self>) {
        let account = self.account.clone();
        let (ask, mut asked) = unbounded_channel::<String>();
        let browser: BrowserOpener = Arc::new(move |page: &str| {
            ask.send(page.to_string())
                .map_err(|_| OidcError::BrowserLaunchFailed)
        });
        let signed_in = async move { SignedIn::with_browser(&account, &provider, &browser).await };
        self.work(signed_in, window, cx, Self::done);
        cx.spawn(async move |this, cx| {
            // It ends with the sign-in, which holds the other half.
            while let Some(page) = asked.recv().await {
                this.update(cx, |this, cx| {
                    open_page(&page, cx);
                    this.page = Some(page.into());
                    cx.notify();
                })
                .ok();
            }
        })
        .detach();
    }

    fn done(this: &mut Self, signed_in: SignedIn, window: &mut Window, cx: &mut Context<Self>) {
        cx.emit(SignedInTo(Arc::new(signed_in)));
        this.close(window, cx);
    }

    fn work<T: Send + 'static>(
        &mut self,
        work: impl Future<Output = Result<T, String>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: fn(&mut Self, T, &mut Window, &mut Context<Self>),
    ) {
        self.error = None;
        let work = engine::run(work);
        self.working = Some(cx.spawn_in(window, async move |this, cx| {
            let result = work.await;
            this.update_in(cx, |this, window, cx| {
                this.working = None;
                this.page = None;
                match result {
                    Ok(done) => then(this, done, window, cx),
                    Err(error) => {
                        this.error = Some(error.into());
                        this.password.update(cx, |input, cx| {
                            input.set_value("", window, cx);
                            input.focus(window, cx);
                        });
                    }
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    /// Stops the sign-in under way, or closes the dialog.
    fn cancel(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.page.take().is_some() {
            self.working = None;
            cx.notify();
        } else {
            self.close(window, cx);
        }
    }

    fn close(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.working = None;
        if let Some(dialog) = self.dialog {
            window.close_dialog_by_id(dialog, cx);
        }
    }

    fn render_password(&self, cx: &Context<Self>) -> AnyElement {
        let working = self.working.is_some();
        let empty = self.password.read(cx).value().is_empty();
        v_flex()
            .gap(px(6.))
            .child(tf("Password of {email}", &[("email", &self.account.email)]))
            .child(
                Input::new(&self.password)
                    .id("server-password")
                    .aria_label(t("Password"))
                    .mask_toggle()
                    .disabled(working),
            )
            .child(
                Button::new("submit-sign-in")
                    .primary()
                    .mt(px(8.))
                    .w_full()
                    .label(t("Sign in"))
                    .loading(working)
                    .disabled(working || empty)
                    .on_click(cx.listener(|this, _, window, cx| this.submit(window, cx))),
            )
            .child(
                div()
                    .text_color(cx.theme().muted_foreground)
                    .child(t("MQLens never stores this password.")),
            )
            .into_any_element()
    }

    fn render_browser(&self, cx: &Context<Self>) -> AnyElement {
        if let Some(page) = self.page.clone() {
            let text = t("Finish signing in in your browser.");
            return h_flex()
                .gap(px(10.))
                .child(Spinner::new().small())
                .child(
                    div()
                        .id("browser-sign-in")
                        .role(Role::Status)
                        .aria_label(text)
                        .test_support()
                        .flex_1()
                        .min_w_0()
                        .child(text),
                )
                .child(
                    Button::new("browser-again")
                        .link()
                        .small()
                        .label(t("Open browser again"))
                        .on_click(move |_, _, cx| open_page(&page, cx)),
                )
                .into_any_element();
        }
        let Some(providers) = &self.providers else {
            return match self.working {
                Some(_) => Spinner::new().small().into_any_element(),
                None => div().into_any_element(),
            };
        };
        v_flex()
            .gap(px(8.))
            .when(providers.is_empty(), |list| {
                let none = t("This server offers no way to sign in through the browser.");
                list.child(div().text_color(danger_text(cx)).child(none))
            })
            .children(providers.iter().enumerate().map(|(ix, (id, name))| {
                let id = id.clone();
                Button::new(("continue-with", ix))
                    .outline()
                    .w_full()
                    .icon(IconName::ExternalLink)
                    .label(tf("Continue with {name}", &[("name", name)]))
                    .disabled(self.working.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.continue_with(id.clone(), window, cx)
                    }))
            }))
            .into_any_element()
    }
}

impl Render for SignInView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        v_flex()
            .gap(px(14.))
            .child(
                div()
                    .font_family(cx.theme().mono_font_family.clone())
                    .text_size(px(12.5))
                    .text_color(cx.theme().muted_foreground)
                    .child(self.account.url.clone()),
            )
            .child(match self.account.auth {
                AuthMethod::Password => self.render_password(cx),
                AuthMethod::Oidc => self.render_browser(cx),
            })
            .children(
                self.error
                    .as_ref()
                    .map(|error| alert("sign-in-error", error)),
            )
            .child(
                h_flex().justify_end().child(
                    Button::new("cancel-sign-in")
                        .ghost()
                        .label(t("Cancel"))
                        .on_click(cx.listener(|this, _, window, cx| this.cancel(window, cx))),
                ),
            )
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::language;

    #[test]
    fn what_an_account_may_do_is_said_in_each_language() {
        let may = |allows: &[&str]| {
            let allows: Vec<_> = allows.iter().map(|class| class.to_string()).collect();
            may(&allows).to_string()
        };
        assert_eq!(may(&["read", "write"]), "Read and write");
        language::follow("de");
        assert_eq!(may(&["read"]), "Nur lesen");
        assert_eq!(may(&["read", "write"]), "Lesen und schreiben");
        language::follow("zh-Hans");
        assert_eq!(may(&["read", "write"]), "读取和写入");
    }
}
