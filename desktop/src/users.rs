//! Who may sign in to a server, and the roles made there.

use crate::document::unless_unsaved;
use crate::documents::Documents;
use crate::engine;
use crate::highlight;
use crate::language::{t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    table::{DataTable, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Role as Aria, SharedString, Subscription, Task,
    Window, div, px, relative,
};
use mqlens_core::connect::{Connection, Page};
use mqlens_core::users::{Access, OUTSIDE, Role, RoleName, User};
use std::sync::Arc;

const NEW_ROLE: &str = "{\n  privileges: [],\n  roles: []\n}";

pub struct UsersView {
    connection: Arc<Connection>,
    /// The server, as the user named it.
    server: SharedString,
    on_roles: bool,
    /// Once it is read.
    access: Option<Access>,
    filter: Entity<InputState>,
    /// The rows that the filter finds, by their place in the full list.
    found: Vec<usize>,
    table: Option<(Entity<TableState<Documents>>, Subscription)>,
    beside: Option<Beside>,
    /// The last write.
    done: String,
    error: Option<SharedString>,
    writing: Option<Task<()>>,
    _reading: Task<()>,
    _filtering: Subscription,
}

/// One user or role, there already or new.
struct Beside {
    is_new: bool,
    name: Entity<InputState>,
    database: Entity<InputState>,
    /// The name is typed here to drop it.
    typed: Entity<InputState>,
    what: What,
    _typing: Vec<Subscription>,
}

enum What {
    User {
        before: Option<User>,
        password: Entity<InputState>,
        roles: Vec<RoleName>,
        /// Where the next role is picked from.
        role_database: Entity<InputState>,
    },
    Role {
        before: Option<Role>,
        text: Entity<EditorState>,
    },
}

fn names(roles: &[RoleName]) -> String {
    let names: Vec<_> = roles.iter().map(RoleName::to_string).collect();
    names.join(", ")
}

fn users(count: usize) -> String {
    match count {
        1 => t("1 user").into(),
        _ => tf("{count} users", &[("count", &count.to_string())]),
    }
}

fn roles(count: usize) -> String {
    match count {
        1 => t("1 role").into(),
        _ => tf("{count} roles", &[("count", &count.to_string())]),
    }
}

impl UsersView {
    pub fn new(
        connection: Arc<Connection>,
        server: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter =
            cx.new(|cx| InputState::new(window, cx).placeholder(t("Name, database or role")));
        let filtering = cx.subscribe_in(&filter, window, |this, _, event, window, cx| {
            if matches!(event, InputEvent::Change) {
                this.show(window, cx);
                cx.notify();
            }
        });
        let mut this = Self {
            connection,
            server,
            on_roles: false,
            access: None,
            filter,
            found: Vec::new(),
            table: None,
            beside: None,
            done: String::new(),
            error: None,
            writing: None,
            _reading: Task::ready(()),
            _filtering: filtering,
        };
        this.read(window, cx);
        this
    }

    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let connection = self.connection.clone();
        let read = engine::run(async move { connection.access().await });
        self._reading = cx.spawn_in(window, async move |this, cx| {
            let read = read.await;
            this.update_in(cx, |this, window, cx| {
                match read {
                    Ok(access) => {
                        this.access = Some(access);
                        this.show(window, cx);
                    }
                    Err(error) => {
                        // What was read before is not so any more.
                        (this.access, this.table) = (None, None);
                        this.error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        });
    }

    /// Lists the users or roles that the filter finds.
    fn show(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(access) = &self.access else { return };
        let (columns, rows) = if self.on_roles {
            let row = |role: &Role| {
                let held = |user: &&User| user.roles.contains(&role.name);
                vec![
                    role.name.name.clone(),
                    role.name.database.clone(),
                    match self.connection.is_shared() {
                        true => t("Not told").into(),
                        false => names(&role.roles),
                    },
                    users(access.users.iter().filter(held).count()),
                ]
            };
            let columns = [t("Role"), t("Database"), t("Inherits"), t("Held by")];
            (columns, access.roles.iter().map(row).collect::<Vec<_>>())
        } else {
            let row = |user: &User| {
                vec![
                    user.name.clone(),
                    user.database.clone(),
                    names(&user.roles),
                    user.methods.join(", "),
                ]
            };
            let columns = [t("User"), t("Signs in at"), t("Roles"), t("Method")];
            (columns, access.users.iter().map(row).collect())
        };
        let filter = self.filter.read(cx).value().trim().to_lowercase();
        let finds = |row: &[String]| row.iter().any(|cell| cell.to_lowercase().contains(&filter));
        let (found, rows) = rows
            .into_iter()
            .enumerate()
            .filter(|(_, row)| finds(row))
            .unzip();
        self.found = found;
        let page = Page {
            columns: columns.map(String::from).into(),
            rows,
            documents: Vec::new(),
            more: false,
        };
        let widths = [180., 140., 320., 220.];
        let table = cx.new(|cx| {
            TableState::new(Documents::new(page).widths(&widths), window, cx).sortable(false)
        });
        let select = cx.subscribe_in(&table, window, |this, _, event, window, cx| {
            if let TableEvent::SelectRow(row) = event
                && let Some(ix) = this.found.get(*row).copied()
            {
                this.change(window, cx, move |this, window, cx| {
                    this.open(Some(ix), window, cx)
                });
            }
        });
        self.table = Some((table, select));
    }

    pub fn is_changed(&self, cx: &App) -> bool {
        self.writing.is_some() || self.is_edited(cx)
    }

    fn is_edited(&self, cx: &App) -> bool {
        let Some(beside) = &self.beside else {
            return false;
        };
        let is_named = beside.is_new && !beside.name.read(cx).value().is_empty();
        is_named
            || match &beside.what {
                What::User {
                    before,
                    password,
                    roles,
                    ..
                } => {
                    let before = before.as_ref().map_or(&[][..], |user| &user.roles);
                    !password.read(cx).value().is_empty() || before != roles
                }
                What::Role { before, text } => {
                    let before = before.as_ref().map_or(NEW_ROLE, |role| &role.text);
                    text.read(cx).value() != before
                }
            }
    }

    /// Goes on with `then`, which leaves what is beside the list.
    fn change(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let unsaved = self.is_changed(cx);
        unless_unsaved(self, unsaved, window, cx, move |this, window, cx| {
            // A write that has begun is seen through.
            if this.writing.is_none() {
                this.error = None;
                then(this, window, cx);
                cx.notify();
            }
        });
    }

    /// Opens the user or role at `ix` in the full list, or a new one.
    fn open(&mut self, ix: Option<usize>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(access) = &self.access else { return };
        let user = ix.and_then(|ix| access.users.get(ix).filter(|_| !self.on_roles));
        let role = ix.and_then(|ix| access.roles.get(ix).filter(|_| self.on_roles));
        let (user, role) = (user.cloned(), role.cloned());
        let (name, database) = match (&user, &role) {
            (Some(user), _) => (user.name.clone(), user.database.clone()),
            (_, Some(role)) => (role.name.name.clone(), role.name.database.clone()),
            _ => (String::new(), "admin".into()),
        };
        let mut input =
            |value: String| cx.new(|cx| InputState::new(window, cx).default_value(value));
        let typed = input(String::new());
        let role_database = input(match database.as_str() {
            OUTSIDE => "admin".into(),
            _ => database.clone(),
        });
        let (name, database) = (input(name), input(database));
        let mut inputs = vec![&name, &database, &typed];
        let password = cx.new(|cx| InputState::new(window, cx).masked(true));
        let mut typing = Vec::new();
        let what = if self.on_roles {
            let text = role
                .as_ref()
                .map_or(NEW_ROLE.into(), |role| role.text.clone());
            let text = cx.new(|cx| {
                let mut editor = EditorState::new(window, cx)
                    .soft_wrap(false)
                    .default_value(text);
                editor.set_highlighter_factory(highlight::factory(), cx);
                editor
            });
            // The button waits for a change.
            typing.push(cx.subscribe(&text, |_, _, _: &InputEvent, cx| cx.notify()));
            What::Role { before: role, text }
        } else {
            inputs.extend([&password, &role_database]);
            What::User {
                roles: user.iter().flat_map(|user| user.roles.clone()).collect(),
                before: user,
                password: password.clone(),
                role_database: role_database.clone(),
            }
        };
        for input in inputs {
            typing.push(cx.subscribe(input, |_, _, _: &InputEvent, cx| cx.notify()));
        }
        self.beside = Some(Beside {
            is_new: ix.is_none(),
            name,
            database,
            typed,
            what,
            _typing: typing,
        });
    }

    /// Runs `work` and lists all again. `did` tells what it was.
    fn write(
        &mut self,
        did: String,
        work: impl Future<Output = Result<(), String>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let work = engine::run(work);
        self.error = None;
        self.done.clear();
        self.writing = Some(cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                this.writing = None;
                match done {
                    Ok(()) => {
                        this.beside = None;
                        this.done = did;
                        this.read(window, cx);
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
        cx.notify();
    }

    fn save(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.writing.is_some() || !self.is_edited(cx) {
            return;
        }
        let Some(beside) = &self.beside else { return };
        let connection = self.connection.clone();
        let name = beside.name.read(cx).value().to_string();
        let database = beside.database.read(cx).value().trim().to_string();
        let did = tf("Saved {name}.", &[("name", &name)]) + " ";
        match &beside.what {
            What::User {
                before,
                password,
                roles,
                ..
            } => {
                let (before, roles) = (before.clone(), roles.clone());
                let password = password.read(cx).value().to_string();
                let work = async move {
                    match before {
                        Some(user) => connection.change_user(&user, &password, &roles).await,
                        None => {
                            let new = connection.create_user(&database, &name, &password, &roles);
                            new.await
                        }
                    }
                };
                self.write(did, work, window, cx);
            }
            What::Role { before, text } => {
                let (before, text) = (before.clone(), text.read(cx).value().to_string());
                let work = async move {
                    match before {
                        Some(role) => connection.change_role(&role, &text).await,
                        None => {
                            let role = RoleName { name, database };
                            connection.create_role(&role, &text).await
                        }
                    }
                };
                self.write(did, work, window, cx);
            }
        }
    }

    fn can_drop(&self, cx: &App) -> bool {
        let beside = self.beside.as_ref().filter(|_| self.writing.is_none());
        beside.is_some_and(|beside| {
            let name = beside.name.read(cx).value();
            !beside.is_new && beside.typed.read(cx).value() == name
        })
    }

    fn drop_it(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if !self.can_drop(cx) {
            return;
        }
        let connection = self.connection.clone();
        match self.beside.as_ref().map(|beside| &beside.what) {
            Some(What::User {
                before: Some(user), ..
            }) => {
                let user = user.clone();
                let did = tf("Dropped {name}.", &[("name", &user.name)]) + " ";
                let work = async move { connection.drop_user(&user).await };
                self.write(did, work, window, cx);
            }
            Some(What::Role {
                before: Some(role), ..
            }) => {
                let role = role.name.clone();
                let did = tf("Dropped {name}.", &[("name", &role.name)]) + " ";
                let work = async move { connection.drop_role(&role).await };
                self.write(did, work, window, cx);
            }
            _ => {}
        }
    }

    fn summary(&self) -> SharedString {
        let Some(access) = &self.access else {
            return match self.error {
                Some(_) => "".into(),
                None => t("Reading users and roles").into(),
            };
        };
        let (all, of) = match self.on_roles {
            true => (access.roles.len(), roles(access.roles.len())),
            false => (access.users.len(), users(access.users.len())),
        };
        let found = match self.found.len() {
            _ if all == 0 && self.on_roles => t("No roles made here").into(),
            found if found < all => tf(
                "{done} of {total}",
                &[("done", &found.to_string()), ("total", &of)],
            ),
            _ => of,
        };
        format!("{}{found}", self.done).into()
    }

    /// A server does not tell what a role may do, nor changes one.
    fn can_change(&self) -> bool {
        self.connection.may_manage() && !(self.on_roles && self.connection.is_shared())
    }

    fn render_roles(
        &self,
        roles: &[RoleName],
        role_database: &Entity<InputState>,
        cx: &Context<Self>,
    ) -> AnyElement {
        let can_change = self.can_change();
        let busy = self.writing.is_some();
        let database = role_database.read(cx).value().trim().to_string();
        let access = self.access.as_ref();
        let mut offered = access.map_or(Vec::new(), |access| access.roles_of(&database));
        offered.retain(|name| {
            !roles
                .iter()
                .any(|role| role.name == *name && role.database == database)
        });
        let view = cx.weak_entity();
        v_flex()
            .id("roles")
            .role(Aria::Group)
            .aria_label(names(roles))
            .test_support()
            .gap(px(6.))
            .child(t("Roles"))
            .children(roles.iter().enumerate().map(|(ix, role)| {
                let remove = Button::new(("remove-role", ix))
                    .ghost()
                    .small()
                    .icon(IconName::X)
                    .accessibility_label(tf("Remove {name}", &[("name", &role.to_string())]))
                    .tooltip(t("Remove"))
                    .disabled(busy)
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(Beside {
                            what: What::User { roles, .. },
                            ..
                        }) = &mut this.beside
                        {
                            roles.remove(ix);
                            cx.notify();
                        }
                    }));
                h_flex()
                    .justify_between()
                    // A long name leaves room for the button.
                    .child(div().flex_1().min_w_0().truncate().child(role.to_string()))
                    .when(can_change, |row| row.child(remove))
            }))
            .when(roles.is_empty(), |this| {
                this.child(
                    div()
                        .text_color(cx.theme().muted_foreground)
                        .child(t("None yet")),
                )
            })
            .when(can_change, |this| {
                this.child(
                    h_flex()
                        .gap(px(8.))
                        .child(
                            Input::new(role_database)
                                .id("role-database")
                                .aria_label(t("Database of the role"))
                                .disabled(busy)
                                .flex_1(),
                        )
                        .child(
                            Button::new("add-role")
                                .outline()
                                .label(t("Add role"))
                                .dropdown_caret(true)
                                .disabled(busy || offered.is_empty() || database.is_empty())
                                .dropdown_menu(move |menu, _, _| {
                                    let menu = menu.scrollable(true).max_h(px(320.));
                                    offered.iter().fold(menu, |menu, name| {
                                        let view = view.clone();
                                        let role = RoleName {
                                            name: name.clone(),
                                            database: database.clone(),
                                        };
                                        let item = PopupMenuItem::new(name.clone());
                                        menu.item(item.on_click(move |_, _, cx| {
                                            view.update(cx, |this, cx| {
                                                if let Some(Beside {
                                                    what: What::User { roles, .. },
                                                    ..
                                                }) = &mut this.beside
                                                {
                                                    roles.push(role.clone());
                                                    cx.notify();
                                                }
                                            })
                                            .ok();
                                        }))
                                    })
                                }),
                        ),
                )
            })
            .into_any_element()
    }

    fn render_beside(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let beside = self.beside.as_ref()?;
        let can_change = self.can_change();
        let writing = self.writing.is_some();
        let fixed = !beside.is_new || writing;
        let on_roles = self.on_roles;
        let head = match beside.is_new {
            true if on_roles => t("New role").into(),
            true => t("New user").into(),
            false => beside.name.read(cx).value().to_string(),
        };
        let field = |name: &'static str, input: Input| {
            v_flex()
                .gap(px(6.))
                .child(name)
                .child(input.aria_label(name))
        };
        let place = if self.on_roles {
            t("Database")
        } else {
            t("Signs in at")
        };
        let outside = beside.database.read(cx).value().trim() == OUTSIDE;
        let fields = v_flex()
            .p(px(16.))
            .gap(px(14.))
            .child(field(
                t("Name"),
                Input::new(&beside.name).id("access-name").disabled(fixed),
            ))
            .child(field(
                place,
                Input::new(&beside.database)
                    .id("access-database")
                    .disabled(fixed),
            ));
        let middle = match &beside.what {
            What::User {
                password,
                roles,
                role_database,
                ..
            } => {
                let label = if beside.is_new {
                    t("Password")
                } else {
                    t("New password")
                };
                fields
                    .id("user-details")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    // Who signs in elsewhere has no password here.
                    .when(can_change && !outside, |this| {
                        this.child(field(
                            label,
                            Input::new(password)
                                .id("password")
                                .mask_toggle()
                                .disabled(writing),
                        ))
                    })
                    .child(self.render_roles(roles, role_database, cx))
                    .into_any_element()
            }
            What::Role { .. } if self.connection.is_shared() => {
                let text = t("An MQLens Server does not tell what a role may do.");
                let told = div()
                    .id("role-untold")
                    .role(Aria::Status)
                    .aria_label(text)
                    .test_support()
                    .text_color(cx.theme().muted_foreground)
                    .child(text);
                fields.flex_1().child(told).into_any_element()
            }
            What::Role { text, .. } => v_flex()
                .flex_1()
                .min_h_0()
                .child(fields.flex_none())
                .child(
                    div()
                        .id("role-text")
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .child(
                            Editor::new(text)
                                .readonly(!can_change || writing)
                                .bordered(false)
                                .aria_label(t("What the role may do"))
                                .font_family(cx.theme().mono_font_family.clone())
                                .h(relative(1.)),
                        ),
                )
                .into_any_element(),
        };
        let error = self.error.as_ref().map(|e| alert("access-error", e));
        Some(
            panel(cx)
                .size_full()
                .child(
                    bar(cx).justify_between().child(title(head)).child(
                        Button::new("close-access")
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
                .child(middle)
                .children(error.map(|error| div().flex_none().p(px(16.)).child(error)))
                .when(can_change && !beside.is_new, |this| {
                    let name = beside.name.read(cx).value();
                    this.child(
                        v_flex()
                            .flex_none()
                            .p(px(16.))
                            .gap(px(6.))
                            .child(match on_roles {
                                true => tf("To drop this role, type {name}.", &[("name", &name)]),
                                false => tf("To drop this user, type {name}.", &[("name", &name)]),
                            })
                            .child(
                                Input::new(&beside.typed)
                                    .id("confirm-access")
                                    .aria_label(t("Name to drop"))
                                    .disabled(writing),
                            ),
                    )
                })
                .when(can_change, |this| {
                    this.child(
                        h_flex()
                            .h(px(52.))
                            .flex_none()
                            .px(px(16.))
                            .gap(px(8.))
                            .justify_end()
                            .border_t_1()
                            .border_color(cx.theme().border)
                            .when(!beside.is_new, |this| {
                                this.child(
                                    Button::new("drop-access")
                                        .danger()
                                        .label(if on_roles {
                                            t("Drop role")
                                        } else {
                                            t("Drop user")
                                        })
                                        .disabled(!self.can_drop(cx))
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.drop_it(window, cx)
                                        })),
                                )
                            })
                            .child(
                                Button::new("save-access")
                                    .primary()
                                    .label(match beside.is_new {
                                        true if on_roles => t("Create role"),
                                        true => t("Create user"),
                                        false => t("Save changes"),
                                    })
                                    .loading(writing)
                                    .disabled(writing || !self.is_edited(cx))
                                    .on_click(
                                        cx.listener(|this, _, window, cx| this.save(window, cx)),
                                    ),
                            ),
                    )
                })
                .into_any_element(),
        )
    }
}

impl Render for UsersView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.summary();
        let failed = self.error.as_ref().filter(|_| self.beside.is_none());
        let unread = self
            .access
            .as_ref()
            .and_then(|access| access.unread.as_ref());
        let tab = |id: &'static str, name: &'static str, on_roles: bool| {
            Button::new(id)
                .ghost()
                .small()
                .label(name)
                .selected(self.on_roles == on_roles)
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.change(window, cx, move |this, window, cx| {
                        this.on_roles = on_roles;
                        this.beside = None;
                        this.done.clear();
                        this.show(window, cx);
                    })
                }))
        };
        let tabs = h_flex()
            .gap(px(4.))
            .child(tab("show-users", t("Users"), false))
            .child(tab("show-roles", t("Roles"), true));
        let new = if self.on_roles {
            t("New role")
        } else {
            t("New user")
        };
        let can_add = self.access.is_some() && self.can_change();
        let list =
            panel(cx)
                .flex_1()
                .min_w_0()
                .child(
                    bar(cx)
                        .justify_between()
                        .child(title(tf(
                            "Users and roles on {name}",
                            &[("name", &self.server)],
                        )))
                        .child(h_flex().flex_none().gap(px(12.)).child(tabs).when(
                            can_add,
                            |this| {
                                this.child(
                                    Button::new("add")
                                        .outline()
                                        .small()
                                        .icon(IconName::Plus)
                                        .label(new)
                                        .on_click(cx.listener(|this, _, window, cx| {
                                            this.change(window, cx, |this, window, cx| {
                                                this.open(None, window, cx)
                                            })
                                        })),
                                )
                            },
                        )),
                )
                .children(failed.map(|error| div().p(px(16.)).child(alert("access-failed", error))))
                .children(unread.map(|why| {
                    let why = format!("{} {why}", t("You may not see all of them."));
                    div().p(px(16.)).child(alert("access-unread", &why.into()))
                }))
                .when(self.access.is_some(), |this| {
                    this.child(
                        div().flex_none().px(px(16.)).py(px(10.)).child(
                            Input::new(&self.filter)
                                .id("access-filter")
                                .aria_label(t("Filter")),
                        ),
                    )
                })
                .child(
                    div().flex_1().min_h_0().children(
                        self.table
                            .as_ref()
                            .map(|(table, _)| DataTable::new(table).bordered(false)),
                    ),
                )
                .child(
                    h_flex()
                        .h(px(42.))
                        .flex_none()
                        .px(px(16.))
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(
                            div()
                                .id("access-summary")
                                .role(Aria::Status)
                                .aria_label(summary.clone())
                                .test_support()
                                .text_color(cx.theme().muted_foreground)
                                .child(summary),
                        ),
                );
        h_flex().size_full().gap(px(8.)).child(list).children(
            self.render_beside(cx)
                .map(|beside| div().w(px(420.)).flex_none().h_full().child(beside)),
        )
    }
}
