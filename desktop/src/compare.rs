//! Comparing two collections, and taking the differences over.

use crate::copy::Target;
use crate::diff;
use crate::document::Place;
use crate::engine;
use crate::tasks::{State, Tasks, documents};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    checkbox::Checkbox,
    diff::{Diff, DiffHunkSeparator, DiffState},
    h_flex,
    input::{Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    switch::Switch,
    tag::Tag,
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EventEmitter, FocusHandle, IntoElement, KeyDownEvent, Pixels, Role,
    ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle, Window, div, px,
    uniform_list,
};
use mqlens_core::compare::{Choice, Comparison, Counts, Kind, Request, Side, Synced, compare};
use mqlens_core::connect::Connection;
use mqlens_core::query_text::{parse_filter, to_text};
use std::sync::Arc;
use tokio::sync::mpsc::unbounded_channel;

const ROW: Pixels = px(34.);
const TABS: [(&str, Option<Kind>); 4] = [
    ("Differences", None),
    ("Changed", Some(Kind::Changed)),
    ("Only in source", Some(Kind::Added)),
    ("Only in target", Some(Kind::Removed)),
];

pub struct Closed;

impl EventEmitter<Closed> for CompareView {}

pub struct CompareView {
    this: Place,
    this_name: SharedString,
    /// The connections that are open, and the one of the other collection.
    targets: Vec<Target>,
    target: usize,
    databases: Vec<String>,
    database: Option<String>,
    collections: Vec<String>,
    collection: Option<String>,
    /// Whether the differences go into this collection, and not into the other.
    into_this: bool,
    key: Entity<InputState>,
    filter: Entity<InputState>,
    ignore: Entity<InputState>,
    options: bool,
    /// How many documents were read, while comparing.
    comparing: Option<(u64, Task<()>)>,
    comparison: Option<Arc<Comparison>>,
    tab: usize,
    find: Entity<InputState>,
    /// The differences on show, by their place in the comparison.
    shown: Vec<usize>,
    choice: Choice,
    /// The name typed to confirm.
    confirm: Entity<InputState>,
    selected: Option<usize>,
    scroll: UniformListScrollHandle,
    focus: FocusHandle,
    /// Both documents of the selected difference, and what they are called.
    beside: Option<(SharedString, Entity<DiffState>)>,
    error: Option<SharedString>,
    tasks: Entity<Tasks>,
    /// The number of the task that writes this comparison's differences.
    task: Option<usize>,
    _looking: Task<()>,
    _opening: Task<()>,
    _typed: Vec<Subscription>,
}

