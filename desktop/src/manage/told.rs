//! The pages that are no table: who can open what, the overview, the license
//! and the settings, and what they write to files.

use super::*;
use crate::theme::danger_text;
use gpui_kit::component::{Icon, checkbox::Checkbox};
use gpui_kit::{ClipboardItem, FontWeight, PathPromptOptions};
use mqlens_core::server::pb::mqlens::v1::{ConnectionGrant, GetServerSettingsResponse};
use std::time::{SystemTime, UNIX_EPOCH};

/// The variable that sets it, if one does, its name, and what it is now.
type Setting = (&'static str, String, String);

/// "720h0m0s" as "720h".
fn span(text: &str) -> String {
    let text = text
        .strip_suffix("m0s")
        .map_or(text.into(), |rest| format!("{rest}m"));
    text.strip_suffix("h0m")
        .map_or(text.clone(), |rest| format!("{rest}h"))
}

fn settings(of: &GetServerSettingsResponse) -> Vec<Setting> {
    let or = |text: &str, none: &str| match text {
        "" => none.to_string(),
        _ => text.to_string(),
    };
    let set = |variable, name: &str, value: String| (variable, name.to_string(), value);
    let mut all = vec![
        set(
            "MQLENS_LISTEN_ADDR",
            t("Listens on"),
            of.listen_addr.clone(),
        ),
        set(
            "MQLENS_TLS_CERT",
            "TLS",
            if of.tls_enabled { t("On") } else { t("Off") }.into(),
        ),
        set("MQLENS_DATA_DIR", t("Data folder"), of.data_dir.clone()),
        set(
            "MQLENS_METRICS_ADDR",
            t("Metrics"),
            or(&of.metrics_addr, t("Off")),
        ),
        set(
            "MQLENS_DRAIN_DELAY",
            t("Drain delay"),
            span(&of.drain_delay),
        ),
        set(
            "MQLENS_SESSION_TTL",
            t("Access token"),
            span(&of.session_ttl),
        ),
        set(
            "MQLENS_REFRESH_TTL",
            t("Stay signed in"),
            span(&of.refresh_ttl),
        ),
        set(
            "MQLENS_AUDIT_RETENTION",
            t("Audit log kept for"),
            match of.audit_retention.as_str() {
                "0s" => t("Forever").into(),
                kept => span(kept),
            },
        ),
        set(
            "MQLENS_AUDIT_FILE",
            t("Audit file"),
            or(&of.audit_file, t("Off")),
        ),
        set(
            "MQLENS_AUDIT_SYSLOG_ADDR",
            t("Audit to syslog"),
            or(&of.audit_syslog_addr, t("Off")),
        ),
        set(
            "MQLENS_LICENSE_FILE",
            t("License file"),
            or(&of.license_file, t("None")),
        ),
        set(
            "MQLENS_LICENSE_ON_LAPSE",
            t("When the license lapses"),
            of.license_on_lapse.clone(),
        ),
        set(
            "MQLENS_LICENSE_SERVER",
            t("License server"),
            or(&of.license_server, t("Never asks")),
        ),
        set(
            "MQLENS_LICENSE_CHECK_EVERY",
            t("Checks the license every"),
            span(&of.license_check_every),
        ),
        set(
            "MQLENS_DQLITE_ADDR",
            t("Cluster address"),
            or(&of.cluster_addr, t("Single server")),
        ),
        set(
            "MQLENS_DQLITE_JOIN",
            t("Joins through"),
            or(&of.cluster_join.join(", "), t("Nobody")),
        ),
        set("", t("Tasks at once"), of.task_limit.to_string()),
        set("", t("Finished files kept"), of.task_keep.to_string()),
        set("", t("Task records kept"), of.task_retain.to_string()),
    ];
    all.extend(of.tools.iter().map(|tool| {
        let path = match tool.found {
            true => tool.path.clone(),
            false => tf("{path}, not found", &[("path", &tool.path)]),
        };
        set("", &tool.name, path)
    }));
    all
}

/// One thing that is told, and its value.
fn told(
    id: &str,
    name: &str,
    value: &str,
    cx: &App,
) -> impl ParentElement + Styled + IntoElement + use<> {
    h_flex()
        .id(SharedString::from(format!("told-{id}")))
        .role(Role::ListItem)
        .aria_label(format!("{name}, {value}"))
        .test_support()
        .min_h(px(34.))
        .gap(px(12.))
        .border_b_1()
        .border_color(cx.theme().border)
        .child(
            div()
                .w(px(200.))
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .child(name.to_string()),
        )
        .child(div().flex_1().min_w_0().child(value.to_string()))
}

impl ManageView {
    /// Who can open which connection, to tick.
    // ponytail: every row is drawn, fine for the hundreds a grid can show at all.
    pub(super) fn render_access(&self, cx: &Context<Self>) -> AnyElement {
        let Some(all) = &self.all else {
            return div().into_any_element();
        };
        let mut whom: Vec<(String, String)> = ["operator", "viewer"]
            .map(|role| ("role".to_string(), role.to_string()))
            .into();
        for grant in &all.grants {
            let who = (grant.principal_type.clone(), grant.principal_id.clone());
            if !whom.contains(&who) {
                whom.push(who);
            }
        }
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let muted = cx.theme().muted_foreground;
        let cell = || div().w(px(150.)).flex_none().truncate();
        let row = || {
            h_flex()
                .h(px(38.))
                .flex_none()
                .px(px(16.))
                .gap(px(12.))
                .border_b_1()
                .border_color(cx.theme().border)
        };
        let first = |name: String, kind: &'static str| {
            [
                div().w(px(220.)).flex_none().truncate().child(name),
                div().w(px(70.)).flex_none().text_color(muted).child(kind),
            ]
        };
        let rows = whom.into_iter().filter_map(|(kind, id)| {
            let named = |connection: &str| ConnectionGrant {
                connection_id: connection.into(),
                principal_type: kind.clone(),
                principal_id: id.clone(),
                ..Default::default()
            };
            let who = super::whom(all, &named(""));
            let of = beside::kind_of(&kind);
            let text = format!("{who} {of}").to_lowercase();
            if !text.contains(&filter) {
                return None;
            }
            let boxes = all.connections.iter().map(|one| {
                let grant = named(&one.id);
                let same = |other: &ConnectionGrant| {
                    (
                        &other.connection_id,
                        &other.principal_type,
                        &other.principal_id,
                    ) == (
                        &grant.connection_id,
                        &grant.principal_type,
                        &grant.principal_id,
                    )
                };
                let shared = all.grants.iter().any(same);
                let id = SharedString::from(format!("access/{kind}:{id}/{}", one.id));
                let grant = grant.clone();
                cell().child(
                    Checkbox::new(id)
                        .accessibility_label(tf(
                            "{who} can open {name}",
                            &[("who", &who), ("name", &one.name)],
                        ))
                        .checked(shared)
                        .disabled(self.working.is_some())
                        .on_click(cx.listener(move |this, on: &bool, window, cx| {
                            this.share(grant.clone(), *on, window, cx)
                        })),
                )
            });
            Some(row().children(first(who.clone(), of)).children(boxes))
        });
        let always = || {
            cell()
                .text_color(muted)
                .child(t("Always"))
                .into_any_element()
        };
        div()
            .id("access")
            .flex_1()
            .min_h_0()
            .overflow_scroll()
            .child(
                v_flex()
                    .min_w_full()
                    .child(
                        row()
                            .text_color(muted)
                            .children(first(t("Who").into(), t("Kind")))
                            .children(
                                all.connections
                                    .iter()
                                    .map(|one| cell().child(one.name.clone())),
                            ),
                    )
                    .child(
                        row()
                            .children(first(t("Owners and admins").into(), t("Role")))
                            .children(all.connections.iter().map(|_| always())),
                    )
                    .children(rows),
            )
            .into_any_element()
    }

    /// Lets someone open a connection, or no longer.
    pub(super) fn share(
        &mut self,
        grant: ConnectionGrant,
        shared: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(all) = &self.all else { return };
        let who = whom(all, &grant);
        let connection = all
            .connections
            .iter()
            .find(|one| one.id == grant.connection_id);
        let connection = connection.map_or("", |one| one.name.as_str());
        let did = match shared {
            true => tf(
                "Shared {name} with {who}.",
                &[("name", connection), ("who", &who)],
            ),
            false => tf(
                "{who} can no longer open {name}.",
                &[("who", &who), ("name", connection)],
            ),
        } + " ";
        let work = |console: Arc<Console>| async move { console.share(&grant, shared).await };
        self.write(did, work, window, cx);
    }

    pub(super) fn render_overview(&self, cx: &Context<Self>) -> AnyElement {
        let Some(all) = &self.all else {
            return div().into_any_element();
        };
        let now = SystemTime::now().duration_since(UNIX_EPOCH);
        let looks = all.needs_a_look(now.unwrap_or_default().as_secs() as i64);
        let looks: Vec<_> = looks.iter().map(|look| known(look)).collect();
        let mut facts = vec![(
            "connections",
            t("Connections"),
            all.connections.len().to_string(),
        )];
        if let Ok(license) = &all.license {
            let used = seats(license.seats_used, license.seats_limit);
            facts.push(("seats", t("Seats in use"), used));
            if license.expires_at > 0 {
                facts.push(("ends", t("License ends"), day(license.expires_at)));
            }
        }
        if let Ok(providers) = &all.providers {
            facts.push((
                "providers",
                t("Identity providers"),
                providers.len().to_string(),
            ));
        }
        if let Ok(servers) = &all.servers {
            let ready = servers.iter().filter(|one| one.status == "ready").count();
            facts.push((
                "ready",
                t("Servers ready"),
                seats(ready as i64, servers.len() as i64),
            ));
        }
        let tile = |(id, name, value): (&str, &str, String)| {
            v_flex()
                .id(SharedString::from(format!("told-{id}")))
                .role(Role::ListItem)
                .aria_label(format!("{name}, {value}"))
                .test_support()
                .flex_1()
                .min_w(px(120.))
                .p(px(12.))
                .gap(px(4.))
                .rounded(px(8.))
                .border_1()
                .border_color(cx.theme().border)
                .child(
                    div()
                        .text_size(px(18.))
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(value),
                )
                .child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(name.to_string()),
                )
        };
        let part = |name: &'static str| {
            div()
                .flex_none()
                .px(px(16.))
                .pt(px(8.))
                .font_weight(FontWeight::MEDIUM)
                .child(name)
        };
        v_flex()
            .flex_1()
            .min_h_0()
            .gap(px(8.))
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .p(px(16.))
                    .gap(px(10.))
                    .children(facts.into_iter().map(tile)),
            )
            .when(!looks.is_empty(), |this| {
                this.child(part(t("Needs a look")))
            })
            .children(looks.into_iter().enumerate().map(|(ix, look)| {
                h_flex()
                    .id(SharedString::from(format!("look-{ix}")))
                    .role(Role::ListItem)
                    .aria_label(look.clone())
                    .test_support()
                    .flex_none()
                    .px(px(16.))
                    .gap(px(8.))
                    .child(
                        Icon::new(IconName::TriangleAlert)
                            .with_size(px(14.))
                            .text_color(danger_text(cx)),
                    )
                    .child(div().flex_1().min_w_0().child(look))
            }))
            .child(part(t("Recent activity")))
            .child(self.render_table())
            .into_any_element()
    }

    pub(super) fn render_license(&self, cx: &Context<Self>) -> AnyElement {
        let Some(Ok(license)) = self.all.as_ref().map(|all| &all.license) else {
            return div().into_any_element();
        };
        let state = match license.state.as_str() {
            "grace" => t("In grace").into(),
            state => capital(state),
        };
        let or_none = |at: i64, told: fn(i64) -> String| match at {
            0 => String::new(),
            _ => told(at),
        };
        let facts = [
            ("state", t("License"), state),
            ("customer", t("Customer"), license.customer.clone()),
            (
                "seats",
                t("Seats in use"),
                seats(license.seats_used, license.seats_limit),
            ),
            (
                "tenants",
                t("Tenants"),
                seats(license.tenants_used, license.tenants_limit),
            ),
            ("license-id", t("License ID"), license.license_id.clone()),
            ("issued", t("Issued"), or_none(license.issued_at, day)),
            ("ends", t("Ends"), or_none(license.expires_at, day)),
            (
                "grace",
                t("Grace ends"),
                or_none(license.grace_ends_at, day),
            ),
            (
                "checked",
                t("Last checked online"),
                or_none(license.last_online_check, when),
            ),
        ];
        let mut notes: Vec<SharedString> = Vec::new();
        if !license.problem.is_empty() {
            notes.push(license.problem.clone().into());
        }
        if license.read_only {
            notes.push(
                t("The server is read-only. People can still browse, query and export, but nobody can change data.")
                    .into(),
            );
        }
        if license.seat_limited {
            notes.push(
                t("More people are active than there are seats, so some cannot sign in.").into(),
            );
        }
        let about = match self.is_owner() {
            true => t("A license is for the whole server, and works at once."),
            false => t("Only an owner can install a license."),
        };
        v_flex()
            .flex_1()
            .p(px(16.))
            .children(notes.into_iter().enumerate().map(|(ix, note)| {
                let note = alert(("license-note", ix), &note);
                div().pb(px(10.)).child(note)
            }))
            .children(
                facts
                    .into_iter()
                    .filter(|(.., value)| !value.is_empty())
                    .map(|(id, name, value)| told(id, name, &value, cx)),
            )
            .child(
                div()
                    .pt(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(about),
            )
            .into_any_element()
    }

    pub(super) fn render_settings(&self, cx: &Context<Self>) -> AnyElement {
        let Some(Ok(of)) = self.all.as_ref().map(|all| &all.settings) else {
            return div().into_any_element();
        };
        let muted = cx.theme().muted_foreground;
        let about = t(
            "These come from the server's environment. To change one, set its variable and restart the server.",
        );
        v_flex()
            .id("settings")
            .flex_1()
            .min_h_0()
            .overflow_y_scroll()
            .p(px(16.))
            .child(div().pb(px(10.)).text_color(muted).child(about))
            .children(settings(of).into_iter().map(|(variable, name, value)| {
                let id = if variable.is_empty() { &name } else { variable };
                told(id, &name, &value, cx).flex_none().child(
                    div()
                        .flex_none()
                        .font_family(cx.theme().mono_font_family.clone())
                        .text_size(px(12.))
                        .text_color(muted)
                        .child(variable),
                )
            }))
            .into_any_element()
    }

    pub(super) fn copy_settings(&mut self, cx: &mut Context<Self>) {
        let Some(Ok(of)) = self.all.as_ref().map(|all| &all.settings) else {
            return;
        };
        let line = |(variable, name, value): Setting| match variable {
            "" => format!("{name}: {value}\n"),
            _ => format!("{variable}={value}\n"),
        };
        let text = settings(of).into_iter().map(line).collect();
        cx.write_to_clipboard(ClipboardItem::new_string(text));
        self.done = format!("{} ", t("Copied."));
        cx.notify();
    }

    /// Writes the events that the filter finds to a file.
    pub(super) fn export(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(all) = &self.all else { return };
        let written = all.csv(&self.found);
        let count = count(self.found.len(), "event");
        let did = tf("Exported {events}.", &[("events", &count)]) + " ";
        let home = std::env::home_dir().unwrap_or_default();
        let chosen = cx.prompt_for_new_path(&home, Some("audit.csv"));
        cx.spawn_in(window, async move |this, cx| {
            let done = match chosen.await {
                Ok(Ok(Some(path))) => {
                    written.and_then(|text| std::fs::write(path, text).map_err(|e| e.to_string()))
                }
                Ok(Err(error)) => Err(error.to_string()),
                // Nothing was chosen.
                _ => return,
            };
            this.update(cx, |this, cx| {
                match done {
                    Ok(()) => (this.done, this.error) = (did, None),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    pub(super) fn install(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: true,
            directories: false,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            this.update_in(cx, |this, window, cx| match chosen {
                Ok(Ok(Some(paths))) => {
                    let Some(path) = paths.into_iter().next() else {
                        return;
                    };
                    let work = |console: Arc<Console>| async move {
                        let file = std::fs::read(path).map_err(|e| e.to_string())?;
                        console.install_license(file).await.map(drop)
                    };
                    this.write(
                        format!("{} ", t("Installed the license.")),
                        work,
                        window,
                        cx,
                    );
                }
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
