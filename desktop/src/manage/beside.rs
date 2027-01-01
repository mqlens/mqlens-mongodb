//! What is open beside a list: one person, connection, provider or event, or
//! the form for a new one.

use super::*;
use gpui_kit::component::{
    checkbox::Checkbox,
    input::{Textarea, TextareaState},
    menu::{DropdownMenu as _, PopupMenuItem},
};
use gpui_kit::{ClipboardItem, FontWeight};
use mqlens_core::server::console::{ROLES, Way};
use mqlens_core::server::pb::mqlens::v1::{
    AdminConnection, AuditEvent, ConnectionGrant, OidcConfig, OidcRoleMapping, OidcSettings,
};
use mqlens_core::server::signed_in::KINDS;
use std::collections::BTreeMap;

pub(super) enum What {
    NewPerson,
    Person(AdminUser),
    NewConnection,
    Connection(AdminConnection),
    /// The connection by its id, to begin with.
    Share(String),
    /// There already, or new.
    Provider(Option<OidcConfig>),
    Event(AuditEvent),
}

pub(super) struct Beside {
    what: What,
    /// What is typed, and what is picked, each by its id.
    inputs: BTreeMap<&'static str, Entity<InputState>>,
    picks: BTreeMap<&'static str, String>,
    /// The names of groups, one in a line.
    groups: BTreeMap<&'static str, Entity<TextareaState>>,
    /// All of it as it was at first.
    was: BTreeMap<&'static str, String>,
    note: Option<SharedString>,
    _typing: Vec<Subscription>,
}

/// What a role lets someone do, each also what the ones before it do.
const ABOUT: [&str; 4] = [
    "Browse, query and export",
    "Also edit documents and files",
    "Also structure, users, the shell and this console",
    "Also owners, and the license",
];

/// The groups that get a role are typed here.
const GROUPS: [(&str, &str, &str); 3] = [
    ("provider-admin", "admin", "Groups of admins"),
    ("provider-operator", "operator", "Groups of operators"),
    ("provider-viewer", "viewer", "Groups of viewers"),
];

/// The id of what is typed or picked, and what it is at first.
type Value = (&'static str, String);

/// Who a grant is for, in a word.
pub(super) fn kind_of(principal: &str) -> &'static str {
    match principal {
        "role" => t("Role"),
        "group" => t("Group"),
        _ => t("Person"),
    }
}

/// The groups that get `role`, by the claim that all groups come in.
fn groups<'a>(
    settings: &'a OidcSettings,
    role: &'a str,
) -> impl Iterator<Item = &'a OidcRoleMapping> {
    let mappings = settings.role_mappings.iter();
    mappings.filter(move |one| one.claim.is_empty() && one.role == role)
}

fn yes(on: bool) -> String {
    if on { "yes" } else { "" }.into()
}

impl Beside {
    fn values(&self, cx: &App) -> BTreeMap<&'static str, String> {
        let typed = self.inputs.iter();
        let typed = typed.map(|(id, input)| (*id, input.read(cx).value().to_string()));
        let picked = self.picks.iter().map(|(id, picked)| (*id, picked.clone()));
        let groups = self.groups.iter();
        let groups = groups.map(|(id, input)| (*id, input.read(cx).value().to_string()));
        typed.chain(picked).chain(groups).collect()
    }

    pub(super) fn is_changed(&self, cx: &App) -> bool {
        self.values(cx) != self.was
    }

    fn picked(&self, id: &str) -> &str {
        self.picks.get(id).map_or("", String::as_str)
    }

    /// Whether enough is typed and picked to save it.
    fn is_ready(&self, cx: &App) -> bool {
        let values = self.values(cx);
        let has = |ids: &[&str]| ids.iter().all(|id| !values[id].trim().is_empty());
        match &self.what {
            What::NewPerson if self.picked("person-way").is_empty() => {
                has(&["person-email", "person-password"])
            }
            What::NewPerson => has(&["person-email"]),
            What::NewConnection => has(&["connection-uri", "connection-name"]),
            What::Share(_) => match self.picked("share-with") {
                "user" => has(&["share-person"]),
                "group" => has(&["share-group"]),
                _ => true,
            },
            What::Provider(_) => {
                has(&["provider-issuer", "provider-name", "provider-client"]) && values != self.was
            }
            What::Person(_) => values != self.was,
            What::Connection(_) | What::Event(_) => false,
        }
    }
}