impl CompareView {
    /// Compares `this`, on the connection with the place `ix`.
    pub fn new(
        this: Place,
        ix: usize,
        targets: Vec<Target>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let mut input = |text: &'static str, hint: &'static str, cx: &mut Context<Self>| {
            cx.new(|cx| {
                InputState::new(window, cx)
                    .placeholder(hint)
                    .default_value(text)
            })
        };
        let key = input("_id", "_id", cx);
        let filter = input("", "{ field: value }", cx);
        let ignore = input("", "updatedAt, meta.version", cx);
        let find = input("", "Find a document", cx);
        let confirm = input("", "", cx);
        let tasks = Tasks::all(cx);
        let mut typed = vec![
            cx.observe(&tasks, |_, _, cx| cx.notify()),
            cx.subscribe(&find, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.show(cx);
                }
            }),
            cx.subscribe(&confirm, |_, _, _: &InputEvent, cx| cx.notify()),
        ];
        for input in [&key, &filter, &ignore] {
            typed.push(cx.subscribe(input, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.reset(cx);
                }
            }));
        }
        let this_name = targets.iter().find(|one| one.ix == ix);
        let this_name = this_name.map(|one| one.name.clone()).unwrap_or_default();
        // The same collection somewhere else is the likely one.
        let target = targets.iter().position(|one| one.ix != ix).unwrap_or(0);
        let mut view = Self {
            this,
            this_name,
            targets,
            target,
            databases: Vec::new(),
            database: None,
            collections: Vec::new(),
            collection: None,
            into_this: false,
            key,
            filter,
            ignore,
            options: false,
            comparing: None,
            comparison: None,
            tab: 0,
            find,
            shown: Vec::new(),
            choice: Choice::default(),
            confirm,
            selected: None,
            scroll: UniformListScrollHandle::new(),
            focus: cx.focus_handle(),
            beside: None,
            error: None,
            tasks,
            task: None,
            _looking: Task::ready(()),
            _opening: Task::ready(()),
            _typed: typed,
        };
        view.look(cx);
        view
    }

    /// Lets go of a comparison that is about something else now.
    fn reset(&mut self, cx: &mut Context<Self>) {
        (self.comparing, self.comparison) = (None, None);
        (self.error, self.task) = (None, None);
        self.show(cx);
    }

    /// Reads which databases and collections there are to choose from.
    fn look(&mut self, cx: &mut Context<Self>) {
        self.reset(cx);
        self.collection = None;
        self.collections.clear();
        let Some(target) = self.targets.get(self.target) else {
            return;
        };
        let connection = target.connection.clone();
        let wanted = self.database.clone();
        let wanted = wanted.unwrap_or_else(|| self.this.database.clone());
        let read = engine::run(async move {
            let databases = connection.databases().await?;
            let database = databases.contains(&wanted).then_some(wanted);
            let mut collections = Vec::new();
            if let Some(database) = &database {
                let all = connection.collections(database).await?;
                collections = all.into_iter().map(|one| one.name).collect();
                collections.retain(|name| !name.starts_with("system."));
                collections.sort();
            }
            Ok::<_, String>((databases, database, collections))
        });
        self._looking = cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                match read {
                    Ok((databases, database, collections)) => {
                        this.databases = databases;
                        this.database = database;
                        this.collections = collections;
                        let same = this.this.collection.clone();
                        this.collection = Some(same).filter(|same| {
                            this.collections.contains(same) && !this.is_itself(same)
                        });
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
    }

    /// Whether the other collection would be this one.
    fn is_itself(&self, collection: &str) -> bool {
        let target = &self.targets[self.target];
        Arc::ptr_eq(&target.connection, &self.this.connection)
            && self.database.as_ref() == Some(&self.this.database)
            && collection == self.this.collection
    }

    /// What to compare, unless that is not known yet.
    fn request(&self, cx: &App) -> Option<Result<Request, String>> {
        let (this, target) = (&self.this, self.targets.get(self.target)?);
        let ours = Side {
            connection: this.connection.clone(),
            database: this.database.clone(),
            collection: this.collection.clone(),
        };
        let theirs = Side {
            connection: target.connection.clone(),
            database: self.database.clone()?,
            collection: self.collection.clone()?,
        };
        let (source, target) = match self.into_this {
            true => (theirs, ours),
            false => (ours, theirs),
        };
        let text = |input: &Entity<InputState>| input.read(cx).value().to_string();
        let ignore = text(&self.ignore);
        Some(match parse_filter(&text(&self.filter)) {
            Ok(filter) => Ok(Request {
                source,
                target,
                key: text(&self.key),
                filter,
                ignore: ignore.split(',').map(str::to_string).collect(),
            }),
            Err(error) => Err(format!("Only documents matching. {error}")),
        })
    }

    fn compare(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(Ok(request)) = self.request(cx) else {
            return;
        };
        if self.is_syncing(cx) {
            return;
        }
        self.reset(cx);
        self.confirm
            .update(cx, |input, cx| input.set_value("", window, cx));
        let (tell, mut told) = unbounded_channel();
        let work = engine::run(async move {
            let tell = |read| {
                tell.send(read).ok();
            };
            compare(request, &tell).await
        });
        let task = cx.spawn(async move |this, cx| {
            // Ends with the work, which holds the other end.
            while let Some(count) = told.recv().await {
                this.update(cx, |this, cx| {
                    if let Some((read, _)) = &mut this.comparing {
                        *read = count;
                    }
                    cx.notify();
                })
                .ok();
            }
            let compared = work.await;
            this.update(cx, |this, cx| {
                match compared {
                    Ok(comparison) => {
                        this.comparison = Some(Arc::new(comparison));
                        // Nothing is deleted unless that is asked for.
                        this.choice = Choice {
                            insert: true,
                            update: true,
                            ..Default::default()
                        };
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                this.show(cx);
                this.comparing = None;
            })
            .ok();
        });
        self.comparing = Some((0, task));
        cx.notify();
    }

    /// Lists the differences of the tab that match what is looked for.
    fn show(&mut self, cx: &mut Context<Self>) {
        let wanted = self.find.read(cx).value().trim().to_lowercase();
        let kind = TABS[self.tab].1;
        let all = self.comparison.iter().flat_map(|one| &one.differences);
        let matches = all.enumerate().filter(|(_, one)| {
            kind.is_none_or(|kind| one.kind() == kind)
                && (wanted.is_empty() || one.name().to_lowercase().contains(&wanted))
        });
        self.shown = matches.map(|(ix, _)| ix).collect();
        if self.selected.is_none_or(|ix| !self.shown.contains(&ix)) {
            (self.selected, self.beside) = (None, None);
            self._opening = Task::ready(());
        }
        cx.notify();
    }

    /// Opens both documents of a difference below the list.
    fn open(&mut self, ix: usize, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison.clone() else {
            return;
        };
        (self.selected, self.beside) = (Some(ix), None);
        let read = engine::run(async move {
            let (source, target) = comparison.open(ix).await?;
            let name = comparison.differences[ix].name();
            let text = |document: &Option<_>| document.as_ref().map(to_text);
            let (source, target) = (text(&source), text(&target));
            let what = match (&source, &target) {
                (Some(_), Some(_)) => "target and source side by side",
                (Some(_), None) => "only in source",
                (None, Some(_)) => "only in target",
                (None, None) => return Err("This document was deleted since.".into()),
            };
            let (before, after) = (target.unwrap_or_default(), source.unwrap_or_default());
            let file = diff::between(&before, &after);
            let lines = match diff::differing(&file) {
                0 => "no line differs".into(),
                1 => "1 line differs".into(),
                count => format!("{count} lines differ"),
            };
            Ok((format!("{name}, {what}, {lines}"), file))
        });
        self._opening = cx.spawn(async move |this, cx| {
            let read = read.await;
            this.update(cx, |this, cx| {
                match read {
                    Ok((name, file)) => this.beside = Some((name.into(), diff::state(file, cx))),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    /// Whether differences of this kind are to be written.
    fn is_chosen(&self, kind: Kind) -> bool {
        match kind {
            Kind::Added => self.choice.insert,
            Kind::Changed => self.choice.update,
            Kind::Removed => self.choice.delete,
        }
    }

    fn is_syncing(&self, cx: &App) -> bool {
        let tasks = self.tasks.read(cx);
        let state = self.task.and_then(|task| tasks.state(task));
        matches!(state, Some((State::Running(_), _)))
    }

    /// How many documents would be inserted, updated and deleted.
    fn chosen(&self) -> [u64; 3] {
        let mut chosen = [0; 3];
        let all = self.comparison.iter().flat_map(|one| &one.differences);
        for (ix, one) in all.enumerate() {
            if self.is_chosen(one.kind()) && !self.choice.left_out.contains(&ix) {
                chosen[one.kind() as usize] += 1;
            }
        }
        chosen
    }

    /// Where the differences go: the connection, its name and the collection's.
    fn written_to(&self) -> Option<(&Connection, &SharedString, &str)> {
        if self.into_this {
            let this = &self.this;
            return Some((&this.connection, &self.this_name, &this.collection));
        }
        let target = self.targets.get(self.target)?;
        Some((&target.connection, &target.name, self.collection.as_ref()?))
    }

    /// The name to type first, where documents may be lost.
    fn asked(&self) -> Option<&str> {
        let (connection, _, name) = self.written_to()?;
        let [_, updates, deletes] = self.chosen();
        let asks = deletes > 0 || updates > 0 && connection.asks_for_name();
        asks.then_some(name)
    }

    fn is_confirmed(&self, cx: &App) -> bool {
        let typed = self.confirm.read(cx).value();
        self.written_to().is_some_and(|(_, _, name)| typed == name)
    }

    fn can_sync(&self, cx: &App) -> bool {
        // Once written, the list is about what was.
        self.task.is_none()
            && self.chosen() != [0; 3]
            && self
                .written_to()
                .is_some_and(|(connection, ..)| !connection.is_read_only())
            && (self.asked().is_none() || self.is_confirmed(cx))
    }

    fn sync(&mut self, cx: &mut Context<Self>) {
        let Some(comparison) = self.comparison.clone().filter(|_| self.can_sync(cx)) else {
            return;
        };
        let Some((_, connection, _)) = self.written_to() else {
            return;
        };
        let name = match self.into_this {
            true => self.this.to_string(),
            false => format!(
                "{}.{}",
                self.database.as_deref().unwrap_or_default(),
                self.collection.as_deref().unwrap_or_default()
            ),
        };
        let name = format!("Sync into {name} on {connection}");
        let (choice, confirmed) = (self.choice.clone(), self.is_confirmed(cx));
        let total = self.chosen().iter().sum();
        let task = self.tasks.update(cx, |tasks, cx| {
            tasks.start(name, Some(total), None, cx, |tell| async move {
                let tell = |done| {
                    tell.send(done).ok();
                };
                outcome(comparison.sync(&choice, confirmed, &tell).await?)
            })
        });
        self.task = Some(task);
        cx.notify();
    }

    /// A list to choose one of `names` from.
    fn picker(
        &self,
        id: &'static str,
        about: &'static str,
        chosen: Option<SharedString>,
        names: Vec<SharedString>,
        choose: fn(&mut Self, usize, &mut Context<Self>),
        cx: &Context<Self>,
    ) -> impl IntoElement + use<> {
        let view = cx.weak_entity();
        let label = chosen.unwrap_or_else(|| about.into());
        Button::new(id)
            .outline()
            .flex_1()
            .min_w_0()
            .accessibility_label(format!("{about}, {label}"))
            .label(label)
            .dropdown_caret(true)
            .disabled(names.is_empty())
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                let names = names.iter().cloned().enumerate();
                names.fold(menu, |menu, (ix, name)| {
                    let view = view.clone();
                    menu.item(PopupMenuItem::new(name).on_click(move |_, _, cx| {
                        view.update(cx, |this, cx| choose(this, ix, cx)).ok();
                    }))
                })
            })
    }

    fn render_sides(&self, cx: &Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let (ours, theirs) = match self.into_this {
            true => ("Target", "Source"),
            false => ("Source", "Target"),
        };
        let about =
            move |about: &'static str| div().w(px(56.)).flex_none().text_color(muted).child(about);
        let this = format!("{}, {}", self.this_name, self.this);
        let this = h_flex().h(px(32.)).gap(px(12.)).child(about(ours)).child(
            div()
                .id("compare-this")
                .role(Role::Status)
                .aria_label(format!("{ours}, {this}"))
                .test_support()
                .flex_1()
                .min_w_0()
                .truncate()
                .child(this),
        );
        let shared = |names: &[String]| names.iter().map(SharedString::from).collect::<Vec<_>>();
        let other = h_flex()
            .gap(px(8.))
            .child(div().mr(px(4.)).child(about(theirs)))
            .child(self.picker(
                "compare-connection",
                "Connection",
                self.targets.get(self.target).map(|one| one.name.clone()),
                self.targets.iter().map(|one| one.name.clone()).collect(),
                |this, ix, cx| {
                    (this.target, this.database) = (ix, None);
                    this.look(cx);
                },
                cx,
            ))
            .child(self.picker(
                "compare-database",
                "Database",
                self.database.as_ref().map(Into::into),
                shared(&self.databases),
                |this, ix, cx| {
                    this.database = this.databases.get(ix).cloned();
                    this.look(cx);
                },
                cx,
            ))
            .child(self.picker(
                "compare-collection",
                "Collection",
                self.collection.as_ref().map(Into::into),
                shared(&self.collections),
                |this, ix, cx| {
                    this.collection = this.collections.get(ix).cloned();
                    this.reset(cx);
                },
                cx,
            ));
        let sides = v_flex().flex_1().min_w_0().gap(px(8.));
        let sides = match self.into_this {
            true => sides.child(other).child(this),
            false => sides.child(this).child(other),
        };
        h_flex().gap(px(12.)).child(sides).child(
            Button::new("compare-swap")
                .ghost()
                .icon(IconName::ArrowUpDown)
                .accessibility_label("Swap source and target")
                .tooltip("Swap source and target")
                .disabled(self.is_syncing(cx))
                .on_click(cx.listener(|this, _, _, cx| {
                    this.into_this = !this.into_this;
                    this.reset(cx);
                })),
        )
    }

    fn render_options(&self, cx: &Context<Self>) -> impl IntoElement {
        let (muted, mono) = (
            cx.theme().muted_foreground,
            cx.theme().mono_font_family.clone(),
        );
        let field = move |id: &'static str, about: &'static str, input: &Entity<InputState>| {
            let input = Input::new(input).id(id).aria_label(about);
            v_flex()
                .flex_1()
                .min_w_0()
                .gap(px(5.))
                .child(div().text_color(muted).child(about))
                .child(input.font_family(mono.clone()))
        };
        h_flex()
            .gap(px(12.))
            .child(field("compare-key", "Match by", &self.key))
            .child(field("compare-ignore", "Ignore fields", &self.ignore))
            .child(field(
                "compare-filter",
                "Only documents matching",
                &self.filter,
            ))
    }

    fn status(&self, cx: &App) -> Result<SharedString, SharedString> {
        if let Some(error) = &self.error {
            return Err(error.clone());
        }
        let request = self.request(cx);
        if let Some(Err(error)) = &request {
            return Err(error.into());
        }
        let tasks = self.tasks.read(cx);
        if let Some((state, status)) = self.task.and_then(|task| tasks.state(task)) {
            return match state {
                State::Failed(error) => Err(error.clone()),
                State::Running(_) => Ok(status),
                _ => Ok(format!("{status}. Compare again to see what is left.").into()),
            };
        }
        Ok(match (&self.comparing, &self.comparison) {
            (Some((read, _)), _) => format!("{} read", documents(*read)).into(),
            (None, Some(comparison)) => differences(&comparison.counts).into(),
            _ if request.is_none() => "Choose the collection to compare with.".into(),
            _ => "Nothing is written until you sync.".into(),
        })
    }

    fn render_status(&self, cx: &Context<Self>) -> impl IntoElement {
        let status = match self.status(cx) {
            Err(error) => alert("compare-error", &error).into_any_element(),
            Ok(text) => div()
                .id("compare-status")
                .role(Role::Status)
                .aria_label(text.clone())
                .test_support()
                .text_color(cx.theme().muted_foreground)
                .child(text)
                .into_any_element(),
        };
        let button = match (&self.comparing, &self.comparison) {
            (Some(_), _) => Button::new("stop-compare")
                .outline()
                .label("Stop")
                .on_click(cx.listener(|this, _, _, cx| this.reset(cx))),
            (None, compared) => Button::new("start-compare")
                .when(compared.is_none(), |button| button.primary())
                .when(compared.is_some(), |button| button.outline())
                .label(if compared.is_some() {
                    "Compare again"
                } else {
                    "Compare"
                })
                .disabled(!matches!(self.request(cx), Some(Ok(_))) || self.is_syncing(cx))
                .on_click(cx.listener(|this, _, window, cx| this.compare(window, cx))),
        };
        h_flex()
            .gap(px(8.))
            .child(div().flex_1().min_w_0().child(status))
            .child(
                Button::new("compare-options")
                    .ghost()
                    .icon(IconName::Settings2)
                    .accessibility_label("Options")
                    .tooltip("Options")
                    .selected(self.options)
                    .on_click(cx.listener(|this, _, _, cx| {
                        this.options = !this.options;
                        cx.notify();
                    })),
            )
            .child(button)
    }

    fn render_row(&self, row: usize, cx: &Context<Self>) -> impl IntoElement + use<> {
        let ix = self.shown[row];
        let one = self.comparison.as_ref().map(|all| &all.differences[ix]);
        let (name, kind, fields) = match one {
            Some(one) => (one.name(), one.kind(), one.fields().join(", ")),
            None => (String::new(), Kind::Changed, String::new()),
        };
        let (what, tag) = match kind {
            Kind::Added => ("Only in source", Tag::success().outline()),
            Kind::Changed => ("Changed", Tag::warning().outline()),
            Kind::Removed => ("Only in target", Tag::danger().outline()),
        };
        let fields = match kind {
            Kind::Changed => fields,
            _ => "Whole document".into(),
        };
        let chosen = self.is_chosen(kind);
        let ticked = Checkbox::new(("difference-chosen", row))
            .accessibility_label(format!("Sync {name}"))
            .checked(chosen && !self.choice.left_out.contains(&ix))
            .disabled(!chosen || self.task.is_some())
            .on_click(cx.listener(move |this, ticked: &bool, _, cx| {
                // It does not open the document.
                cx.stop_propagation();
                match ticked {
                    true => this.choice.left_out.remove(&ix),
                    false => this.choice.left_out.insert(ix),
                };
                cx.notify();
            }));
        let mono = cx.theme().mono_font_family.clone();
        h_flex()
            .id(("difference", row))
            .role(Role::Row)
            .aria_label(format!("{name}, {what}, {fields}"))
            .aria_selected(self.selected == Some(ix))
            .test_support()
            .w_full()
            .h(ROW)
            .px(px(12.))
            .gap(px(12.))
            .border_b_1()
            .border_color(cx.theme().border)
            .when(self.selected == Some(ix), |row| row.bg(cx.theme().accent))
            .on_click(cx.listener(move |this, _, _, cx| this.open(ix, cx)))
            .child(ticked)
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .font_family(mono.clone())
                    .child(name),
            )
            .child(h_flex().w(px(120.)).flex_none().child(tag.child(what)))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .truncate()
                    .when(kind == Kind::Changed, |fields| fields.font_family(mono))
                    .child(fields),
            )
    }

    /// Selects the row before or after the selected one.
    fn step(&mut self, down: bool, cx: &mut Context<Self>) {
        let at = self.shown.iter().position(|ix| Some(*ix) == self.selected);
        let to = match (at, down) {
            (None, _) => 0,
            (Some(at), true) => at + 1,
            (Some(at), false) => at.saturating_sub(1),
        };
        if let Some(ix) = self.shown.get(to) {
            self.scroll.scroll_to_item(to, ScrollStrategy::Nearest);
            self.open(*ix, cx);
        }
    }

    fn render_list(&self, comparison: &Comparison, cx: &Context<Self>) -> impl IntoElement {
        let counts = &comparison.counts;
        let counts = [
            counts.added + counts.changed + counts.removed,
            counts.changed,
            counts.added,
            counts.removed,
        ];
        let tabs = TABS.iter().zip(counts).enumerate();
        let tabs = tabs.map(|(ix, ((name, _), count))| {
            Button::new(("compare-tab", ix))
                .ghost()
                .small()
                .label(format!("{name}, {count}"))
                .selected(self.tab == ix)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.tab = ix;
                    this.show(cx);
                }))
        });
        let list = uniform_list(
            "compare-list",
            self.shown.len(),
            cx.processor(|this, range: std::ops::Range<usize>, _, cx| {
                range.map(|ix| this.render_row(ix, cx)).collect::<Vec<_>>()
            }),
        );
        let find = Input::new(&self.find).id("compare-find").small();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .flex_1()
            .min_w_0()
            .min_h_0()
            .child(
                h_flex()
                    .flex_none()
                    .flex_wrap()
                    .px(px(12.))
                    .py(px(8.))
                    .gap(px(4.))
                    .children(tabs)
                    .child(div().flex_1())
                    .child(div().w(px(170.)).child(find.aria_label("Find a document"))),
            )
            .child(
                div()
                    .id("compare-rows")
                    .track_focus(&self.focus)
                    .tab_index(0)
                    .on_key_down(cx.listener(|this, event: &KeyDownEvent, _, cx| {
                        match event.keystroke.key.as_str() {
                            "down" => this.step(true, cx),
                            "up" => this.step(false, cx),
                            _ => return,
                        }
                        cx.stop_propagation();
                    }))
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(list.size_full().track_scroll(&self.scroll)),
            )
            .when(self.selected.is_some(), |part| {
                let name = self.beside.as_ref().map(|(name, _)| name.clone());
                let state = self.beside.as_ref().map(|(_, state)| state);
                let heads = ["Target", "Source"];
                let heads = heads.map(|head| div().flex_1().px(px(12.)).py(px(6.)).child(head));
                part.child(
                    v_flex()
                        .id("compare-documents")
                        .role(Role::Group)
                        .aria_label(name.unwrap_or_default())
                        .test_support()
                        .flex_1()
                        .min_h_0()
                        .border_t_1()
                        .border_color(cx.theme().border)
                        .child(h_flex().flex_none().text_color(muted).children(heads))
                        .children(state.map(|state| {
                            div().flex_1().min_h_0().child(
                                Diff::new(state)
                                    .header_visible(false)
                                    .soft_wrap(true)
                                    .hunk_separator(DiffHunkSeparator::None)
                                    .border_0()
                                    .size_full(),
                            )
                        })),
                )
            })
    }

    /// What to write, beside the list or below it.
    fn render_sync(&self, counts: &Counts, beside: bool, cx: &Context<Self>) -> impl IntoElement {
        let (muted, mono) = (
            cx.theme().muted_foreground,
            cx.theme().mono_font_family.clone(),
        );
        let (into, fixed) = match self.written_to() {
            Some((connection, name, _)) => (name.clone(), connection.is_read_only()),
            None => Default::default(),
        };
        let change = |id: &'static str, text: String, on: bool, change: fn(&mut Choice, bool)| {
            Switch::new(id)
                .label(text)
                .checked(on)
                .disabled(self.task.is_some())
                .on_click(cx.listener(move |this, on: &bool, _, cx| {
                    change(&mut this.choice, *on);
                    cx.notify();
                }))
        };
        let Choice {
            insert,
            update,
            delete,
            ..
        } = self.choice;
        let choices = [
            (counts.added > 0).then(|| {
                let text = format!("Insert {}", documents(counts.added));
                change("sync-insert", text, insert, |choice, on| choice.insert = on)
            }),
            (counts.changed > 0).then(|| {
                let text = format!("Update {}", documents(counts.changed));
                change("sync-update", text, update, |choice, on| choice.update = on)
            }),
            (counts.removed > 0).then(|| {
                let text = format!("Delete {}", documents(counts.removed));
                change("sync-delete", text, delete, |choice, on| choice.delete = on)
            }),
        ];
        let [inserts, updates, deletes] = self.chosen();
        let label = match (inserts + updates, deletes) {
            (0, deletes) if deletes > 0 => format!("Delete {}", documents(deletes)),
            (written, 0) => format!("Sync {}", documents(written)),
            (written, deletes) => format!("Sync {written}, delete {deletes}"),
        };
        let ignored = self.ignore.read(cx).value();
        let whole = (inserts > 0 && !ignored.trim().is_empty())
            .then_some("New documents are inserted whole, with the ignored fields.");
        let note = match fixed {
            true => Some(format!(
                "{into} is read-only, so nothing can be written to it."
            )),
            false => whole.map(Into::into),
        };
        let note = note.map(|note| {
            div()
                .id("sync-note")
                .role(Role::Status)
                .aria_label(note.clone())
                .test_support()
                .text_color(muted)
                .child(note)
        });
        let asked = self.asked().filter(|_| !fixed && self.task.is_none());
        let confirm = asked.map(|name| {
            let parts = match beside {
                true => v_flex(),
                false => h_flex(),
            };
            let name = format!("Type {name} to confirm.");
            parts.gap(px(8.)).child(name).child(
                div().w(px(if beside { 238. } else { 160. })).child(
                    Input::new(&self.confirm)
                        .id("sync-confirm")
                        .aria_label("Collection name")
                        .font_family(mono),
                ),
            )
        });
        let button = Button::new("start-sync")
            .label(label)
            .when(deletes > 0, |button| button.danger())
            .when(deletes == 0, |button| button.primary())
            .disabled(!self.can_sync(cx))
            .on_click(cx.listener(|this, _, _, cx| this.sync(cx)));
        let choices = choices.into_iter().flatten();
        let part = match beside {
            true => v_flex()
                .w(px(270.))
                .p(px(16.))
                .gap(px(14.))
                .border_l_1()
                .child(title(format!("Sync into {into}")))
                .children((!fixed).then(|| v_flex().gap(px(14.)).children(choices))),
            false => h_flex()
                .flex_wrap()
                .px(px(12.))
                .py(px(8.))
                .gap(px(8.))
                .border_t_1()
                .children((!fixed).then(|| h_flex().gap(px(14.)).children(choices))),
        };
        part.flex_none()
            .border_color(cx.theme().border)
            .children(note)
            .children(confirm)
            .when(!beside, |part| part.child(div().flex_1()))
            .when(!fixed, |part| part.child(button))
    }
}

/// What a comparison found, in words.
fn differences(counts: &Counts) -> String {
    let same = match counts.same {
        1 => "1 document is the same".into(),
        count => format!("{count} documents are the same"),
    };
    let told = match counts.added + counts.changed + counts.removed {
        0 if counts.same == 0 => return "There are no documents to compare.".into(),
        0 if counts.same == 1 => return "The only document is the same.".into(),
        0 => return format!("All {} documents are the same.", counts.same),
        1 => format!("1 difference, {same}"),
        count => format!("{count} differences, {same}"),
    };
    match counts.cut {
        true => format!(
            "{told}. Only the first 100,000 are listed. Sync them and compare again, or narrow the filter."
        ),
        false => told,
    }
}

/// What became of the differences, in words. An error if some were not written.
fn outcome(synced: Synced) -> Result<String, String> {
    let mut parts = Vec::new();
    let done = [
        (synced.inserted, "inserted"),
        (synced.updated, "updated"),
        (synced.deleted, "deleted"),
    ];
    for (count, what) in done {
        match count {
            0 => {}
            count if parts.is_empty() => parts.push(format!("{} {what}", documents(count))),
            count => parts.push(format!("{count} {what}")),
        }
    }
    if parts.is_empty() {
        parts.push("Nothing was written".into());
    }
    if synced.skipped > 0 {
        let why = match synced.held {
            true => "left alone",
            false => "left alone, as they changed since",
        };
        parts.push(format!("{} {why}", synced.skipped));
    }
    let mut told = parts.join(", ");
    if synced.held {
        told += ". Nothing was deleted, because not every other document was written";
    }
    let Some((name, why)) = synced.failures.first() else {
        return Ok(told);
    };
    let failed = match synced.failed {
        1 => format!("{name} was not written: {why}"),
        count => format!("{} were not written. {name}: {why}", documents(count)),
    };
    Err(format!("{told}. {failed}"))
}

impl Render for CompareView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let beside = window.viewport_size().width >= px(1100.);
        let page = panel(cx).size_full().child(
            bar(cx)
                .child(
                    Button::new("close-compare")
                        .ghost()
                        .small()
                        .icon(IconName::ArrowLeft)
                        .accessibility_label("Back")
                        .tooltip("Back")
                        .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
                )
                .child(title(format!("Compare {}", self.this))),
        );
        let top = v_flex()
            .flex_none()
            .p(px(16.))
            .gap(px(12.))
            .child(self.render_sides(cx))
            .when(self.options, |top| top.child(self.render_options(cx)))
            .child(self.render_status(cx));
        let differ = |one: &&Arc<Comparison>| !one.differences.is_empty();
        page.child(top)
            .children(self.comparison.as_ref().filter(differ).map(|comparison| {
                let parts = match beside {
                    true => h_flex().items_stretch(),
                    false => v_flex(),
                };
                parts
                    .flex_1()
                    .min_h_0()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(self.render_list(comparison, cx))
                    .child(self.render_sync(&comparison.counts, beside, cx))
            }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_outcome_is_told_in_words() {
        let mut synced = Synced {
            updated: 1,
            deleted: 2,
            skipped: 3,
            ..Default::default()
        };
        let told = "1 document updated, 2 deleted, 3 left alone, as they changed since";
        assert_eq!(outcome(synced.clone()).unwrap(), told);
        (synced.updated, synced.deleted, synced.held) = (0, 0, true);
        (synced.failed, synced.failures) = (1, vec![("a".into(), "No.".into())]);
        let told = "Nothing was written, 3 left alone. Nothing was deleted, because not every other document was written. a was not written: No.";
        assert_eq!(outcome(synced).unwrap_err(), told);
    }

    #[test]
    fn what_was_found_is_told_in_words() {
        let mut counts = Counts::default();
        assert_eq!(differences(&counts), "There are no documents to compare.");
        counts.same = 1;
        assert_eq!(differences(&counts), "The only document is the same.");
        (counts.added, counts.cut) = (1, true);
        let told = differences(&counts);
        assert!(told.starts_with("1 difference, 1 document is the same. Only the first"));
    }
}
