//! Bringing back what `mongodump` wrote, with `mongorestore`.

use crate::copy::CopyEvent;
use crate::dump::head;
use crate::engine;
use crate::language::{known, t, tf};
use crate::tasks::{State, Tasks, documents};
use crate::tools::Tool;
use crate::workspace::{alert, panel};
use gpui_kit::TestSupportExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, FontWeight, IntoElement, PathPromptOptions,
    Role, SharedString, Subscription, Task, Window, div, px, uniform_list,
};
use mqlens_core::connect::Connection;
use mqlens_core::dump::{Found, Kind, Pick, Restore, look};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::PathBuf;
use std::sync::Arc;

/// A database of the dump, or what is in one.
struct Line {
    /// Which database of the dump, and which item of it.
    database: usize,
    item: Option<usize>,
    /// What it will be called.
    name: Entity<InputState>,
    _typed: Subscription,
}

pub struct RestoreView {
    connection: Arc<Connection>,
    /// Which connection this is, for `CopyEvent`.
    ix: usize,
    server: SharedString,
    tool: Entity<Tool>,
    path: Entity<InputState>,
    found: Option<Arc<Found>>,
    lines: Vec<Line>,
    /// The lines with an item that will be restored.
    picked: BTreeSet<usize>,
    options: Restore,
    /// The names in each database here, once they are read.
    there: HashMap<String, Option<HashSet<String>>>,
    confirm: Entity<InputState>,
    error: Option<SharedString>,
    looking: Option<Task<()>>,
    tasks: Entity<Tasks>,
    /// The number of the task that was started last, while it runs.
    running: Option<usize>,
    task: Option<usize>,
    _changes: Vec<Subscription>,
}

impl EventEmitter<CopyEvent> for RestoreView {}

