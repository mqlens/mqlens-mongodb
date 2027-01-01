//! Copying collections to another database or connection.

use crate::document::Place;
use crate::engine;
use crate::language::{known, t, tf};
use crate::tasks::{State, Tasks, documents};
use crate::workspace::{alert, bar, both, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    radio::{Radio, RadioGroup},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, EventEmitter, IntoElement, Role, SharedString, Subscription,
    Task, Window, div, px, uniform_list,
};
use mqlens_core::connect::{Connection, Find};
use mqlens_core::copy::{Copied, Copy, There};
use mqlens_core::query_text::parse_filter;
use std::collections::{HashMap, HashSet};
use std::sync::Arc;

const THERE: [There; 3] = [There::Keep, There::Skip, There::Replace];

/// An open connection that can be written to.
pub struct Target {
    /// Its place among the connections.
    pub ix: usize,
    pub name: SharedString,
    pub connection: Arc<Connection>,
}

/// How many documents each collection has. Nothing for a view.
type Counts = HashMap<String, Option<u64>>;

pub struct CopyView {
    /// With a collection, only that one is copied, and can get another name.
    from: Place,
    /// What the database has, once known.
    here: Vec<(String, Option<u64>)>,
    left_out: HashSet<String>,
    targets: Vec<Target>,
    target: usize,
    /// What there is where it goes to, once known.
    there: Option<Counts>,
    database: Entity<InputState>,
    name: Entity<InputState>,
    filter: Entity<InputState>,
    /// The name typed to confirm.
    confirm: Entity<InputState>,
    existing: usize,
    indexes: bool,
    /// Why the one or the other side cannot be read.
    error: Option<SharedString>,
    tasks: Entity<Tasks>,
    /// The number of the task that was started last.
    task: Option<usize>,
    was_running: bool,
    _reading: Task<()>,
    _looking: Task<()>,
    _typed: Vec<Subscription>,
}

pub enum CopyEvent {
    /// The task adds to a database of the connection with this place.
    Started(usize, usize, String),
    Closed,
}

impl EventEmitter<CopyEvent> for CopyView {}

/// What `database` has, all of it or just the collection called `only`.
async fn counts(connection: &Connection, database: &str, only: &str) -> Result<Counts, String> {
    let mut counts = Counts::new();
    for one in connection.collections(database).await? {
        if one.name.starts_with("system.") || !only.is_empty() && one.name != only {
            continue;
        }
        let count = match one.collection_type.as_str() {
            "view" => None,
            _ => Some(
                connection
                    .count(database, &one.name, &Find::default())
                    .await?,
            ),
        };
        counts.insert(one.name, count);
    }
    Ok(counts)
}