impl ManageView {
    pub(super) fn open(&mut self, what: Option<What>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(what) = what else { return };
        self.done.clear();
        let mut lines: Vec<Value> = Vec::new();
        let (typed, picked): (Vec<Value>, Vec<Value>) = match &what {
            What::NewPerson => (
                vec![
                    ("person-email", String::new()),
                    ("person-password", String::new()),
                ],
                vec![("person-way", String::new()), ("role", "viewer".into())],
            ),
            What::Person(person) => (vec![], vec![("role", role_of(person).into())]),
            What::NewConnection => (
                ["connection-uri", "connection-name", "connection-tags"]
                    .map(|id| (id, String::new()))
                    .into(),
                vec![("connection-kind", KINDS[0].0.into())],
            ),
            What::Share(connection) => (
                vec![("share-group", String::new())],
                vec![
                    ("share-what", connection.clone()),
                    ("share-with", "role".into()),
                    ("share-role", "viewer".into()),
                    ("share-person", String::new()),
                ],
            ),
            What::Provider(before) => {
                let settings = before.as_ref().and_then(|before| before.settings.clone());
                let of = settings.unwrap_or_else(|| OidcSettings {
                    groups_claim: "groups".into(),
                    session_hours: 12,
                    ..Default::default()
                });
                let issuer = before.as_ref().map(|before| before.issuer.clone());
                let typed = vec![
                    ("provider-issuer", issuer.unwrap_or_default()),
                    ("provider-name", of.name.clone()),
                    ("provider-client", of.client_id.clone()),
                    ("provider-secret", String::new()),
                    ("provider-claim", of.groups_claim.clone()),
                    ("provider-scopes", of.scopes.join(" ")),
                    ("provider-hours", of.session_hours.to_string()),
                ];
                lines.extend(GROUPS.map(|(id, role, _)| {
                    // Names may hold any other sign.
                    let names = groups(&of, role).map(|one| one.value.as_str());
                    (id, names.collect::<Vec<_>>().join("\n"))
                }));
                let picked = vec![
                    ("provider-role", of.default_role.clone()),
                    ("provider-jit", yes(of.jit_provisioning)),
                    ("provider-unverified", yes(of.allow_unverified_email)),
                ];
                (typed, picked)
            }
            What::Connection(_) | What::Event(_) => (vec![], vec![]),
        };
        let secret = ["person-password", "connection-uri", "provider-secret"];
        let inputs: BTreeMap<_, _> = typed
            .into_iter()
            .map(|(id, value)| {
                let input = cx.new(|cx| {
                    InputState::new(window, cx)
                        .masked(secret.contains(&id))
                        .default_value(value)
                });
                (id, input)
            })
            .collect();
        let groups: BTreeMap<_, _> = lines
            .into_iter()
            .map(|(id, value)| {
                let input = cx.new(|cx| {
                    let mut input = TextareaState::new(window, cx).default_value(value);
                    input.set_auto_grow(1, 5, cx);
                    input
                });
                (id, input)
            })
            .collect();
        let typed = |this: &mut Self, event: &InputEvent, cx: &mut Context<Self>| {
            // It was about what was typed before.
            if let (InputEvent::Change, Some(beside)) = (event, &mut this.beside) {
                beside.note = None;
            }
            cx.notify();
        };
        let mut _typing = Vec::new();
        for input in inputs.values() {
            _typing.push(cx.subscribe(input, move |this, _, event, cx| typed(this, event, cx)));
        }
        for input in groups.values() {
            _typing.push(cx.subscribe(input, move |this, _, event, cx| typed(this, event, cx)));
        }
        let mut beside = Beside {
            what,
            inputs,
            picks: picked.into_iter().collect(),
            groups,
            was: BTreeMap::new(),
            note: None,
            _typing,
        };
        beside.was = beside.values(cx);
        self.beside = Some(beside);
    }