impl RestoreView {
    pub fn new(
        connection: Arc<Connection>,
        ix: usize,
        server: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let confirm = cx.new(|cx| InputState::new(window, cx));
        let path = cx.new(|cx| InputState::new(window, cx).placeholder(t("The path of a dump")));
        let tool = cx.new(|cx| Tool::of("mongorestore", &connection, cx));
        let tasks = Tasks::all(cx);
        let changes = vec![
            cx.observe(&tool, |_, _, cx| cx.notify()),
            cx.observe(&tasks, |this, tasks, cx| {
                let state = this.running.map(|task| tasks.read(cx).state(task));
                if state.is_some_and(|state| !matches!(state, Some((State::Running(_), _)))) {
                    this.running = None;
                    this.there.clear();
                    this.check(cx);
                }
                cx.notify();
            }),
            cx.subscribe_in(&path, window, |this, _, event, window, cx| {
                if matches!(event, InputEvent::Change) {
                    this.read(window, cx);
                }
            }),
            cx.subscribe(&confirm, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        Self {
            connection,
            ix,
            server,
            tool,
            path,
            found: None,
            lines: Vec::new(),
            picked: BTreeSet::new(),
            options: Restore {
                indexes: true,
                ..Restore::default()
            },
            there: HashMap::new(),
            confirm,
            error: None,
            looking: None,
            tasks,
            running: None,
            task: None,
            _changes: changes,
        }
    }

    fn browse(&mut self, folder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let chosen = cx.prompt_for_paths(PathPromptOptions {
            files: !folder,
            directories: folder,
            multiple: false,
            prompt: None,
        });
        cx.spawn_in(window, async move |this, cx| {
            let chosen = chosen.await;
            this.update_in(cx, |this, window, cx| {
                match chosen {
                    Ok(Ok(Some(paths))) => {
                        let path = paths
                            .first()
                            .map(|path| path.to_string_lossy().into_owned());
                        this.path.update(cx, |input, cx| {
                            input.set_value(path.unwrap_or_default(), window, cx)
                        });
                        this.read(window, cx);
                    }
                    Ok(Err(error)) => this.error = Some(error.to_string().into()),
                    // Nothing was chosen.
                    _ => {}
                }
                cx.notify();
            })
            .ok();
        })
        .detach();
    }

    /// Looks at what is in the dump at the path.
    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        (self.found, self.error, self.task, self.looking) = (None, None, None, None);
        self.lines.clear();
        self.picked.clear();
        self.options.users = false;
        cx.notify();
        let path = PathBuf::from(self.path.read(cx).value().trim());
        if path.as_os_str().is_empty() {
            return;
        }
        let read = engine::run(async move {
            tokio::task::spawn_blocking(move || look(&path))
                .await
                .map_err(|error| error.to_string())?
        });
        self.looking = Some(cx.spawn_in(window, async move |this, cx| {
            let found = read.await;
            this.update_in(cx, |this, window, cx| {
                match found {
                    Ok(found) => this.show(found, window, cx),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        }));
    }

    /// Starts with everything under its own name.
    fn show(&mut self, found: Found, window: &mut Window, cx: &mut Context<Self>) {
        for (database, one) in found.databases.iter().enumerate() {
            let line = self.line(database, None, &one.name, window, cx);
            self.lines.push(line);
            for (item, what) in one.items.iter().enumerate() {
                let line = self.line(database, Some(item), &what.name, window, cx);
                self.lines.push(line);
            }
        }
        let items = self.lines.iter().enumerate();
        self.picked = items
            .filter(|(_, line)| line.item.is_some())
            .map(|(at, _)| at)
            .collect();
        self.found = Some(Arc::new(found));
        self.there.clear();
        self.check(cx);
    }

    fn line(
        &self,
        database: usize,
        item: Option<usize>,
        name: &str,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Line {
        let name = cx.new(|cx| InputState::new(window, cx).default_value(name.to_string()));
        let typed = cx.subscribe(&name, |this, _, event: &InputEvent, cx| {
            if matches!(event, InputEvent::Change) {
                this.check(cx);
            }
        });
        Line {
            database,
            item,
            name,
            _typed: typed,
        }
    }

    fn picks(&self, cx: &App) -> Vec<Pick> {
        let Some(found) = &self.found else {
            return Vec::new();
        };
        let name = |line: &Line| line.name.read(cx).value().trim().to_string();
        let databases = self.lines.iter().filter(|line| line.item.is_none());
        let databases: Vec<_> = databases.map(name).collect();
        let picked = self.picked.iter().map(|at| &self.lines[*at]);
        let picks = picked.filter_map(|line| {
            let from = &found.databases[line.database];
            Some(Pick {
                from: (from.name.clone(), from.items[line.item?].name.clone()),
                to: (databases[line.database].clone(), name(line)),
            })
        });
        picks.collect()
    }

    /// Reads what is there in the databases it would go to.
    fn check(&mut self, cx: &mut Context<Self>) {
        // What was said is about something else now.
        self.error = None;
        if self.running.is_none() && !self.there.is_empty() {
            self.task = None;
        }
        let databases = self.picks(cx).into_iter().map(|pick| pick.to.0);
        let databases: HashSet<_> = databases.filter(|name| !name.is_empty()).collect();
        for database in databases {
            if self.there.contains_key(&database) {
                continue;
            }
            self.there.insert(database.clone(), None);
            let (connection, name) = (self.connection.clone(), database.clone());
            let read = engine::run(async move { connection.collections(&name).await });
            cx.spawn(async move |this, cx| {
                let read = read.await;
                this.update(cx, |this, cx| {
                    match read {
                        Ok(there) => {
                            let names = there.into_iter().map(|one| one.name).collect();
                            this.there.insert(database, Some(names));
                        }
                        // It is not known then, and nothing is dropped unknown.
                        Err(error) => this.error = Some(error.into()),
                    }
                    cx.notify();
                })
                .ok();
            })
            .detach();
        }
        cx.notify();
    }

    /// Which of `picks` are there already, unless that is not known yet.
    fn clashes<'a>(&self, picks: &'a [Pick]) -> Option<Vec<&'a Pick>> {
        let mut clashes = Vec::new();
        for pick in picks {
            // Something without a name yet clashes with nothing.
            if pick.to.0.is_empty() {
                continue;
            }
            if self.there.get(&pick.to.0)?.as_ref()?.contains(&pick.to.1) {
                clashes.push(pick);
            }
        }
        Some(clashes)
    }

    fn asks_for_name(&self) -> bool {
        self.connection.asks_for_name() && (self.options.drop || self.options.users)
    }

    fn is_ready(&self, picks: &[Pick], cx: &App) -> bool {
        self.running.is_none()
            && self.tool.read(cx).path().is_some()
            && (!picks.is_empty() || self.options.users)
            && (!self.options.drop || self.clashes(picks).is_some())
            && (!self.asks_for_name() || self.confirm.read(cx).value() == self.server)
    }

    fn start(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let picks = self.picks(cx);
        let (Some(tool), Some(found), true) = (
            self.tool.read(cx).path(),
            self.found.clone(),
            self.is_ready(&picks, cx),
        ) else {
            return;
        };
        let databases: BTreeSet<_> = picks.iter().map(|pick| pick.to.0.clone()).collect();
        let options = Restore {
            picks,
            ..self.options.clone()
        };
        let connection = self.connection.clone();
        let file = found.path.file_name().unwrap_or_default();
        let name = tf(
            "Restore {file} to {server}",
            &[("file", &*file.to_string_lossy()), ("server", &self.server)],
        );
        let task = self.tasks.update(cx, |tasks, cx| {
            tasks.start(name, None, None, cx, |tell| async move {
                let tell = |done| {
                    tell.send(done).ok();
                };
                let done = connection
                    .restore(&tool, &found, &options, true, &tell)
                    .await?;
                let Some(done) = done else {
                    return Ok(t("Restored. The MQLens Server does not tell how many documents, or whether some were refused.").into());
                };
                if done.refused == 0 {
                    return Ok(tf(
                        "{documents} restored",
                        &[("documents", &documents(done.documents))],
                    ));
                }
                let restored = match done.documents {
                    0 => t("No documents were restored").into(),
                    1 => t("1 document was restored").into(),
                    count => tf(
                        "{count} documents were restored",
                        &[("count", &count.to_string())],
                    ),
                };
                let refused = match done.refused {
                    1 => t("1 was refused").into(),
                    count => tf("{count} were refused", &[("count", &count.to_string())]),
                };
                let why = done.why.map(|why| {
                    format!(" {}", tf("The first: {why}", &[("why", &known(&why))]))
                });
                let why = why.unwrap_or_default();
                Err(tf(
                    "{restored} and {refused}.",
                    &[("restored", &*restored), ("refused", &*refused)],
                ) + &why)
            })
        });
        (self.task, self.running) = (Some(task), Some(task));
        for database in databases {
            cx.emit(CopyEvent::Started(task, self.ix, database));
        }
        // The next one is confirmed again.
        self.confirm
            .update(cx, |input, cx| input.set_value("", window, cx));
        cx.notify();
    }

    /// Picks one, or all of a database.
    fn pick(&mut self, at: usize, on: bool, cx: &mut Context<Self>) {
        for at in self.items_of(at) {
            match on {
                true => self.picked.insert(at),
                false => self.picked.remove(&at),
            };
        }
        self.check(cx);
    }

    /// The lines that go with the one at `at`: itself, or all of its database.
    fn items_of(&self, at: usize) -> Vec<usize> {
        let line = &self.lines[at];
        if line.item.is_some() {
            return vec![at];
        }
        let all = self.lines.iter().enumerate();
        let of_it = all.filter(|(_, one)| one.item.is_some() && one.database == line.database);
        of_it.map(|(at, _)| at).collect()
    }

    fn render_line(&self, at: usize, cx: &Context<Self>) -> AnyElement {
        let (line, Some(found)) = (&self.lines[at], &self.found) else {
            return div().into_any_element();
        };
        let database = &found.databases[line.database];
        let item = line.item.map(|item| &database.items[item]);
        let name = item.map_or(&database.name, |item| &item.name);
        let label = match item.map(|item| item.kind) {
            Some(Kind::View) => tf("{name} (view)", &[("name", name)]),
            Some(Kind::TimeSeries) => tf("{name} (time series)", &[("name", name)]),
            _ => name.clone(),
        };
        let items = self.items_of(at);
        let on = !items.is_empty() && items.iter().all(|at| self.picked.contains(at));
        let some = items.iter().any(|at| self.picked.contains(at));
        h_flex()
            .w_full()
            .h(px(38.))
            .px(px(16.))
            .gap(px(12.))
            .border_b_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .flex_1()
                    .min_w_0()
                    .overflow_hidden()
                    .when(item.is_some(), |part| part.pl(px(20.)))
                    .when(item.is_none(), |part| part.font_weight(FontWeight::MEDIUM))
                    .child(
                        Checkbox::new(("restore-pick", at))
                            .label(label)
                            .checked(on)
                            .disabled(items.is_empty())
                            .on_click(
                                cx.listener(move |this, on: &bool, _, cx| this.pick(at, *on, cx)),
                            ),
                    ),
            )
            .child(
                div().flex_1().min_w_0().child(
                    Input::new(&line.name)
                        .id(("restore-name", at))
                        .small()
                        .aria_label(tf("Restore {name} as", &[("name", name)]))
                        .disabled(!some)
                        .font_family(cx.theme().mono_font_family.clone()),
                ),
            )
            .into_any_element()
    }

    fn render_form(&self, picks: &[Pick], cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let check =
            |id: &'static str, name: SharedString, on: bool, set: fn(&mut Restore, bool)| {
                Checkbox::new(id)
                    .label(name)
                    .checked(on)
                    .on_click(cx.listener(move |this, on: &bool, _, cx| {
                        set(&mut this.options, *on);
                        this.check(cx);
                    }))
            };
        let browse = |id: &'static str, name: &'static str, folder: bool| {
            Button::new(id)
                .outline()
                .label(name)
                .on_click(cx.listener(move |this, _, window, cx| this.browse(folder, window, cx)))
        };
        let options = &self.options;
        let found = self.found.as_ref();
        let found = found.filter(|_| self.connection.may_look_into());
        let accounts = found.and_then(|found| {
            let database = found.databases.iter().find(|one| one.users)?;
            Some(match database.name.as_str() {
                "admin" => t("Users and roles of the whole server").to_string(),
                name => tf("Users and roles of {name}", &[("name", name)]),
            })
        });
        let warning = self.clashes(picks).filter(|clashes| !clashes.is_empty());
        let warning = warning.map(|clashes| {
            let count = clashes.len().to_string();
            let text: SharedString = if options.drop {
                let shown = clashes.iter().take(5);
                let mut names: Vec<_> = shown.map(|p| format!("{}.{}", p.to.0, p.to.1)).collect();
                if clashes.len() > 5 {
                    let more = (clashes.len() - 5).to_string();
                    names.push(tf("and {count} more", &[("count", &more)]));
                }
                let names = names.join(", ");
                match clashes.len() {
                    1 => tf(
                        "1 of them is there and will be dropped first: {names}.",
                        &[("names", &names)],
                    ),
                    _ => tf(
                        "{count} of them are there and will be dropped first: {names}.",
                        &[("count", &count), ("names", &names)],
                    ),
                }
            } else {
                match clashes.len() {
                    1 => t("1 of them is there already. Its documents stay, and one with an _id that is there is refused.").into(),
                    _ => tf(
                        "{count} of them are there already. Their documents stay, and one with an _id that is there is refused.",
                        &[("count", &count)],
                    ),
                }
            }
            .into();
            div()
                .id("restore-warning")
                .role(Role::Status)
                .aria_label(text.clone())
                .test_support()
                .text_color(match options.drop {
                    true => cx.theme().warning,
                    false => muted,
                })
                .child(text)
        });
        v_flex()
            .id("restore-form")
            .w(px(280.))
            .flex_none()
            .h_full()
            .overflow_y_scroll()
            .p(px(16.))
            .gap(px(12.))
            .border_r_1()
            .border_color(cx.theme().border)
            .child(
                Input::new(&self.path)
                    .id("restore-path")
                    .aria_label(t("Dump"))
                    .flex_none()
                    .font_family(cx.theme().mono_font_family.clone()),
            )
            .child(
                h_flex()
                    .flex_none()
                    .gap(px(8.))
                    .child(browse("restore-file", t("Choose an archive"), false))
                    .child(browse("restore-folder", t("Choose a folder"), true)),
            )
            .children(self.found.as_ref().map(|found| {
                let text = summary(found);
                div()
                    .id("restore-found")
                    .role(Role::Status)
                    .aria_label(text.clone())
                    .test_support()
                    .child(text)
            }))
            .when(self.found.is_some(), |form| {
                form.child(check(
                    "restore-drop",
                    t("Drop what is there first").into(),
                    options.drop,
                    |options, on| options.drop = on,
                ))
                .child(check(
                    "restore-indexes",
                    t("Restore indexes").into(),
                    options.indexes,
                    |options, on| options.indexes = on,
                ))
                .children(accounts.map(|name| {
                    check(
                        "restore-users",
                        name.into(),
                        options.users,
                        |options, on| options.users = on,
                    )
                }))
                .child(check(
                    "restore-order",
                    t("Keep the order of the documents").into(),
                    options.in_order,
                    |options, on| options.in_order = on,
                ))
                .child(check(
                    "restore-stop",
                    t("Stop at the first error").into(),
                    options.stop_on_error,
                    |options, on| options.stop_on_error = on,
                ))
                .child(check(
                    "restore-rules",
                    t("Do not check validation rules").into(),
                    options.skip_rules,
                    |options, on| options.skip_rules = on,
                ))
            })
            .children(warning)
            .when(self.found.is_some() && self.asks_for_name(), |form| {
                form.child(tf("Type {name} to confirm.", &[("name", &self.server)]))
                    .child(
                        Input::new(&self.confirm)
                            .id("restore-confirm")
                            .aria_label(t("Connection name")),
                    )
            })
    }

    fn render_lines(&self, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        if self.lines.is_empty() {
            return div()
                .flex_1()
                .min_w_0()
                .p(px(16.))
                .text_color(muted)
                .child(t("Choose what mongodump wrote to see what is in it."))
                .into_any_element();
        }
        let list = uniform_list(
            "restore-lines",
            self.lines.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|at| this.render_line(at, cx)).collect::<Vec<_>>()
            }),
        );
        v_flex()
            .flex_1()
            .min_w_0()
            .h_full()
            .child(
                h_flex()
                    .h(px(36.))
                    .flex_none()
                    .px(px(16.))
                    .gap(px(12.))
                    .text_color(muted)
                    .child(div().flex_1().child(t("In the dump")))
                    .child(div().flex_1().child(t("Restore as"))),
            )
            .child(list.flex_1())
            .into_any_element()
    }

    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        let error = match &state {
            _ if self.error.is_some() => self.error.as_ref(),
            Some((State::Failed(error), _)) => Some(error),
            _ => None,
        };
        if let Some(error) = error {
            return alert("restore-error", error).into_any_element();
        }
        let text: SharedString = match state {
            Some((_, status)) => status,
            None => format!(
                "{} {}",
                tf("Into {name}.", &[("name", &self.server)]),
                t("It goes on in the background.")
            )
            .into(),
        };
        div()
            .id("restore-status")
            .role(Role::Status)
            .aria_label(text.clone())
            .test_support()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    }
}