impl CopyView {
    pub fn new(
        from: Place,
        targets: Vec<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let input =
            |text: &str, hint: &'static str, window: &mut Window, cx: &mut Context<Self>| {
                let text = text.to_string();
                cx.new(|cx| {
                    InputState::new(window, cx)
                        .placeholder(hint)
                        .default_value(text)
                })
            };
        let new = t("A new one, or one that is there");
        let database = input(&from.database, new, window, cx);
        let name = input(&from.collection, new, window, cx);
        let filter = input("", "{ field: value }", window, cx);
        let confirm = input("", "", window, cx);
        let tasks = Tasks::all(cx);
        let mut typed = vec![
            cx.observe(&tasks, |this, _, cx| {
                // What is there changes with it.
                let running = this.is_running(cx);
                if std::mem::replace(&mut this.was_running, running) && !running {
                    this.look(cx);
                }
                cx.notify();
            }),
            cx.subscribe(&database, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.there = None;
                    this.look(cx);
                }
            }),
        ];
        for input in [&name, &filter, &confirm] {
            typed.push(cx.subscribe(input, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.task = None;
                    cx.notify();
                }
            }));
        }
        let place = from.clone();
        let read = engine::run(async move {
            counts(&place.connection, &place.database, &place.collection).await
        });
        let reading = cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                match read {
                    Ok(counts) => {
                        this.here = counts.into_iter().collect();
                        this.here.sort();
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
        // Most copies go somewhere else.
        let elsewhere = |to: &Target| !Arc::ptr_eq(&to.connection, &from.connection);
        let target = targets.iter().position(elsewhere).unwrap_or(0);
        let mut this = Self {
            from,
            here: Vec::new(),
            left_out: HashSet::new(),
            targets,
            target,
            there: None,
            database,
            name,
            filter,
            confirm,
            existing: 0,
            indexes: true,
            error: None,
            tasks,
            task: None,
            was_running: false,
            _reading: reading,
            _looking: Task::ready(()),
            _typed: typed,
        };
        this.look(cx);
        this
    }

    /// Reads what there is where it goes to.
    fn look(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        let Some(target) = self.targets.get(self.target) else {
            return;
        };
        let (connection, database) = (target.connection.clone(), self.to_database(cx));
        if database.is_empty() {
            self._looking = Task::ready(());
            return;
        }
        let read = engine::run(async move { counts(&connection, &database, "").await });
        self._looking = cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                this.error = None;
                match read {
                    Ok(there) => this.there = Some(there),
                    Err(error) => {
                        this.there = None;
                        this.error = Some(error.into());
                    }
                }
                cx.notify();
            })
            .ok();
        });
    }

    fn to_database(&self, cx: &App) -> String {
        self.database.read(cx).value().trim().to_string()
    }

    /// What a collection is to be called.
    fn name_there(&self, name: &str, cx: &App) -> String {
        match self.from.collection.is_empty() {
            true => name.into(),
            false => self.name.read(cx).value().trim().to_string(),
        }
    }

    /// The collections to copy, with their new names.
    fn names(&self, cx: &App) -> Vec<(String, String)> {
        let ticked = |(name, _): &&(String, _)| !self.left_out.contains(name);
        let ticked = self.here.iter().filter(ticked);
        ticked
            .map(|(name, _)| (name.clone(), self.name_there(name, cx)))
            .collect()
    }

    /// Whether it would go where it comes from.
    fn goes_nowhere(&self, cx: &App) -> bool {
        let same = |to: &Target| Arc::ptr_eq(&to.connection, &self.from.connection);
        self.targets.get(self.target).is_some_and(same)
            && self.to_database(cx) == self.from.database
            && self.name_there(&self.from.collection, cx) == self.from.collection
    }

    /// Whether the name has to be typed, as documents may be lost.
    fn asks_for_name(&self, cx: &App) -> bool {
        let guarded = |to: &Target| to.connection.asks_for_name();
        // Until it is known what is there, anything may be.
        let is_there = |(_, name): &(String, String)| {
            let there = self.there.as_ref();
            there.is_none_or(|there| there.contains_key(name))
        };
        THERE[self.existing] == There::Replace
            && self.targets.get(self.target).is_some_and(guarded)
            && self.names(cx).iter().any(is_there)
    }

    fn is_running(&self, cx: &App) -> bool {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        matches!(state, Some((State::Running(_), _)))
    }

    fn copy(&self, cx: &App) -> Result<Copy, String> {
        let filter = parse_filter(&self.filter.read(cx).value());
        Ok(Copy {
            names: self.names(cx),
            there: THERE[self.existing],
            indexes: self.indexes,
            filter: filter.map_err(|error| both(t("Only documents matching"), &known(&error)))?,
        })
    }

    fn is_ready(&self, cx: &App) -> bool {
        let database = self.to_database(cx);
        let confirmed = !self.asks_for_name(cx) || self.confirm.read(cx).value() == database;
        let copy = self.copy(cx);
        let named = |copy: Copy| {
            !copy.names.is_empty() && copy.names.iter().all(|(_, name)| !name.is_empty())
        };
        copy.is_ok_and(named)
            && self.there.is_some()
            && !database.is_empty()
            && confirmed
            && !self.goes_nowhere(cx)
            && !self.is_running(cx)
    }

    fn start(&mut self, cx: &mut Context<Self>) {
        if !self.is_ready(cx) {
            return;
        }
        let Ok(copy) = self.copy(cx) else {
            return;
        };
        let (from, database) = (self.from.clone(), self.to_database(cx));
        let target = &self.targets[self.target];
        let (ix, to) = (target.ix, target.connection.clone());
        let what = match copy.names.as_slice() {
            [(name, _)] => format!("{}.{name}", from.database),
            names => tf(
                "{collections} from {database}",
                &[
                    ("collections", &collections(names.len())),
                    ("database", &from.database),
                ],
            ),
        };
        let name = tf(
            "Copy {what} to {database} on {connection}",
            &[
                ("what", &what),
                ("database", &database),
                ("connection", &target.name),
            ],
        );
        // Nobody knows how many the filter lets through.
        let total = copy.filter.is_empty().then(|| {
            let ticked = |(name, _): &&(String, _)| !self.left_out.contains(name);
            let counts = self.here.iter().filter(ticked);
            counts.filter_map(|(_, count)| *count).sum()
        });
        let into = database.clone();
        // What is there may change until its turn comes, so the engine asks too.
        let confirmed = self.confirm.read(cx).value() == database;
        let task = self.tasks.update(cx, |tasks, cx| {
            tasks.start(name, total, None, cx, |tell| async move {
                let tell = |done| {
                    tell.send(done).ok();
                };
                let copied =
                    from.connection
                        .copy(&from.database, &to, &into, &copy, confirmed, &tell);
                outcome(copied.await?)
            })
        });
        self.task = Some(task);
        self.was_running = true;
        cx.emit(CopyEvent::Started(task, ix, database));
        cx.notify();
    }

    fn choose(&mut self, target: usize, cx: &mut Context<Self>) {
        self.target = target;
        (self.there, self.task) = (None, None);
        self.look(cx);
    }

    fn render_target(&self, target: &Target, cx: &Context<Self>) -> impl IntoElement {
        let names: Vec<_> = self.targets.iter().map(|to| to.name.clone()).collect();
        let (view, chosen) = (cx.weak_entity(), self.target);
        let muted = cx.theme().muted_foreground;
        let part = |about: &'static str, control: AnyElement| {
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(5.))
                .child(div().text_color(muted).child(about))
                .child(control)
        };
        let connection = Button::new("copy-to")
            .outline()
            .w_full()
            .label(target.name.clone())
            .accessibility_label(format!("{}, {}", t("To"), target.name))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let names = names.iter().cloned().enumerate();
                names.fold(menu, |menu, (ix, name)| {
                    let view = view.clone();
                    let item = PopupMenuItem::new(name).checked(ix == chosen);
                    menu.item(item.on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| this.choose(ix, cx)).ok();
                    }))
                })
            });
        let database = Input::new(&self.database)
            .id("copy-database")
            .aria_label(t("Database"));
        h_flex()
            .flex_none()
            .gap(px(12.))
            .child(part(t("To"), connection.into_any_element()))
            .child(part(t("Database"), database.into_any_element()))
            .when(!self.from.collection.is_empty(), |row| {
                let name = Input::new(&self.name).id("copy-name").aria_label(t("Name"));
                row.child(part(t("Name"), name.into_any_element()))
            })
    }

    fn render_row(&self, ix: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let (name, count) = &self.here[ix];
        let ticked = !self.left_out.contains(name);
        let there = self.there.as_ref().map(|there| {
            let there = there.get(&self.name_there(name, cx));
            there.map(|count| count.map_or(t("A view").into(), documents))
        });
        let count = count.map_or(t("A view").into(), documents);
        let result = match &there {
            _ if !ticked => t("Left out"),
            _ if self.goes_nowhere(cx) => "",
            None => "",
            Some(None) => t("Creates it"),
            Some(Some(_)) => match THERE[self.existing] {
                There::Keep if self.here[ix].1.is_none() => t("Left as it is"),
                There::Keep => t("Adds what is new"),
                There::Skip => t("Left as it is"),
                There::Replace => t("Replaces it"),
            },
        };
        let there = there
            .flatten()
            .map(|there| tf("{documents} there", &[("documents", &there)]));
        let parts = [Some(name.clone()), Some(count.clone()), there.clone()];
        let mut parts: Vec<_> = parts.into_iter().flatten().collect();
        parts.push(result.into());
        let toggle = {
            let name = name.clone();
            cx.listener(move |this, ticked: &bool, _, cx| {
                match ticked {
                    true => this.left_out.remove(&name),
                    false => this.left_out.insert(name.clone()),
                };
                this.task = None;
                cx.notify();
            })
        };
        let muted = cx.theme().muted_foreground;
        let cell = |text: String| div().flex_1().min_w_0().truncate().child(text);
        h_flex()
            .id(("copy-row", ix))
            .role(Role::Row)
            .aria_label(parts.join(", "))
            .test_support()
            .w_full()
            .h(px(34.))
            .px(px(12.))
            .gap(px(12.))
            .border_b_1()
            .border_color(cx.theme().border)
            .when(!ticked, |row| row.text_color(muted))
            .child(
                div().flex_1().min_w_0().overflow_hidden().child(
                    match self.from.collection.is_empty() {
                        true => Checkbox::new(("copied", ix))
                            .checked(ticked)
                            .label(name.clone())
                            .on_click(toggle)
                            .into_any_element(),
                        false => div().truncate().child(name.clone()).into_any_element(),
                    },
                ),
            )
            .child(cell(count))
            .child(cell(there.unwrap_or_default()))
            .child(cell(result.into()))
    }

    fn render_list(&self, cx: &Context<Self>) -> AnyElement {
        if !self.from.collection.is_empty() {
            let rows = (0..self.here.len()).map(|ix| self.render_row(ix, cx));
            return v_flex().flex_1().children(rows).into_any_element();
        }
        let list = uniform_list(
            "copy-list",
            self.here.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|ix| this.render_row(ix, cx)).collect::<Vec<_>>()
            }),
        );
        let ticked = self.names(cx).len();
        let all = ticked == self.here.len();
        let toggle = cx.listener(move |this, _, _, cx| {
            let names = this.here.iter().map(|(name, _)| name.clone());
            this.left_out = names.filter(|_| all).collect();
            this.task = None;
            cx.notify();
        });
        v_flex()
            .flex_1()
            .min_h(px(120.))
            .gap(px(6.))
            .child(
                h_flex()
                    .justify_between()
                    .child(div().text_color(cx.theme().muted_foreground).child(tf(
                        "Collections, {picked} of {total}",
                        &[
                            ("picked", &ticked.to_string()),
                            ("total", &self.here.len().to_string()),
                        ],
                    )))
                    .child(
                        Button::new("copy-all")
                            .link()
                            .small()
                            .label(if all {
                                t("Select none")
                            } else {
                                t("Select all")
                            })
                            .on_click(toggle),
                    ),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .border_1()
                    .border_color(cx.theme().border)
                    .rounded(cx.theme().radius)
                    .overflow_hidden()
                    .child(list.size_full()),
            )
            .into_any_element()
    }

    fn render_options(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let mono = cx.theme().mono_font_family.clone();
        let existing = [
            t("Keep it, and add documents it does not have"),
            t("Leave it as it is"),
            t("Replace it"),
        ];
        let existing = existing
            .iter()
            .enumerate()
            .map(|(ix, name)| Radio::new(("there", ix)).label(*name));
        let existing = RadioGroup::vertical("copy-there")
            .flex_none()
            .selected_index(Some(self.existing))
            .children(existing)
            .on_click(cx.listener(|this, ix: &usize, _, cx| {
                this.existing = *ix;
                this.task = None;
                cx.notify();
            }));
        let indexes = Checkbox::new("copy-indexes")
            .label(t("Copy indexes"))
            .checked(self.indexes)
            .on_click(cx.listener(|this, checked: &bool, _, cx| {
                this.indexes = *checked;
                cx.notify();
            }));
        let filter = Input::new(&self.filter)
            .id("copy-filter")
            .aria_label("Only documents matching")
            .font_family(mono.clone());
        let database = self.to_database(cx);
        let confirm = self.asks_for_name(cx) && !database.is_empty();
        h_flex()
            .flex_none()
            .items_start()
            .gap(px(24.))
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(
                        div()
                            .text_color(muted)
                            .child(t("If a collection is there already")),
                    )
                    .child(existing)
                    .when(confirm, |part| {
                        part.child(tf("Type {name} to confirm.", &[("name", &database)]))
                            .child(
                                Input::new(&self.confirm)
                                    .id("copy-confirm")
                                    .aria_label(t("Database name"))
                                    .font_family(mono),
                            )
                    }),
            )
            .child(
                v_flex()
                    .flex_1()
                    .min_w_0()
                    .gap(px(8.))
                    .child(div().text_color(muted).child("Only documents matching"))
                    .child(filter)
                    .child(indexes),
            )
    }

    fn render_status(&self, cx: &Context<Self>) -> AnyElement {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        let error = match &state {
            Some((State::Failed(error), _)) => Some((*error).clone()),
            _ => self
                .error
                .clone()
                .or_else(|| self.copy(cx).err().map(Into::into)),
        };
        if let Some(error) = error {
            return alert("copy-error", &error).into_any_element();
        }
        let text: SharedString = match state {
            Some((_, status)) => status,
            None if self.goes_nowhere(cx) => match self.from.collection.is_empty() {
                true => t("This is where it comes from. Change the database.").into(),
                false => t("This is where it comes from. Change the database or the name.").into(),
            },
            None => t("It goes on in the background.").into(),
        };
        div()
            .id("copy-status")
            .role(Role::Status)
            .aria_label(text.clone())
            .test_support()
            .text_color(cx.theme().muted_foreground)
            .child(text)
            .into_any_element()
    }
}

