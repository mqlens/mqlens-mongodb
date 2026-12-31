//! What a server is doing, and how it is.

use crate::documents::Documents;
use crate::engine;
use crate::highlight;
use crate::indexes::bytes;
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _, WindowExt as _,
    button::{Button, ButtonVariant, ButtonVariants as _},
    chart::LineChart,
    h_flex,
    input::{Editor, EditorState, Input, InputEvent, InputState},
    menu::{DropdownMenu as _, PopupMenuItem},
    table::{DataTable, TableEvent, TableState},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, Context, Entity, IntoElement, Role, SharedString, Subscription, Task, Window, div,
    px, relative,
};
use mqlens_core::connect::{Connection, Page as Rows};
use mqlens_core::monitor::{Cluster, Operation, Profiling, Rates, Shape, Status};
use std::collections::VecDeque;
use std::hash::{DefaultHasher, Hash, Hasher};
use std::sync::Arc;
use std::time::Duration;

const EVERY: Duration = Duration::from_secs(5);
/// Five minutes of looks.
const LOOKS: usize = 60;
/// How many seconds a member may be behind before it is said.
const BEHIND: f64 = 10.;

#[derive(Clone, Copy, PartialEq)]
enum Page {
    Overview,
    Operations,
    Profiler,
    Cluster,
}

pub struct MonitorView {
    connection: Arc<Connection>,
    name: SharedString,
    databases: Vec<String>,
    page: Page,
    live: bool,
    looks: VecDeque<(Status, Option<Rates>)>,
    status_error: Option<SharedString>,
    error: Option<SharedString>,
    filter: Entity<InputState>,
    /// All of them, and whether those of other users are among them.
    operations: Option<(Vec<Operation>, bool)>,
    /// Those that the filter lets through.
    listed: Vec<Operation>,
    operations_table: Entity<TableState<Documents>>,
    beside: Option<Beside>,
    cluster: Option<Cluster>,
    members_table: Entity<TableState<Documents>>,
    /// The one whose profiler is on show.
    database: Option<String>,
    limit: Entity<InputState>,
    profiled: Option<(Profiling, Vec<Shape>)>,
    shapes_table: Entity<TableState<Documents>>,
    _reading: Task<()>,
    _changing: Task<()>,
    _subscriptions: [Subscription; 3],
}

enum Beside {
    Operation {
        operation: Operation,
        text: Entity<EditorState>,
    },
    Shape {
        shape: Shape,
        text: Entity<EditorState>,
    },
}

/// What a page shows, as the server told it.
enum Told {
    Nothing,
    Operations(Vec<Operation>, bool),
    Cluster(Cluster),
    Profiled(Profiling, Vec<Shape>),
}

fn key(of: impl Hash) -> u64 {
    let mut hasher = DefaultHasher::new();
    of.hash(&mut hasher);
    hasher.finish()
}

