//! What changes in a database or on a server, as it happens.

use crate::engine;
use crate::highlight;
use crate::language::{known, t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, SelectionKey, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    input::{Editor, EditorState},
    menu::{DropdownMenu as _, PopupMenuItem},
    table::{Column, DataTable, TableDelegate, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, IntoElement, Role, SharedString, Subscription, Task, Window,
    div, px, relative,
};
use mqlens_core::connect::Connection;
use mqlens_core::watch::{Change, Position, Step};
use std::collections::VecDeque;
use std::sync::Arc;

/// Older changes make room for new ones.
const MOST: usize = 1000;
const MOST_TEXT: usize = 16 * 1024 * 1024;

const KINDS: [(&str, &str); 4] = [
    ("insert", "Insert"),
    ("update", "Update"),
    ("replace", "Replace"),
    ("delete", "Delete"),
];

pub struct WatchView {
    connection: Arc<Connection>,
    title: SharedString,
    /// None for all of the server.
    database: Option<String>,
    collections: Vec<String>,
    /// None for all of them.
    collection: Option<String>,
    /// All kinds when it is empty.
    kinds: Vec<&'static str>,
    table: Entity<TableState<Changes>>,
    /// Behind the last change that is in the table.
    position: Option<Position>,
    state: State,
    error: Option<SharedString>,
    beside: Option<Beside>,
    _selecting: Subscription,
}

enum State {
    Opening(#[allow(dead_code)] Task<()>),
    Watching(#[allow(dead_code)] Task<()>),
    Paused,
    Stopped,
}

struct Beside {
    change: Change,
    text: Entity<EditorState>,
    now: Option<Now>,
}

/// The document as it has become.
enum Now {
    Reading(#[allow(dead_code)] Task<()>),
    Read(Entity<EditorState>),
    Failed(SharedString),
}

/// The changes, the newest first.
#[derive(Default)]
struct Changes {
    rows: VecDeque<(u64, Change)>,
    next: u64,
    text: usize,
    /// Whether some made room for others.
    more: bool,
}

impl Changes {
    fn add(&mut self, change: Change) {
        self.text += change.text.len();
        self.rows.push_front((self.next, change));
        self.next += 1;
        // The newest one stays, however large.
        while self.rows.len() > MOST || (self.text > MOST_TEXT && self.rows.len() > 1) {
            self.more = true;
            if let Some((_, old)) = self.rows.pop_back() {
                self.text -= old.text.len();
            }
        }
    }

    fn keep(&mut self, keep: impl Fn(&Change) -> bool) {
        self.rows.retain(|(_, change)| keep(change));
        self.text = self.rows.iter().map(|(_, change)| change.text.len()).sum();
    }
}

const COLUMNS: [(&str, f32); 5] = [
    ("Time", 165.),
    ("Change", 80.),
    ("Collection", 140.),
    ("Document", 160.),
    ("Written", 130.),
];

impl TableDelegate for Changes {
    fn columns_count(&self, _: &App) -> usize {
        COLUMNS.len()
    }

    fn rows_count(&self, _: &App) -> usize {
        self.rows.len()
    }

    fn column(&self, ix: usize, _: &App) -> Column {
        let (name, width) = COLUMNS[ix];
        Column::new(name, known(name)).width(width)
    }

    /// What is selected stays so when rows come in above it.
    fn row_key(&self, row: usize, _: &App) -> Option<SelectionKey> {
        self.rows.get(row).map(|(number, _)| (*number).into())
    }

    fn render_td(
        &mut self,
        row: usize,
        column: usize,
        _: &mut Window,
        cx: &mut Context<TableState<Self>>,
    ) -> impl IntoElement {
        div().truncate().children(self.cell_label(row, column, cx))
    }

    fn cell_label(&self, row: usize, column: usize, _: &App) -> Option<SharedString> {
        let (_, change) = self.rows.get(row)?;
        let label = match column {
            0 => change.at.clone(),
            1 => known(&change.label),
            2 if change.collection.is_empty() => change.database.clone(),
            2 => format!("{}.{}", change.database, change.collection),
            3 => change.document.clone(),
            _ => change.wrote.clone(),
        };
        Some(label.into())
    }
}

impl WatchView {
    pub fn new(
        connection: Arc<Connection>,
        title: impl Into<SharedString>,
        database: Option<String>,
        collections: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let table = cx.new(|cx| TableState::new(Changes::default(), window, cx).sortable(false));
        let selecting = cx.subscribe_in(&table, window, |this, table, event, window, cx| {
            if let TableEvent::SelectRow(row) = event {
                let change = table.read(cx).delegate().rows.get(*row);
                if let Some((_, change)) = change.cloned() {
                    this.open(change, window, cx);
                }
            }
        });
        let mut this = Self {
            connection,
            title: title.into(),
            database,
            collections,
            collection: None,
            kinds: Vec::new(),
            table,
            position: None,
            state: State::Paused,
            error: None,
            beside: None,
            _selecting: selecting,
        };
        this.start(cx);
        this
    }

    /// Goes on from the position, or starts now.
    fn start(&mut self, cx: &mut Context<Self>) {
        // A full channel holds the engine back, and the server keeps the rest.
        let (tell, mut told) = tokio::sync::mpsc::channel(100);
        let connection = self.connection.clone();
        let (database, collection) = (self.database.clone(), self.collection.clone());
        let (kinds, from) = (self.kinds.clone(), self.position.clone());
        let watch = engine::run(async move {
            let watch = connection.watch(database.as_deref(), collection.as_deref(), &kinds, from);
            let mut watch = watch.await?;
            let mut change = None;
            // Until nobody listens.
            while tell.send((watch.position(), change)).await.is_ok() {
                change = match watch.next().await? {
                    Step::Change(change) => Some(change),
                    Step::Nothing => None,
                    Step::Over => break,
                };
            }
            Ok(watch.position())
        });
        let task = cx.spawn(async move |this, cx| {
            let mut steps = Vec::new();
            while told.recv_many(&mut steps, 100).await > 0 {
                this.update(cx, |this, cx| this.take(steps.drain(..), cx))
                    .ok();
            }
            let over = watch.await;
            this.update(cx, |this, cx| {
                this.state = State::Stopped;
                match over {
                    Ok(position) => {
                        this.position = position;
                        this.error = Some(t("What was watched was dropped or renamed.").into());
                    }
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
        self.error = None;
        self.state = State::Opening(task);
        cx.notify();
    }

    fn take(
        &mut self,
        steps: impl Iterator<Item = (Option<Position>, Option<Change>)>,
        cx: &mut Context<Self>,
    ) {
        if let State::Opening(_) = self.state
            && let State::Opening(task) = std::mem::replace(&mut self.state, State::Paused)
        {
            self.state = State::Watching(task);
            cx.notify();
        }
        let mut changes = Vec::new();
        for (position, change) in steps {
            self.position = position;
            changes.extend(change);
        }
        if !changes.is_empty() {
            self.edit(cx, |table| {
                for change in changes {
                    table.add(change);
                }
            });
        }
    }

    fn edit(&mut self, cx: &mut Context<Self>, edit: impl FnOnce(&mut Changes)) {
        self.table.update(cx, |table, cx| {
            edit(table.delegate_mut());
            table.refresh(cx);
        });
        cx.notify();
    }

    fn is_live(&self) -> bool {
        matches!(self.state, State::Opening(_) | State::Watching(_))
    }

    fn restart(&mut self, cx: &mut Context<Self>) {
        if self.is_live() {
            self.start(cx);
        }
    }

    fn pause(&mut self, cx: &mut Context<Self>) {
        self.state = State::Paused;
        cx.notify();
    }

    fn toggle(&mut self, kind: &'static str, cx: &mut Context<Self>) {
        match self.kinds.iter().position(|other| *other == kind) {
            Some(ix) => drop(self.kinds.remove(ix)),
            None => self.kinds.push(kind),
        }
        let kinds = self.kinds.clone();
        self.edit(cx, |changes| {
            changes.keep(|change| kinds.is_empty() || kinds.contains(&change.kind.as_str()))
        });
        self.restart(cx);
    }

    fn choose(&mut self, collection: Option<String>, cx: &mut Context<Self>) {
        if self.collection == collection {
            return;
        }
        // The server cannot go on from a change in another collection.
        self.position = None;
        self.collection = collection.clone();
        self.edit(cx, |changes| {
            changes.keep(|change| {
                collection
                    .as_ref()
                    .is_none_or(|name| change.collection == *name)
            })
        });
        self.restart(cx);
    }

    fn editor(text: &str, window: &mut Window, cx: &mut Context<Self>) -> Entity<EditorState> {
        let text = text.to_string();
        cx.new(|cx| {
            let mut editor = EditorState::new(window, cx)
                .soft_wrap(false)
                .default_value(text);
            editor.set_highlighter_factory(highlight::factory(), cx);
            editor
        })
    }

    fn open(&mut self, change: Change, window: &mut Window, cx: &mut Context<Self>) {
        // The others show all of the document, or there is none.
        let now = (change.kind == "update").then(|| {
            let (connection, change) = (self.connection.clone(), change.clone());
            let read = engine::run(async move { connection.changed_document(&change).await });
            Now::Reading(cx.spawn_in(window, async move |this, cx| {
                let read = read.await;
                this.update_in(cx, |this, window, cx| {
                    let now = match read {
                        Ok(Some(text)) => Now::Read(Self::editor(&text, window, cx)),
                        Ok(None) => Now::Failed(t("The document has been deleted since.").into()),
                        Err(error) => Now::Failed(error.into()),
                    };
                    if let Some(beside) = &mut this.beside {
                        beside.now = Some(now);
                    }
                    cx.notify();
                })
                .ok();
            }))
        });
        let text = Self::editor(&change.text, window, cx);
        self.beside = Some(Beside { change, text, now });
        cx.notify();
    }

    fn summary(&self, cx: &App) -> SharedString {
        let state = match self.state {
            State::Opening(_) => t("Starting"),
            State::Watching(_) => t("Watching"),
            State::Paused => t("Paused"),
            State::Stopped => t("Stopped"),
        };
        let changes = self.table.read(cx).delegate();
        match changes.rows.len() {
            0 => format!("{state}. {}", t("No changes yet")),
            1 => format!("{state}. {}", t("1 change")),
            count => {
                let count = [("count", &*count.to_string())];
                let changes = match changes.more {
                    true => tf("The latest {count} changes", &count),
                    false => tf("{count} changes", &count),
                };
                format!("{state}. {changes}")
            }
        }
        .into()
    }

    fn render_beside(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let beside = self.beside.as_ref()?;
        let mono = cx.theme().mono_font_family.clone();
        let text = |id: &'static str, name: &'static str, editor: &Entity<EditorState>| {
            div().id(id).test_support().flex_1().min_h_0().child(
                Editor::new(editor)
                    .readonly(true)
                    .bordered(false)
                    .aria_label(name)
                    .font_family(mono.clone())
                    .h(relative(1.)),
            )
        };
        let heading = |name: &'static str| div().flex_none().px(px(16.)).py(px(10.)).child(name);
        let change = &beside.change;
        let name = match change.document.as_str() {
            "" => known(&change.label),
            document => format!("{}, {document}", known(&change.label)),
        };
        let close = Button::new("close-change")
            .ghost()
            .small()
            .icon(IconName::X)
            .accessibility_label(t("Close"))
            .tooltip(t("Close"))
            .on_click(cx.listener(|this, _, _, cx| {
                this.beside = None;
                cx.notify();
            }));
        let shown = panel(cx)
            .size_full()
            .child(bar(cx).justify_between().child(title(name)).child(close))
            .child(heading(t("What changed")))
            .child(text("change-text", t("What changed"), &beside.text))
            .when_some(beside.now.as_ref(), |this, now| {
                let this = this.child(heading(t("Document now")));
                match now {
                    Now::Reading(_) => this,
                    Now::Read(editor) => this.child(text("change-now", t("Document now"), editor)),
                    Now::Failed(error) => this.child(
                        div()
                            .flex_1()
                            .px(px(16.))
                            .child(alert("change-now-error", error)),
                    ),
                }
            });
        Some(shown.into_any_element())
    }

    fn render_filters(&self, cx: &Context<Self>) -> impl IntoElement {
        let kinds = KINDS.iter().enumerate().map(|(ix, (kind, label))| {
            Button::new(("kind", ix))
                .outline()
                .small()
                .label(known(label))
                .selected(self.kinds.contains(kind))
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(kind, cx)))
        });
        let view = cx.weak_entity();
        let names = self.collections.clone();
        let chosen = self.collection.clone();
        let label = chosen.unwrap_or_else(|| t("All collections").into());
        let collections = Button::new("collection")
            .outline()
            .small()
            .label(label)
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let names = names.iter().cloned().map(Some);
                let menu = menu.scrollable(true).max_h(px(320.));
                std::iter::once(None).chain(names).fold(menu, |menu, name| {
                    let view = view.clone();
                    let label = name.clone().unwrap_or_else(|| t("All collections").into());
                    menu.item(PopupMenuItem::new(label).on_click(move |_, _, cx| {
                        let name = name.clone();
                        view.update(cx, |this, cx| this.choose(name, cx)).ok();
                    }))
                })
            });
        h_flex()
            .flex_none()
            .flex_wrap()
            .px(px(16.))
            .py(px(10.))
            .gap(px(8.))
            .children(kinds)
            .when(self.database.is_some(), |this| this.child(collections))
    }
}

impl Render for WatchView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.summary(cx);
        let empty = self.table.read(cx).delegate().rows.is_empty();
        let from_now = self.error.is_some() && self.position.is_some();
        let list = panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(tf(
                        "Live changes in {name}",
                        &[("name", &self.title)],
                    )))
                    .child(
                        h_flex()
                            .flex_none()
                            .gap(px(8.))
                            .child(
                                Button::new("clear")
                                    .ghost()
                                    .small()
                                    .label(t("Clear"))
                                    .disabled(empty)
                                    .on_click(cx.listener(|this, _, _, cx| {
                                        this.edit(cx, |changes| {
                                            changes.keep(|_| false);
                                            changes.more = false;
                                        })
                                    })),
                            )
                            .when(from_now, |this| {
                                this.child(
                                    Button::new("from-now")
                                        .outline()
                                        .small()
                                        .label(t("Start from now"))
                                        .on_click(cx.listener(|this, _, _, cx| {
                                            this.position = None;
                                            this.start(cx);
                                        })),
                                )
                            })
                            .child(if self.is_live() {
                                Button::new("pause")
                                    .outline()
                                    .small()
                                    .label(t("Pause"))
                                    .on_click(cx.listener(|this, _, _, cx| this.pause(cx)))
                            } else {
                                Button::new("resume")
                                    .primary()
                                    .small()
                                    .label(t("Resume"))
                                    .on_click(cx.listener(|this, _, _, cx| this.start(cx)))
                            }),
                    ),
            )
            .child(self.render_filters(cx))
            .children(self.error.as_ref().map(|error| {
                let error = alert("watch-error", error);
                div().flex_none().px(px(16.)).pb(px(10.)).child(error)
            }))
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(DataTable::new(&self.table).bordered(false)),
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
                            .id("watch-summary")
                            .role(Role::Status)
                            .aria_label(summary.clone())
                            .test_support()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    ),
            );
        h_flex().size_full().gap(px(8.)).child(list).children(
            self.render_beside(cx)
                .map(|beside| v_flex().w(px(420.)).flex_none().h_full().child(beside)),
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_changes_make_room() {
        let change = |text: String| {
            let mut change = Change::default();
            change.text = text;
            change
        };
        let mut changes = Changes::default();
        for number in 0..MOST + 5 {
            changes.add(change(number.to_string()));
        }
        assert_eq!((changes.rows.len(), changes.more), (MOST, true));
        assert_eq!(changes.rows[0].1.text, (MOST + 4).to_string());
        changes.add(change("x".repeat(MOST_TEXT - 1)));
        changes.add(change("y".repeat(MOST_TEXT + 1)));
        assert_eq!(changes.rows.len(), 1);
        assert_eq!(changes.text, MOST_TEXT + 1);
        changes.keep(|_| false);
        assert_eq!(changes.text, 0);
    }
}