fn collections(count: usize) -> String {
    match count {
        1 => t("1 collection").into(),
        _ => tf("{count} collections", &[("count", &count.to_string())]),
    }
}

/// What became of the collections, in words. An error if some are missing.
fn outcome(copied: Copied) -> Result<String, String> {
    let mut parts = Vec::new();
    if copied.collections > 0 {
        parts.push(tf(
            "{collections} copied",
            &[("collections", &collections(copied.collections as usize))],
        ));
        parts.push(tf(
            "{documents} added",
            &[("documents", &documents(copied.added))],
        ));
    }
    if copied.kept > 0 {
        parts.push(tf(
            "{count} there already",
            &[("count", &copied.kept.to_string())],
        ));
    }
    match copied.indexes {
        0 => {}
        1 => parts.push(t("1 index").into()),
        count => parts.push(tf("{count} indexes", &[("count", &count.to_string())])),
    }
    match copied.expiring {
        0 => {}
        1 => parts.push(t("1 index left out, as it deletes old documents").into()),
        count => parts.push(tf(
            "{count} indexes left out, as they delete old documents",
            &[("count", &count.to_string())],
        )),
    }
    if !copied.left.is_empty() {
        parts.push(tf(
            "{count} left as is",
            &[("count", &copied.left.len().to_string())],
        ));
    }
    let done = parts.join(", ");
    if copied.failed.is_empty() {
        return Ok(done);
    }
    let failed = copied.failed.iter();
    let failed = failed.map(|(name, why)| {
        tf(
            "{name} was not copied: {why}",
            &[("name", name), ("why", why)],
        )
    });
    let done = (!done.is_empty()).then(|| format!("{done}."));
    Err(failed.chain(done).collect::<Vec<_>>().join(" "))
}