impl MonitorView {
    pub fn new(
        connection: Arc<Connection>,
        name: SharedString,
        databases: Vec<String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx).placeholder("Part of a collection, type, client or command")
        });
        let limit = cx.new(|cx| InputState::new(window, cx));
        let mut table = |columns: &[(&str, f32)]| {
            let page = Rows {
                columns: columns.iter().map(|(name, _)| name.to_string()).collect(),
                rows: Vec::new(),
                documents: Vec::new(),
                more: false,
            };
            let widths: Vec<_> = columns.iter().map(|(_, width)| *width).collect();
            let rows = Documents::new(page).widths(&widths);
            cx.new(|cx| TableState::new(rows, window, cx).sortable(false))
        };
        let operations_table = table(&[
            ("Running", 100.),
            ("Type", 120.),
            ("Collection", 210.),
            ("Plan", 120.),
            ("Client", 180.),
            ("Operation", 120.),
        ]);
        let members_table = table(&[
            ("Member", 240.),
            ("State", 110.),
            ("Behind", 100.),
            ("Ping", 80.),
            ("Up", 130.),
            ("Copies from", 220.),
        ]);
        let shapes_table = table(&[
            ("Type", 90.),
            ("Collection", 130.),
            ("Count", 70.),
            ("Average", 80.),
            ("Total time", 90.),
            ("Shape", 280.),
            ("Plan", 120.),
        ]);
        let subscriptions = [
            cx.subscribe(&filter, |this, _, event, cx| {
                if matches!(event, InputEvent::Change) {
                    this.list(cx);
                }
            }),
            cx.subscribe_in(&operations_table, window, |this, _, event, window, cx| {
                if let TableEvent::SelectRow(row) = event
                    && let Some(operation) = this.listed.get(*row).cloned()
                {
                    let text = Self::editor(&operation.text, window, cx);
                    this.beside = Some(Beside::Operation { operation, text });
                    cx.notify();
                }
            }),
            cx.subscribe_in(&shapes_table, window, |this, _, event, window, cx| {
                if let TableEvent::SelectRow(row) = event
                    && let Some((_, shapes)) = &this.profiled
                    && let Some(shape) = shapes.get(*row).cloned()
                {
                    let text = Self::editor(&shape.text, window, cx);
                    this.beside = Some(Beside::Shape { shape, text });
                    cx.notify();
                }
            }),
        ];
        let mut this = Self {
            connection,
            name,
            databases,
            page: Page::Overview,
            live: true,
            looks: VecDeque::new(),
            status_error: None,
            error: None,
            filter,
            operations: None,
            listed: Vec::new(),
            operations_table,
            beside: None,
            cluster: None,
            members_table,
            database: None,
            limit,
            profiled: None,
            shapes_table,
            _reading: Task::ready(()),
            _changing: Task::ready(()),
            _subscriptions: subscriptions,
        };
        this.read(window, cx);
        this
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

    /// Reads what is on show, now and as long as it is live.
    fn read(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (connection, page) = (self.connection.clone(), self.page);
        let database = self.database.clone();
        self._reading = cx.spawn_in(window, async move |this, cx| {
            loop {
                let (connection, database) = (connection.clone(), database.clone());
                let read = engine::run(async move {
                    let told = async {
                        Ok::<_, String>(match (page, &database) {
                            (Page::Operations, _) => {
                                let (operations, all) = connection.operations().await?;
                                Told::Operations(operations, all)
                            }
                            (Page::Cluster, _) => Told::Cluster(connection.cluster().await?),
                            (Page::Profiler, Some(database)) => {
                                let profiling = connection.profiling(database).await?;
                                Told::Profiled(profiling, connection.profiled(database).await?)
                            }
                            _ => Told::Nothing,
                        })
                    };
                    // The charts go on while another page is on show.
                    Ok(tokio::join!(connection.status(), told))
                });
                let read = read.await;
                let live = this.update_in(cx, |this, window, cx| {
                    match read {
                        Ok((status, told)) => this.take(status, told, window, cx),
                        Err(error) => this.error = Some(error.into()),
                    }
                    cx.notify();
                    this.live
                });
                if !live.unwrap_or(false) {
                    break;
                }
                cx.background_executor().timer(EVERY).await;
            }
        });
    }

    fn take(
        &mut self,
        status: Result<Status, String>,
        told: Result<Told, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.status_error = None;
        match status {
            Ok(status) => {
                let before = self.looks.back();
                let rates = before.and_then(|(before, _)| status.since(before));
                self.looks.push_back((status, rates));
                if self.looks.len() > LOOKS {
                    self.looks.pop_front();
                }
            }
            Err(error) => self.status_error = Some(error.into()),
        }
        self.error = None;
        match told {
            Ok(Told::Nothing) => {}
            Ok(Told::Operations(operations, all)) => {
                self.operations = Some((operations, all));
                self.list(cx);
            }
            Ok(Told::Cluster(cluster)) => {
                let members: &[_] = match &cluster {
                    Cluster::Set { members, .. } => members,
                    _ => &[],
                };
                let rows = members.iter().map(|member| {
                    let behind = member.behind.map(|seconds| format!("{seconds:.1} s"));
                    let ping = member.ping.map(|millis| format!("{millis} ms"));
                    let row = vec![
                        member.name.clone(),
                        member.state.clone(),
                        behind.unwrap_or_default(),
                        ping.unwrap_or_default(),
                        member.up.clone(),
                        member.from.clone(),
                    ];
                    (key(&member.name), row)
                });
                let rows = rows.collect();
                Self::fill(&self.members_table, rows, cx);
                self.cluster = Some(cluster);
            }
            Ok(Told::Profiled(profiling, shapes)) => {
                if self.profiled.is_none() {
                    let limit = profiling.slow.to_string();
                    self.limit
                        .update(cx, |input, cx| input.set_value(limit, window, cx));
                }
                let rows = shapes.iter().map(|shape| {
                    let row = vec![
                        shape.kind.clone(),
                        shape.collection.clone(),
                        shape.count.to_string(),
                        format!("{} ms", shape.total / shape.count),
                        format!("{} ms", shape.total),
                        shape.shape.clone(),
                        shape.plan.clone(),
                    ];
                    let same = (&shape.kind, &shape.collection, &shape.shape, &shape.plan);
                    (key(same), row)
                });
                Self::fill(&self.shapes_table, rows.collect(), cx);
                self.profiled = Some((profiling, shapes));
            }
            Err(error) => self.error = Some(error.into()),
        }
    }

    fn fill(
        table: &Entity<TableState<Documents>>,
        rows: Vec<(u64, Vec<String>)>,
        cx: &mut Context<Self>,
    ) {
        table.update(cx, |table, cx| {
            table.delegate_mut().replace(rows);
            table.refresh(cx);
        });
    }

    /// Lists the operations that the filter lets through.
    fn list(&mut self, cx: &mut Context<Self>) {
        let part = self.filter.read(cx).value().trim().to_lowercase();
        let (operations, _) = self.operations.as_ref().cloned().unwrap_or_default();
        let fits = |operation: &Operation| {
            let Operation {
                place,
                kind,
                plan,
                client,
                user,
                text,
                ..
            } = operation;
            let mut parts = [place, kind, plan, client, user, text].into_iter();
            parts.any(|text| text.to_lowercase().contains(&part))
        };
        self.listed = operations.into_iter().filter(fits).collect();
        let rows = self.listed.iter().map(|operation| {
            let row = vec![
                operation.running.clone(),
                operation.kind.clone(),
                operation.place.clone(),
                operation.plan.clone(),
                operation.client.clone(),
                operation.id.clone(),
            ];
            (key(&operation.id), row)
        });
        let rows = rows.collect();
        Self::fill(&self.operations_table, rows, cx);
        cx.notify();
    }

    fn show(&mut self, page: Page, window: &mut Window, cx: &mut Context<Self>) {
        self.page = page;
        self.beside = None;
        self.error = None;
        self.read(window, cx);
        cx.notify();
    }

    /// Does `work`, then reads anew.
    fn change(
        &mut self,
        work: impl Future<Output = Result<(), String>> + Send + 'static,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let work = engine::run(work);
        self.error = None;
        self._changing = cx.spawn_in(window, async move |this, cx| {
            let done = work.await;
            this.update_in(cx, |this, window, cx| {
                match done {
                    Ok(()) => this.read(window, cx),
                    Err(error) => this.error = Some(error.into()),
                }
                cx.notify();
            })
            .ok();
        });
        cx.notify();
    }

    fn ask_to_stop(&self, operation: &Operation, window: &mut Window, cx: &mut Context<Self>) {
        let this = cx.entity();
        let operation = operation.clone();
        let mut warning = format!(
            "{}, running for {}, by {}. The client gets an error and may try again.",
            [operation.kind.as_str(), operation.place.as_str()].join(" on "),
            operation.running,
            operation.client,
        );
        if ["Update", "Insert", "Delete"].contains(&operation.kind.as_str()) {
            warning.push_str(" What it has written so far stays.");
        }
        if operation.place.starts_with("local.") {
            warning.push_str(" The members of a replica set use this to copy changes.");
        }
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (this, operation) = (this.clone(), operation.clone());
            dialog
                .confirm()
                .title(format!("Stop operation {}?", operation.id))
                .description(warning.clone())
                .cancel_text("Keep it running")
                .ok_text("Stop operation")
                .ok_variant(ButtonVariant::Danger)
                .on_ok(move |_, window, cx| {
                    let operation = operation.clone();
                    this.update(cx, |this, cx| {
                        let connection = this.connection.clone();
                        let stop = async move { connection.stop_operation(&operation).await };
                        this.change(stop, window, cx);
                    });
                    true
                })
        });
    }

    fn set_level(&mut self, level: i32, window: &mut Window, cx: &mut Context<Self>) {
        let Some(database) = self.database.clone() else {
            return;
        };
        let limit = self.limit.read(cx).value().trim().parse::<u32>();
        let Ok(limit) = limit else {
            self.error = Some("Type a number of milliseconds.".into());
            return cx.notify();
        };
        let connection = self.connection.clone();
        let set = async move {
            connection
                .set_profiling(&database, level, limit.into())
                .await
        };
        self.change(set, window, cx);
    }

    fn profile(&mut self, database: String, window: &mut Window, cx: &mut Context<Self>) {
        self.database = Some(database);
        self.profiled = None;
        Self::fill(&self.shapes_table, Vec::new(), cx);
        self.show(Page::Profiler, window, cx);
    }

    fn summary(&self) -> SharedString {
        let many = |count: usize, what: &str| match count {
            0 => format!("No {what}s"),
            1 => format!("1 {what}"),
            _ => format!("{count} {what}s"),
        };
        match self.page {
            Page::Overview => match self.looks.back() {
                Some((status, _)) => {
                    let set = status.set.as_ref();
                    let set = set.map(|set| format!(", replica set {set}"));
                    let set = set.unwrap_or_default();
                    format!("MongoDB {}{set}, up {}", status.version, status.up)
                }
                None if self.status_error.is_some() => String::new(),
                None => "Reading".into(),
            },
            Page::Operations => match &self.operations {
                Some((_, all)) => {
                    let mine = if *all {
                        ""
                    } else {
                        ". Only your own can be seen without the clusterMonitor role"
                    };
                    format!("{}{mine}", many(self.listed.len(), "operation"))
                }
                None if self.error.is_some() => String::new(),
                None => "Reading".into(),
            },
            Page::Cluster => match &self.cluster {
                Some(Cluster::Alone) => {
                    "This server stands alone. It is not in a replica set.".into()
                }
                Some(Cluster::Sharded) => {
                    "This is a sharded cluster. Connect to a shard to see its members.".into()
                }
                Some(Cluster::Set { name, members }) => {
                    format!("{name}, {}", many(members.len(), "member"))
                }
                None if self.error.is_some() => String::new(),
                None => "Reading".into(),
            },
            Page::Profiler => match (&self.database, &self.profiled) {
                (None, _) => "Choose a database.".into(),
                (_, Some((profiling, shapes))) => {
                    let state = match profiling.level {
                        0 => "is off".into(),
                        1 => format!("keeps what takes over {} ms", profiling.slow),
                        _ => "keeps everything".to_string(),
                    };
                    format!("The profiler {state}. {}", many(shapes.len(), "shape"))
                }
                _ if self.error.is_some() => String::new(),
                _ => "Reading".into(),
            },
        }
        .into()
    }

    /// One number over the last minutes.
    fn card(
        &self,
        id: &'static str,
        name: &'static str,
        (now, more): (String, String),
        number: impl Fn(&(Status, Option<Rates>)) -> Option<f64>,
        write: fn(f64) -> String,
        cx: &Context<Self>,
    ) -> impl IntoElement {
        let points: Vec<_> = self.looks.iter().filter_map(number).collect();
        let last = points.len();
        // Never flat on the ground, and never cut off.
        let top = points.iter().copied().fold(1., f64::max) * 1.1;
        let points: Vec<_> = points.into_iter().enumerate().collect();
        let ago = move |ix: usize| match (last - 1 - ix) as u64 * EVERY.as_secs() {
            0 => "now".to_string(),
            seconds if seconds < 60 => format!("{seconds} s ago"),
            seconds => format!("{} min {} s ago", seconds / 60, seconds % 60),
        };
        let chart = LineChart::new(points)
            .id((id, 1usize))
            .accessibility_label(format!("{name} over the last five minutes"))
            .name(name)
            .x(move |(ix, _)| SharedString::from(ago(*ix)))
            .y(|(_, number)| *number)
            .y_domain(0., top)
            .y_axis(true)
            .y_tick_count(3)
            .y_tick_format(move |number| SharedString::from(write(number)))
            .tooltip_value(move |_, number| write(number).into())
            .x_axis(false)
            .linear()
            .appear(false)
            .stroke(cx.theme().primary);
        v_flex()
            .id(id)
            .role(Role::Group)
            .aria_label(format!("{name}: {now}"))
            .test_support()
            .flex_1()
            .min_w(px(400.))
            .h(px(230.))
            .p(px(16.))
            .gap(px(6.))
            .rounded(px(10.))
            .border_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .justify_between()
                    .gap(px(8.))
                    .child(name)
                    .child(div().text_size(px(15.)).child(now)),
            )
            .child(
                div()
                    .truncate()
                    .text_size(px(12.))
                    .text_color(cx.theme().muted_foreground)
                    .child(more),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .when(last > 1, |this| this.child(chart)),
            )
    }

    fn render_overview(&self, cx: &Context<Self>) -> AnyElement {
        let Some((status, rates)) = self.looks.back() else {
            return div().into_any_element();
        };
        let unknown = || "Not known yet".to_string();
        let a_second = |number: f64| format!("{number:.0}");
        let size = |number: f64| bytes(number as u64);
        let all = |rates: &Rates| {
            rates.query + rates.insert + rates.update + rates.delete + rates.command
        };
        let operations = rates.as_ref();
        let kinds = operations.map(|rates| {
            format!(
                "Read {:.0}, insert {:.0}, update {:.0}, delete {:.0}, other {:.0}",
                rates.query, rates.insert, rates.update, rates.delete, rates.command
            )
        });
        let traffic = operations
            .map(|rates| format!("In {}, out {}", size(rates.received), size(rates.sent)));
        let cards = h_flex()
            .id("cards")
            .size_full()
            .overflow_y_scroll()
            .flex_wrap()
            .items_start()
            .content_start()
            .gap(px(12.))
            .p(px(16.))
            .child(self.card(
                "card-operations",
                "Operations",
                (
                    operations.map_or_else(unknown, |rates| format!("{:.0} a second", all(rates))),
                    kinds.unwrap_or_default(),
                ),
                move |(_, rates)| rates.as_ref().map(all),
                a_second,
                cx,
            ))
            .child(
                self.card(
                    "card-connections",
                    "Connections",
                    (
                        format!("{} of {}", status.open, status.most),
                        status
                            .active
                            .map_or_else(String::new, |active| format!("{active} active")),
                    ),
                    |(status, _)| Some(status.open as f64),
                    a_second,
                    cx,
                ),
            )
            .child(self.card(
                "card-network",
                "Network",
                (
                    operations.map_or_else(unknown, |rates| {
                        format!("{} a second", size(rates.received + rates.sent))
                    }),
                    traffic.unwrap_or_default(),
                ),
                |(_, rates)| rates.as_ref().map(|rates| rates.received + rates.sent),
                size,
                cx,
            ))
            .when_some(status.cache, |this, (used, most)| {
                this.child(self.card(
                    "card-cache",
                    "Cache",
                    (format!("{} of {}", bytes(used), bytes(most)), String::new()),
                    |(status, _)| status.cache.map(|(used, _)| used as f64),
                    size,
                    cx,
                ))
            });
        cards.into_any_element()
    }

    fn render_warnings(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let Some(Cluster::Set { members, .. }) = &self.cluster else {
            return None;
        };
        let warnings: Vec<_> = members
            .iter()
            .filter_map(|member| match member.behind {
                _ if !member.reachable => {
                    let said = Some(&member.said).filter(|said| !said.is_empty());
                    let said = said.map(|said| format!(" {said}")).unwrap_or_default();
                    Some(format!("{} cannot be reached.{said}", member.name))
                }
                Some(behind) if behind > BEHIND => Some(format!(
                    "{} is {behind:.0} seconds behind. Reads from it can miss recent writes.",
                    member.name
                )),
                _ => None,
            })
            .collect();
        let warnings = warnings.into_iter().enumerate().map(|(ix, warning)| {
            div()
                .id(("warning", ix))
                .role(Role::Alert)
                .aria_label(warning.clone())
                .test_support()
                .text_color(cx.theme().warning)
                .child(warning)
        });
        let shown = v_flex().flex_none().px(px(16.)).py(px(10.)).gap(px(6.));
        (warnings.len() > 0).then(|| shown.children(warnings).into_any_element())
    }

    fn render_profiler(&self, cx: &Context<Self>) -> impl IntoElement {
        let view = cx.weak_entity();
        let names = self.databases.clone();
        let label = self.database.clone();
        let database = Button::new("profiled-database")
            .outline()
            .small()
            .label(label.unwrap_or_else(|| "Database".into()))
            .dropdown_caret(true)
            .dropdown_menu(move |menu, _, _| {
                let menu = menu.scrollable(true).max_h(px(320.));
                names.iter().fold(menu, |menu, name| {
                    let (view, name) = (view.clone(), name.clone());
                    let item = PopupMenuItem::new(name.clone());
                    menu.item(item.on_click(move |_, window, cx| {
                        let name = name.clone();
                        view.update(cx, |this, cx| this.profile(name, window, cx))
                            .ok();
                    }))
                })
            });
        let level = self.profiled.as_ref().map(|(profiling, _)| profiling.level);
        let levels = ["Off", "Slow only", "Everything"].into_iter().enumerate();
        let levels = levels.map(|(ix, name)| {
            Button::new(("level", ix))
                .outline()
                .small()
                .label(name)
                .selected(level == Some(ix as i32))
                .on_click(
                    cx.listener(move |this, _, window, cx| this.set_level(ix as i32, window, cx)),
                )
        });
        let writable = self.connection.may_manage() && level.is_some();
        let muted = cx.theme().muted_foreground;
        v_flex()
            .flex_none()
            .px(px(16.))
            .py(px(10.))
            .gap(px(8.))
            .child(
                h_flex()
                    .flex_wrap()
                    .gap(px(8.))
                    .child(database)
                    .when(writable, |this| {
                        this.children(levels)
                            .child("Slow is over")
                            .child(
                                Input::new(&self.limit)
                                    .id("slow-limit")
                                    .aria_label("Slow, in milliseconds")
                                    .small()
                                    .w(px(80.)),
                            )
                            .child("ms")
                    }),
            )
            .when(writable, |this| {
                this.child(div().text_size(px(12.)).text_color(muted).child(
                    "Keeping everything makes a busy server slower. All databases of the server share the limit.",
                ))
            })
    }

    fn render_beside(&self, cx: &Context<Self>) -> Option<AnyElement> {
        let muted = cx.theme().muted_foreground;
        let fact = |name: &'static str, value: String| {
            h_flex()
                .gap(px(8.))
                .items_start()
                .child(div().w(px(100.)).flex_none().text_color(muted).child(name))
                .child(div().flex_1().min_w_0().child(value))
        };
        let (heading, facts, name, text, stop) = match self.beside.as_ref()? {
            Beside::Operation { operation, text } => {
                let listed = self.operations.iter().flat_map(|(all, _)| all);
                let mut listed = listed.filter(|other| other.id == operation.id);
                let now = listed.next();
                let shown = now.unwrap_or(operation);
                let client = match &shown.client {
                    client if *client == shown.address => client.clone(),
                    client => format!("{client}, {}", shown.address),
                };
                let facts = [
                    ("Collection", shown.place.clone()),
                    ("Running", shown.running.clone()),
                    ("Plan", shown.plan.clone()),
                    ("Client", client),
                    ("User", shown.user.clone()),
                    ("Progress", shown.progress.clone()),
                    (
                        "Waiting",
                        if shown.waiting { "For a lock" } else { "" }.into(),
                    ),
                ];
                let stop = match now {
                    Some(_) if !self.connection.may_manage() => None,
                    Some(operation) => {
                        let operation = operation.clone();
                        let button = Button::new("stop-operation")
                            .danger()
                            .label("Stop operation")
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask_to_stop(&operation, window, cx)
                            }));
                        Some(button.into_any_element())
                    }
                    None => {
                        let over = "This operation is over.";
                        let over = div()
                            .id("operation-over")
                            .role(Role::Status)
                            .aria_label(over)
                            .test_support()
                            .text_color(muted)
                            .child(over);
                        Some(over.into_any_element())
                    }
                };
                let heading = format!("{} {}", shown.kind, shown.id);
                (heading, facts.to_vec(), "Command", text, stop)
            }
            Beside::Shape { shape, text } => {
                let facts = [
                    ("Collection", shape.collection.clone()),
                    ("Shape", shape.shape.clone()),
                    ("Plan", shape.plan.clone()),
                    ("Count", shape.count.to_string()),
                    ("Longest", format!("{} ms", shape.longest)),
                    ("Last", shape.last.clone()),
                ];
                (
                    shape.kind.clone(),
                    facts.to_vec(),
                    "The slowest one",
                    text,
                    None,
                )
            }
        };
        let facts = facts.into_iter().filter(|(_, value)| !value.is_empty());
        let close = Button::new("close-operation")
            .ghost()
            .small()
            .icon(IconName::X)
            .accessibility_label("Close")
            .tooltip("Close")
            .on_click(cx.listener(|this, _, _, cx| {
                this.beside = None;
                cx.notify();
            }));
        let shown = panel(cx)
            .size_full()
            .child(bar(cx).justify_between().child(title(heading)).child(close))
            .child(
                v_flex()
                    .id("facts")
                    .max_h(relative(0.5))
                    .overflow_y_scroll()
                    .p(px(16.))
                    .gap(px(8.))
                    .children(facts.map(|(name, value)| fact(name, value))),
            )
            .child(div().flex_none().px(px(16.)).pb(px(8.)).child(name))
            .child(
                div()
                    .id("operation-text")
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .child(
                        Editor::new(text)
                            .readonly(true)
                            .bordered(false)
                            .aria_label(name)
                            .font_family(cx.theme().mono_font_family.clone())
                            .h(relative(1.)),
                    ),
            )
            .children(stop.map(|stop| {
                h_flex()
                    .h(px(52.))
                    .flex_none()
                    .px(px(16.))
                    .justify_end()
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(stop)
            }));
        Some(shown.into_any_element())
    }
}