    fn pick(&mut self, id: &'static str, picked: String, cx: &mut Context<Self>) {
        if let Some(beside) = &mut self.beside {
            beside.picks.insert(id, picked);
            cx.notify();
        }
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let ready = |beside: &&Beside| beside.is_ready(cx);
        let Some(beside) = self.beside.as_ref().filter(ready) else {
            return;
        };
        let mut values = beside.values(cx);
        let mut take = |id: &str| values.remove(id).unwrap_or_default();
        match &beside.what {
            What::NewPerson => {
                let (email, role) = (take("person-email"), take("role"));
                let (password, provider) = (take("person-password"), take("person-way"));
                let did = tf("Added {name}.", &[("name", email.trim())]) + " ";
                let work = |console: Arc<Console>| async move {
                    let way = match provider.as_str() {
                        "" => Way::Password(&password),
                        provider => Way::Provider(provider),
                    };
                    console.add_person(&email, way, &role).await
                };
                self.write(did, work, window, cx);
            }
            What::Person(person) => {
                let (person, role) = (person.clone(), take("role"));
                let email = &person.email;
                let about = match self.is_me(&person) {
                    true => t(
                        "You are signed out everywhere, and sign in again with the new role. Only owners and admins can manage the server.",
                    ),
                    false => {
                        t("They are signed out everywhere, and sign in again with the new role.")
                    }
                };
                let question = tf(
                    "Change the role of {name} to {role}?",
                    &[("name", email), ("role", &known(&role))],
                );
                let words = [question, about.into(), t("Change role").into()];
                self.ask(words, window, cx, move |this, window, cx| {
                    let (person, role) = (person.clone(), role.clone());
                    let did = tf("Changed the role of {name}.", &[("name", &person.email)]) + " ";
                    let work = |console: Arc<Console>| async move {
                        console.set_role(&person, &role).await
                    };
                    this.write(did, work, window, cx);
                });
            }
            What::NewConnection => {
                let (uri, name) = (take("connection-uri"), take("connection-name"));
                let kind = take("connection-kind");
                let tags = take("connection-tags");
                let tags: Vec<String> = tags
                    .split(',')
                    .map(|tag| tag.trim().to_string())
                    .filter(|tag| !tag.is_empty())
                    .collect();
                let did = tf("Added {name}.", &[("name", name.trim())]) + " ";
                let work = |console: Arc<Console>| async move {
                    let added = console.add_connection(&uri, &name, &kind, &tags);
                    added.await.map(drop)
                };
                self.write(did, work, window, cx);
            }
            What::Share(_) => {
                let with = take("share-with");
                let who = match with.as_str() {
                    "user" => take("share-person"),
                    "group" => take("share-group").trim().into(),
                    _ => take("share-role"),
                };
                let grant = ConnectionGrant {
                    connection_id: take("share-what"),
                    principal_type: with,
                    principal_id: who,
                    ..Default::default()
                };
                self.share(grant, true, window, cx);
            }
            What::Provider(before) => {
                let hours = take("provider-hours").trim().parse();
                let Some(session_hours) = hours.ok().filter(|hours| (1..=8760).contains(hours))
                else {
                    let error = t("Type the hours after which people sign in again, such as 12.");
                    self.error = Some(error.into());
                    return cx.notify();
                };
                let old = before.as_ref().and_then(|before| before.settings.clone());
                let old = old.unwrap_or_default();
                // What this form does not show stays.
                let shown = |one: &&OidcRoleMapping| {
                    one.claim.is_empty() && GROUPS.iter().any(|(_, role, _)| one.role == *role)
                };
                let mut role_mappings: Vec<_> = old
                    .role_mappings
                    .iter()
                    .filter(|one| !shown(one))
                    .cloned()
                    .collect();
                for (id, role, _) in GROUPS {
                    let typed = take(id);
                    if beside.was.get(id) == Some(&typed) {
                        role_mappings.extend(groups(&old, role).cloned());
                        continue;
                    }
                    let names = typed.lines().map(str::trim);
                    role_mappings.extend(names.filter(|name| !name.is_empty()).map(|name| {
                        OidcRoleMapping {
                            claim: String::new(),
                            value: name.into(),
                            role: role.into(),
                        }
                    }));
                }
                let settings = OidcSettings {
                    name: take("provider-name").trim().into(),
                    client_id: take("provider-client").trim().into(),
                    scopes: take("provider-scopes")
                        .split_whitespace()
                        .map(String::from)
                        .collect(),
                    groups_claim: take("provider-claim").trim().into(),
                    role_mappings,
                    default_role: take("provider-role"),
                    jit_provisioning: !take("provider-jit").is_empty(),
                    allow_unverified_email: !take("provider-unverified").is_empty(),
                    session_hours,
                };
                let (issuer, secret) = (take("provider-issuer"), take("provider-secret"));
                let id = before.as_ref().map(|before| before.id.clone());
                let did = match id {
                    Some(_) => tf("Saved {name}.", &[("name", &settings.name)]),
                    None => tf("Added {name}.", &[("name", &settings.name)]),
                } + " ";
                let work = |console: Arc<Console>| async move {
                    let Some(id) = id else {
                        return console.add_provider(&issuer, &secret, settings).await;
                    };
                    let secret = Some(secret.as_str()).filter(|secret| !secret.is_empty());
                    console.change_provider(&id, secret, settings).await
                };
                self.write(did, work, window, cx);
            }
            What::Connection(_) | What::Event(_) => {}
        }
    }