impl Render for CopyView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let from = match self.from.collection.is_empty() {
            true => self.from.database.clone(),
            false => self.from.to_string(),
        };
        let page = panel(cx).size_full().child(
            bar(cx)
                .child(
                    Button::new("close-copy")
                        .ghost()
                        .small()
                        .icon(IconName::ArrowLeft)
                        .accessibility_label(t("Back"))
                        .tooltip(t("Back"))
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(CopyEvent::Closed))),
                )
                .child(title(tf("Copy {name}", &[("name", &from)]))),
        );
        let Some(target) = self.targets.get(self.target) else {
            let note = t(
                "Connect to where it should go first. It has to be a connection that is not read-only.",
            );
            return page.child(
                div()
                    .id("copy-note")
                    .role(Role::Status)
                    .aria_label(note)
                    .test_support()
                    .p(px(16.))
                    .text_color(cx.theme().muted_foreground)
                    .child(note),
            );
        };
        page.child(
            v_flex()
                .flex_1()
                .min_h_0()
                .p(px(16.))
                .gap(px(18.))
                .child(self.render_target(target, cx))
                .child(self.render_list(cx))
                .child(self.render_options(cx)),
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
                    Button::new("start-copy")
                        .primary()
                        .icon(IconName::Copy)
                        .label(tf(
                            "Copy {name}",
                            &[("name", &collections(self.names(cx).len()))],
                        ))
                        .disabled(!self.is_ready(cx))
                        .on_click(cx.listener(|this, _, _, cx| this.start(cx))),
                ),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outcome_is_told_in_words() {
        let mut copied = Copied {
            left: vec!["a".into()],
            collections: 1,
            expiring: 1,
            ..Default::default()
        };
        let told = "1 collection copied, 0 documents added, 1 index left out, as it deletes old documents, 1 left as is";
        assert_eq!(outcome(copied.clone()).unwrap(), told);
        (copied.collections, copied.expiring) = (0, 0);
        copied.failed = vec![("b".into(), "No.".into())];
        let told = outcome(copied.clone()).unwrap_err();
        assert_eq!(told, "b was not copied: No. 1 left as is.");
        copied.left.clear();
        assert_eq!(outcome(copied).unwrap_err(), "b was not copied: No.");
    }
}