impl Render for MonitorView {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let summary = self.summary();
        let tab = |id: &'static str, name: &'static str, page: Page| {
            Button::new(id)
                .ghost()
                .small()
                .label(name)
                .selected(self.page == page)
                .on_click(cx.listener(move |this, _, window, cx| this.show(page, window, cx)))
        };
        let tabs = h_flex()
            .flex_none()
            .px(px(16.))
            .py(px(10.))
            .gap(px(4.))
            .child(tab("show-overview", "Overview", Page::Overview))
            .when(self.connection.may_look_into(), |this| {
                this.child(tab("show-operations", "Operations", Page::Operations))
                    .child(tab("show-profiler", "Profiler", Page::Profiler))
            })
            .child(tab("show-cluster", "Cluster", Page::Cluster));
        let error = match self.page {
            Page::Overview => &self.status_error,
            _ => &self.error,
        };
        let table = |table| DataTable::new(table).bordered(false).into_any_element();
        let shown = match self.page {
            Page::Overview => self.render_overview(cx),
            Page::Operations => table(&self.operations_table),
            Page::Profiler => table(&self.shapes_table),
            Page::Cluster => table(&self.members_table),
        };
        let actions = h_flex()
            .flex_none()
            .gap(px(8.))
            .child(
                Button::new("refresh")
                    .ghost()
                    .small()
                    .icon(IconName::RefreshCw)
                    .accessibility_label("Read again")
                    .tooltip("Read again")
                    .on_click(cx.listener(|this, _, window, cx| this.read(window, cx))),
            )
            .child(
                Button::new("live")
                    .outline()
                    .small()
                    .label(if self.live { "Pause" } else { "Resume" })
                    .tooltip("Reads every 5 seconds")
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.live = !this.live;
                        if this.live {
                            this.read(window, cx);
                        } else {
                            this._reading = Task::ready(());
                        }
                        cx.notify();
                    })),
            );
        let main = panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx)
                    .justify_between()
                    .child(title(format!("Monitor {}", self.name)))
                    .child(actions),
            )
            .child(tabs)
            .when(self.page == Page::Operations, |this| {
                this.child(
                    div().flex_none().px(px(16.)).pb(px(10.)).child(
                        Input::new(&self.filter)
                            .id("operations-filter")
                            .aria_label("Filter operations"),
                    ),
                )
            })
            .when(self.page == Page::Profiler, |this| {
                this.child(self.render_profiler(cx))
            })
            .when(self.page == Page::Cluster, |this| {
                this.children(self.render_warnings(cx))
            })
            .children(error.as_ref().map(|error| {
                let error = alert("monitor-error", error);
                div().flex_none().px(px(16.)).pb(px(10.)).child(error)
            }))
            .child(div().flex_1().min_h_0().child(shown))
            .child(
                h_flex()
                    .h(px(42.))
                    .flex_none()
                    .px(px(16.))
                    .border_t_1()
                    .border_color(cx.theme().border)
                    .child(
                        div()
                            .id("monitor-summary")
                            .role(Role::Status)
                            .aria_label(summary.clone())
                            .test_support()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(summary),
                    ),
            );
        h_flex().size_full().gap(px(8.)).child(main).children(
            self.render_beside(cx)
                .map(|beside| div().w(px(420.)).flex_none().h_full().child(beside)),
        )
    }
}