    /// Has the server reach what was typed.
    fn try_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(beside) = &self.beside else { return };
        let of_provider = matches!(beside.what, What::Provider(_));
        let id = if of_provider {
            "provider-issuer"
        } else {
            "connection-uri"
        };
        let typed = beside.values(cx).remove(id).unwrap_or_default();
        let work = |console: Arc<Console>| async move {
            let tried = match of_provider {
                true => console.try_issuer(&typed).await,
                false => console.try_connection(&typed).await,
            };
            tried.map_err(|why| format!("{} {why}", t("The server cannot reach it.")))
        };
        self.work(work, window, cx, |this, (), _, _| {
            if let Some(beside) = &mut this.beside {
                beside.note = Some(t("The server can reach it. It tried from there.").into());
            }
        });
    }

    fn set_active(&mut self, active: bool, window: &mut Window, cx: &mut Context<Self>) {
        let Some(What::Person(person)) = self.beside.as_ref().map(|beside| &beside.what) else {
            return;
        };
        let (id, email) = (person.id.clone(), person.email.clone());
        let question = tf("Deactivate {name}?", &[("name", &email)]);
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let name = [("name", &*email)];
            let did = match active {
                true => tf("Reactivated {name}.", &name),
                false => tf("Deactivated {name}.", &name),
            };
            let (id, did) = (id.clone(), did + " ");
            let work = |console: Arc<Console>| async move { console.set_active(&id, active).await };
            this.write(did, work, window, cx);
        };
        if active {
            return run(self, window, cx);
        }
        let about = t(
            "They are signed out everywhere and cannot sign in again. Their seat becomes free. Their role and what is shared with them stay, so you can reactivate them later.",
        );
        let words = [question, about.into(), t("Deactivate").into()];
        self.ask(words, window, cx, run);
    }

    fn remove(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (id, question, about, yes, did) = match self.beside.as_ref().map(|it| &it.what) {
            Some(What::Connection(one)) => (
                one.id.clone(),
                tf("Delete {name}?", &[("name", &one.name)]),
                t(
                    "Nobody can open it through this server any more, and its connection string is gone for good. The databases stay as they are.",
                ),
                t("Delete"),
                tf("Deleted {name}.", &[("name", &one.name)]),
            ),
            Some(What::Provider(Some(one))) => {
                let name = one.settings.as_ref().map_or("", |it| it.name.as_str());
                (
                    one.id.clone(),
                    tf("Remove {name}?", &[("name", name)]),
                    t(
                        "Nobody can sign in through it any more. Who has no password cannot sign in at all.",
                    ),
                    t("Remove"),
                    tf("Removed {name}.", &[("name", name)]),
                )
            }
            _ => return,
        };
        let beside = self.beside.as_ref().map(|it| &it.what);
        let is_connection = matches!(beside, Some(What::Connection(_)));
        let words = [question, about.into(), yes.into()];
        self.ask(words, window, cx, move |this, window, cx| {
            let id = id.clone();
            let work = move |console: Arc<Console>| async move {
                match is_connection {
                    true => console.delete_connection(&id).await,
                    false => console.remove_provider(&id).await,
                }
            };
            this.write(format!("{did} "), work, window, cx);
        });
    }

    fn link(
        &mut self,
        person: &AdminUser,
        (provider, name): (String, String),
        linked: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let (id, email) = (person.id.clone(), person.email.clone());
        let question = tf(
            "Unlink {email} from {name}?",
            &[("email", &email), ("name", &name)],
        );
        let run = move |this: &mut Self, window: &mut Window, cx: &mut Context<Self>| {
            let names = [("email", &*email), ("name", &*name)];
            let did = match linked {
                true => tf("{email} can sign in with {name}.", &names),
                false => tf("{email} can no longer sign in with {name}.", &names),
            } + " ";
            let (id, provider) = (id.clone(), provider.clone());
            let work = move |console: Arc<Console>| async move {
                console.link(&id, &provider, linked).await
            };
            this.write(did, work, window, cx);
        };
        if linked {
            return run(self, window, cx);
        }
        let about = t(
            "They are signed out everywhere, and cannot sign in this way until they are linked again.",
        );
        let words = [question, about.into(), t("Unlink").into()];
        self.ask(words, window, cx, run);
    }

    fn field(
        &self,
        id: &'static str,
        name: &'static str,
        hint: &'static str,
        cx: &Context<Self>,
    ) -> AnyElement {
        let input = self
            .beside
            .as_ref()
            .and_then(|beside| beside.inputs.get(id));
        let secret = ["person-password", "connection-uri", "provider-secret"].contains(&id);
        let is_fixed = id == "provider-issuer"
            && matches!(
                self.beside.as_ref().map(|beside| &beside.what),
                Some(What::Provider(Some(_)))
            );
        v_flex()
            .flex_none()
            .gap(px(6.))
            .child(name)
            .children(input.map(|input| {
                Input::new(input)
                    .id(id)
                    .aria_label(name)
                    .when(secret, |input| input.mask_toggle())
                    .disabled(is_fixed || self.working.is_some())
            }))
            .when(!hint.is_empty(), |this| {
                this.child(
                    div()
                        .text_size(px(12.5))
                        .text_color(cx.theme().muted_foreground)
                        .child(hint),
                )
            })
            .into_any_element()
    }

    /// A button that opens a menu of `offered`, each with its value and name.
    fn choice(
        &self,
        id: &'static str,
        name: &'static str,
        offered: Vec<(String, String)>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let picked = self.beside.as_ref().map_or("", |beside| beside.picked(id));
        let shown = offered.iter().find(|(value, _)| value == picked);
        let shown = shown.map_or(t("Choose"), |(_, name)| name).to_string();
        let (view, picked) = (cx.weak_entity(), picked.to_string());
        v_flex()
            .flex_none()
            .gap(px(6.))
            .child(name)
            .child(
                Button::new(id)
                    .outline()
                    .w_full()
                    .label(shown.clone())
                    .accessibility_label(format!("{name}, {shown}"))
                    .dropdown_caret(true)
                    .disabled(self.working.is_some() || offered.is_empty())
                    .dropdown_menu(move |menu, _, _| {
                        let menu = menu.scrollable(true).max_h(px(320.));
                        offered.iter().fold(menu, |menu, (value, name)| {
                            let (view, value) = (view.clone(), value.clone());
                            let item = PopupMenuItem::new(name.clone()).checked(value == picked);
                            menu.item(item.on_click(move |_, _, cx| {
                                view.update(cx, |this, cx| this.pick(id, value.clone(), cx))
                                    .ok();
                            }))
                        })
                    }),
            )
            .into_any_element()
    }

    fn tick(&self, id: &'static str, name: &'static str, cx: &Context<Self>) -> AnyElement {
        let beside = self.beside.as_ref();
        Checkbox::new(id)
            .label(name)
            .checked(beside.is_some_and(|beside| !beside.picked(id).is_empty()))
            .disabled(self.working.is_some())
            .on_click(cx.listener(move |this, on: &bool, _, cx| this.pick(id, yes(*on), cx)))
            .into_any_element()
    }

    /// The roles to pick from: an owner's is given by owners only.
    fn render_roles(&self, cx: &Context<Self>) -> AnyElement {
        let picked = self
            .beside
            .as_ref()
            .map_or("", |beside| beside.picked("role"));
        let offered = if self.is_owner() { 4 } else { 3 };
        let ids = ["role-viewer", "role-operator", "role-admin", "role-owner"];
        v_flex()
            .flex_none()
            .gap(px(6.))
            .child(t("Role"))
            .children((0..offered).map(|ix| {
                let (role, about) = (ROLES[ix], known(ABOUT[ix]));
                Button::new(ids[ix])
                    .outline()
                    .w_full()
                    .h(px(50.))
                    .justify_start()
                    .selected(picked == role)
                    .accessibility_label(format!("{}. {about}", capital(role)))
                    .disabled(self.working.is_some())
                    .child(
                        v_flex()
                            .w_full()
                            .items_start()
                            .child(div().font_weight(FontWeight::MEDIUM).child(capital(role)))
                            .child(
                                div()
                                    .text_size(px(12.5))
                                    .text_color(cx.theme().muted_foreground)
                                    .child(about),
                            ),
                    )
                    .on_click(cx.listener(move |this, _, _, cx| this.pick("role", role.into(), cx)))
            }))
            .into_any_element()
    }

    /// Whether this admin may not change `person`, who is an owner.
    fn is_above(&self, person: &AdminUser) -> bool {
        !self.is_owner() && person.roles.iter().any(|role| role == "owner")
    }

    fn render_person(&self, person: &AdminUser, cx: &Context<Self>) -> Vec<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let part = |name: &'static str| div().font_weight(FontWeight::MEDIUM).child(name);
        let edited = self
            .beside
            .as_ref()
            .is_some_and(|beside| beside.is_changed(cx));
        let reach = self
            .all
            .as_ref()
            .map_or(Vec::new(), |all| all.reach(person));
        let reach = v_flex()
            .gap(px(6.))
            .child(part(t("Can open")))
            .when(reach.is_empty(), |this| {
                this.child(div().text_color(muted).child(t("Nothing yet")))
            })
            .children(reach.into_iter().enumerate().map(|(ix, (name, how))| {
                h_flex()
                    .id(SharedString::from(format!("reach-{ix}")))
                    .role(Role::ListItem)
                    .aria_label(format!("{name}, {}", known(how)))
                    .test_support()
                    .justify_between()
                    .child(name)
                    .child(div().text_color(muted).child(known(how)))
            }))
            .when(!person.oidc_provider_ids.is_empty(), |this| {
                let about = t("What their groups open is not listed: the server learns their groups when they sign in.");
                this.child(div().text_size(px(12.5)).text_color(muted).child(about))
            });
        let mut parts = Vec::new();
        if self.is_above(person) {
            parts.push(self.note(t("Only an owner can change an owner."), cx));
        } else {
            parts.push(self.render_roles(cx));
        }
        parts.push(reach.into_any_element());
        let providers = self.providers();
        if !providers.is_empty() && !self.is_above(person) {
            let links = providers.into_iter().map(|(id, name)| {
                let linked = person.oidc_provider_ids.contains(&id);
                let button = SharedString::from(format!("link-{id}"));
                let (verb, about) = match linked {
                    true => (t("Unlink"), tf("Unlink {name}", &[("name", &name)])),
                    false => (t("Link"), tf("Link {name}", &[("name", &name)])),
                };
                let person = person.clone();
                h_flex().justify_between().child(name.clone()).child(
                    Button::new(button)
                        .outline()
                        .small()
                        .label(verb)
                        .accessibility_label(about)
                        .disabled(edited || self.working.is_some())
                        .on_click(cx.listener(move |this, _, window, cx| {
                            let provider = (id.clone(), name.clone());
                            this.link(&person, provider, !linked, window, cx)
                        })),
                )
            });
            let links = v_flex()
                .gap(px(6.))
                .child(part(t("Signs in with")))
                .children(links);
            parts.push(links.into_any_element());
        }
        parts
    }

    fn render_connection(&self, one: &AdminConnection, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(all) = &self.all else {
            return Vec::new();
        };
        let muted = cx.theme().muted_foreground;
        let id = one.id.clone();
        let head = h_flex()
            .justify_between()
            .child(
                div()
                    .font_weight(FontWeight::MEDIUM)
                    .child(t("Who can open it")),
            )
            .child(
                Button::new("share-connection")
                    .outline()
                    .small()
                    .icon(IconName::Plus)
                    .label(t("Share"))
                    .disabled(self.working.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.open(Some(What::Share(id.clone())), window, cx);
                        cx.notify();
                    })),
            );
        let row = |ix: usize, who: String, kind: &'static str| {
            h_flex()
                .id(SharedString::from(format!("grant-{ix}")))
                .role(Role::ListItem)
                .aria_label(format!("{who}, {kind}"))
                .test_support()
                .h(px(32.))
                .gap(px(8.))
                .child(div().flex_1().min_w_0().truncate().child(who))
                .child(div().text_color(muted).child(kind))
        };
        let grants = all
            .grants
            .iter()
            .filter(|grant| grant.connection_id == one.id);
        let grants = grants.enumerate().map(|(ix, grant)| {
            let (who, grant) = (whom(all, grant), grant.clone());
            row(ix, who.clone(), kind_of(&grant.principal_type)).child(
                Button::new(("unshare", ix))
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .accessibility_label(tf("Stop sharing with {who}", &[("who", &who)]))
                    .tooltip(t("Stop sharing"))
                    .disabled(self.working.is_some())
                    .on_click(cx.listener(move |this, _, window, cx| {
                        this.share(grant.clone(), false, window, cx)
                    })),
            )
        });
        let events = all
            .events
            .iter()
            .filter(|event| event.connection_id == one.id);
        let last = events.clone().next().map(|event| {
            let [at, who, ..] = tell(all, event);
            tf(
                "{operations} in the latest {events}. The last at {time}, by {who}.",
                &[
                    ("operations", &count(events.count(), "operation")),
                    ("events", &count(all.events.len(), "event")),
                    ("time", &at),
                    ("who", &who),
                ],
            )
        });
        let last = last.unwrap_or(t("Not used lately.").into());
        vec![
            self.note(
                t("The connection string is encrypted on the server and never shown again."),
                cx,
            ),
            v_flex()
                .gap(px(4.))
                .child(head)
                .child(row(usize::MAX, t("Owners and admins").into(), t("Always")))
                .children(grants)
                .into_any_element(),
            div().text_color(muted).child(last).into_any_element(),
        ]
    }

    fn render_event(&self, event: &AuditEvent, cx: &Context<Self>) -> Vec<AnyElement> {
        let Some(all) = &self.all else {
            return Vec::new();
        };
        let [at, who, connection, _, target, result] = tell(all, event);
        let failed = event.status != "ok";
        let id = event.correlation_id.clone();
        let mut facts = vec![
            (t("Result"), result),
            (t("When"), at),
            (t("Person"), who),
            (t("Connection"), connection),
            (t("Target"), target),
            (t("Details"), event.summary.clone()),
            (t("Took"), format!("{} ms", event.duration_ms)),
            (t("Request ID"), id.clone()),
        ];
        if event.doc_count > 0 {
            facts.push((t("Documents"), event.doc_count.to_string()));
        }
        facts.retain(|(_, value)| !value.is_empty());
        let muted = cx.theme().muted_foreground;
        let facts = facts.into_iter().map(|(name, value)| {
            h_flex()
                .items_start()
                .gap(px(12.))
                .child(div().w(px(90.)).flex_none().text_color(muted).child(name))
                .child(div().flex_1().min_w_0().child(value))
        });
        let copy = Button::new("copy-request")
            .outline()
            .small()
            .icon(IconName::Copy)
            .label(t("Copy request ID"))
            .on_click(move |_, _, cx| {
                cx.write_to_clipboard(ClipboardItem::new_string(id.clone()));
            });
        let about = t("The same ID appears in the error this person saw.");
        let mut parts = vec![v_flex().gap(px(8.)).children(facts).into_any_element()];
        if failed {
            parts.push(div().text_color(muted).child(about).into_any_element());
        }
        parts.push(h_flex().child(copy).into_any_element());
        parts
    }

    fn render_share(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let all = self.all.as_ref();
        let connections = all.iter().flat_map(|all| &all.connections);
        let connections = connections.map(|one| (one.id.clone(), one.name.clone()));
        let named = |(id, name): (&str, &str)| (id.to_string(), name.to_string());
        let kinds = [
            ("role", t("A role")),
            ("group", t("A group")),
            ("user", t("A person")),
        ];
        let kinds = kinds.map(named).into();
        let mut parts = vec![
            self.choice("share-what", t("Connection"), connections.collect(), cx),
            self.choice("share-with", t("Share with"), kinds, cx),
        ];
        let with = self
            .beside
            .as_ref()
            .map_or("", |beside| beside.picked("share-with"));
        parts.push(match with {
            "user" => {
                // Owners and admins open all of them anyway.
                let people = all.iter().flat_map(|all| &all.people).filter(|person| {
                    person.status == "active" && !["admin", "owner"].contains(&role_of(person))
                });
                let people = people.map(|person| (person.id.clone(), person.email.clone()));
                self.choice("share-person", t("Person"), people.collect(), cx)
            }
            "group" => self.field(
                "share-group",
                t("Group name"),
                t("Write it exactly as your identity provider does."),
                cx,
            ),
            _ => {
                let roles = [("viewer", t("Viewers")), ("operator", t("Operators"))];
                self.choice("share-role", t("Role"), roles.map(named).into(), cx)
            }
        });
        parts.push(self.note(t("Everyone keeps the role they already have."), cx));
        parts
    }

    fn render_provider(&self, cx: &Context<Self>) -> Vec<AnyElement> {
        let before = match self.beside.as_ref().map(|beside| &beside.what) {
            Some(What::Provider(before)) => before.as_ref(),
            _ => None,
        };
        let (issuer, secret, about) = match before {
            None => (
                t("The address of the provider, such as https://login.example.com."),
                t("Client secret"),
                t("Empty for a client without one."),
            ),
            Some(before) => (
                t("It cannot change after the provider is added."),
                t("New client secret"),
                match before.has_client_secret {
                    true => t("It has one, which stays unless you type another."),
                    false => t("It has none."),
                },
            ),
        };
        let mut roles = vec![(
            String::new(),
            t("Nothing, only what their groups get").to_string(),
        )];
        roles.extend(
            ROLES[..3]
                .iter()
                .map(|role| (role.to_string(), capital(role))),
        );
        let mut parts = vec![
            self.field("provider-issuer", t("Issuer"), issuer, cx),
            self.field("provider-name", t("Name on the sign-in page"), "", cx),
            self.field("provider-client", t("Client ID"), "", cx),
            self.field("provider-secret", secret, about, cx),
        ];
        parts.extend(GROUPS.map(|(id, _, name)| {
            let name = known(name);
            let input = self
                .beside
                .as_ref()
                .and_then(|beside| beside.groups.get(id));
            let input = input.map(|input| {
                let input = Textarea::new(input).aria_label(name.clone());
                div()
                    .id(id)
                    .test_support()
                    .child(input.disabled(self.working.is_some()))
            });
            v_flex()
                .flex_none()
                .gap(px(6.))
                .child(name)
                .children(input)
                .into_any_element()
        }));
        parts.push(
            div()
                .text_size(px(12.5))
                .text_color(cx.theme().muted_foreground)
                .child(t(
                    "One group in a line, exactly as your provider writes it.",
                ))
                .into_any_element(),
        );
        parts.extend([
            self.choice(
                "provider-role",
                t("Everyone who signs in gets at least"),
                roles,
                cx,
            ),
            self.field("provider-claim", t("Groups come from the claim"), "", cx),
            self.field(
                "provider-scopes",
                t("Also ask for these scopes"),
                t("Besides openid, email and profile."),
                cx,
            ),
            self.field("provider-hours", t("Sign in again after, in hours"), "", cx),
            self.tick("provider-jit", t("Create people at first sign-in"), cx),
            self.tick("provider-unverified", t("Accept unverified emails"), cx),
        ]);
        parts
    }

    fn note(&self, text: impl Into<SharedString>, cx: &Context<Self>) -> AnyElement {
        let text = text.into();
        div()
            .id("manage-note")
            .role(Role::Status)
            .aria_label(text.clone())
            .test_support()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    }

    pub(super) fn render_beside(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let beside = self.beside.as_ref()?;
        let working = self.working.is_some();
        let mut saves = Some(t("Save"));
        let (mut tries, mut removes) = (false, None);
        let (head, parts): (String, Vec<AnyElement>) = match &beside.what {
            What::NewPerson => {
                saves = Some(t("Add person"));
                let mut ways = vec![(String::new(), t("Password").to_string())];
                ways.extend(self.providers());
                let mut parts = vec![
                    self.field("person-email", t("Email"), "", cx),
                    self.choice("person-way", t("Signs in with"), ways, cx),
                ];
                parts.push(match beside.picked("person-way") {
                    "" => self.field(
                        "person-password",
                        t("Password"),
                        t("Tell it to them in a safe way."),
                        cx,
                    ),
                    _ => self.note(
                        t("No password to share. The account is ready at their first sign-in."),
                        cx,
                    ),
                });
                parts.push(self.render_roles(cx));
                (t("Add a person").into(), parts)
            }
            What::Person(person) => {
                saves = (!self.is_above(person)).then_some(t("Save role"));
                (person.email.clone(), self.render_person(person, cx))
            }
            What::NewConnection => {
                (saves, tries) = (Some(t("Add connection")), true);
                let kinds = KINDS.map(|(id, name)| (id.to_string(), known(name)));
                let parts = vec![
                    self.field(
                        "connection-uri",
                        t("Connection string"),
                        t("Encrypted on the server. Nobody can read it back, so keep your own copy."),
                        cx,
                    ),
                    self.field("connection-name", t("Name"), "", cx),
                    self.choice("connection-kind", t("Type"), kinds.into(), cx),
                    self.field("connection-tags", t("Tags"), t("Separate them with commas."), cx),
                ];
                (t("Add a connection for your team").into(), parts)
            }
            What::Connection(one) => {
                (saves, removes) = (None, Some(t("Delete")));
                (one.name.clone(), self.render_connection(one, cx))
            }
            What::Share(_) => {
                saves = Some(t("Share"));
                (t("Share a connection").into(), self.render_share(cx))
            }
            What::Provider(before) => {
                tries = true;
                let name = match before {
                    Some(before) => {
                        removes = Some(t("Remove"));
                        before.settings.as_ref().map(|it| it.name.clone())
                    }
                    None => {
                        saves = Some(t("Add provider"));
                        Some(t("Add an identity provider").into())
                    }
                };
                (name.unwrap_or_default(), self.render_provider(cx))
            }
            What::Event(event) => {
                saves = None;
                let told = self.all.as_ref().map(|all| all.tell(event));
                let [_, _, _, operation, ..] = told.unwrap_or_default();
                (operation, self.render_event(event, cx))
            }
        };
        let active = match &beside.what {
            // Nobody locks themselves out.
            What::Person(person) if !self.is_me(person) && !self.is_above(person) => {
                Some(person.status == "active")
            }
            _ => None,
        };
        let error = self
            .error
            .as_ref()
            .map(|error| alert("manage-error", error));
        let has_foot = saves.is_some() || removes.is_some() || active.is_some();
        let foot = h_flex()
            .h(px(52.))
            .flex_none()
            .px(px(16.))
            .gap(px(8.))
            .border_t_1()
            .border_color(cx.theme().border)
            .children(active.map(|active| {
                let button = Button::new("manage-active").disabled(working);
                match active {
                    true => button.danger().outline().label(t("Deactivate")),
                    false => button.outline().label(t("Reactivate")),
                }
                .on_click(
                    cx.listener(move |this, _, window, cx| this.set_active(!active, window, cx)),
                )
            }))
            .children(removes.map(|name| {
                Button::new("manage-remove")
                    .danger()
                    .outline()
                    .label(name)
                    .disabled(working)
                    .on_click(cx.listener(|this, _, window, cx| this.remove(window, cx)))
            }))
            .child(div().flex_1())
            .when(tries, |this| {
                this.child(
                    Button::new("manage-try")
                        .outline()
                        .label(t("Test"))
                        .disabled(working)
                        .on_click(cx.listener(|this, _, window, cx| this.try_it(window, cx))),
                )
            })
            .children(saves.map(|name| {
                Button::new("manage-save")
                    .primary()
                    .label(name)
                    .loading(working)
                    .disabled(working || !beside.is_ready(cx))
                    .on_click(cx.listener(|this, _, window, cx| this.save(window, cx)))
            }));
        let tried = beside.note.clone().map(|note| self.note(note, cx));
        let page = panel(cx)
            .size_full()
            .child(
                bar(cx).justify_between().child(title(head)).child(
                    Button::new("close-beside")
                        .ghost()
                        .small()
                        .icon(IconName::X)
                        .accessibility_label(t("Close"))
                        .tooltip(t("Close"))
                        .on_click(cx.listener(|this, _, window, cx| {
                            this.change(window, cx, |this, _, _| this.beside = None)
                        })),
                ),
            )
            .child(
                v_flex()
                    .id("beside")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(16.))
                    .gap(px(16.))
                    .children(parts),
            )
            .children(error.map(|error| div().flex_none().p(px(16.)).child(error)))
            .children(tried.map(|note| div().flex_none().p(px(16.)).child(note)))
            .when(has_foot, |this| this.child(foot));
        Some(page.into_any_element())
    }
}