/// Such as `all.archive.gz, 1 database with 2 collections and 1 view`.
fn summary(found: &Found) -> SharedString {
    let items = found.databases.iter().flat_map(|one| &one.items);
    let views = items.clone().filter(|item| item.kind == Kind::View).count();
    let collections = match items.count() - views {
        1 => t("1 collection").into(),
        count => tf("{count} collections", &[("count", &count.to_string())]),
    };
    let file = found.path.file_name().unwrap_or_default().to_string_lossy();
    let databases = match found.databases.len() {
        1 => t("1 database").into(),
        count => tf("{count} databases", &[("count", &count.to_string())]),
    };
    let held = [("databases", &*databases), ("collections", &collections)];
    let held = match views {
        0 => tf("{databases} with {collections}", &held),
        1 => tf("{databases} with {collections} and 1 view", &held),
        views => tf(
            "{databases} with {collections} and {count} views",
            &[held[0], held[1], ("count", &views.to_string())],
        ),
    };
    format!("{file}, {held}").into()
}

impl Render for RestoreView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let ready = self.tool.read(cx).path().is_some();
        let close = Button::new("close-restore")
            .on_click(cx.listener(|_, _, _, cx| cx.emit(CopyEvent::Closed)));
        let name = tf("Restore to {name}", &[("name", &self.server)]);
        let picks = self.picks(cx);
        let dropped = match self.options.drop {
            true => self.clashes(&picks).map_or(0, |clashes| clashes.len()),
            false => 0,
        };
        let label = match (dropped, picks.len()) {
            (_, 0) => t("Restore").into(),
            (0, count) => tf("Restore {count}", &[("count", &count.to_string())]),
            (dropped, count) => tf(
                "Drop {dropped} and restore {count}",
                &[
                    ("dropped", &dropped.to_string()),
                    ("count", &count.to_string()),
                ],
            ),
        };
        panel(cx)
            .size_full()
            .child(head(close, name, &self.tool, cx))
            .when(!ready, |page| page.child(self.tool.clone()))
            .when(ready, |page| {
                page.child(
                    h_flex()
                        .flex_1()
                        .min_h_0()
                        .items_start()
                        .child(self.render_form(&picks, cx))
                        .child(self.render_lines(cx)),
                )
                .child(
                    h_flex()
                        .min_h(px(52.))
                        .flex_none()
                        .px(px(16.))
                        .py(px(8.))
                        .gap(px(16.))
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(div().flex_1().min_w_0().child(self.render_status(cx)))
                        .child(
                            Button::new("start-restore")
                                .primary()
                                .when(dropped > 0, |button| button.danger())
                                .label(label)
                                .disabled(!self.is_ready(&picks, cx))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.start(window, cx)),
                                ),
                        ),
                )
            })
    }
}
