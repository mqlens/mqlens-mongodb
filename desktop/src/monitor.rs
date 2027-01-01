//! What a server is doing, and how it is.

use crate::documents::Documents;
use crate::engine;
use crate::highlight;
use crate::indexes::bytes;
use crate::language::{known, t, tf};
use crate::workspace::{alert, bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Disableable as _, Selectable as _, Sizable as _, WindowExt as _,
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
    Databases(Vec<String>),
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
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let filter = cx.new(|cx| {
            InputState::new(window, cx)
                .placeholder(t("Part of a collection, type, client or command"))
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
            (t("Running"), 100.),
            (t("Type"), 120.),
            (t("Collection"), 210.),
            (t("Plan"), 120.),
            (t("Client"), 180.),
            (t("Operation"), 120.),
        ]);
        let members_table = table(&[
            (t("Member"), 240.),
            (t("State"), 110.),
            (t("Behind"), 100.),
            (t("Ping"), 80.),
            (t("Up"), 130.),
            (t("Copies from"), 220.),
        ]);
        let shapes_table = table(&[
            (t("Type"), 90.),
            (t("Collection"), 130.),
            (t("Count"), 70.),
            (t("Average"), 80.),
            (t("Total time"), 90.),
            (t("Shape"), 280.),
            (t("Plan"), 120.),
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
            databases: Vec::new(),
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
                            (Page::Profiler, None) => {
                                Told::Databases(connection.databases().await?)
                            }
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
            Ok(Told::Databases(names)) => self.databases = names,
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
                        known(&member.state),
                        behind.unwrap_or_default(),
                        ping.unwrap_or_default(),
                        known(&member.up),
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
                        known(&shape.plan),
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
                known(&operation.running),
                operation.kind.clone(),
                operation.place.clone(),
                known(&operation.plan),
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
        let mut warning = tf(
            "{operation} on {place}, running for {time}, by {client}. The client gets an error and may try again.",
            &[
                ("operation", &operation.kind),
                ("place", &operation.place),
                ("time", &known(&operation.running)),
                ("client", &operation.client),
            ],
        );
        if ["Update", "Insert", "Delete"].contains(&operation.kind.as_str()) {
            warning = format!("{warning} {}", t("What it has written so far stays."));
        }
        if operation.place.starts_with("local.") {
            let copies = t("The members of a replica set use this to copy changes.");
            warning = format!("{warning} {copies}");
        }
        window.open_alert_dialog(cx, move |dialog, _, _| {
            let (this, operation) = (this.clone(), operation.clone());
            dialog
                .confirm()
                .title(tf(
                    "Stop operation {id}?",
                    &[("id", &operation.id.to_string())],
                ))
                .description(warning.clone())
                .cancel_text(t("Keep it running"))
                .ok_text(t("Stop operation"))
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
            self.error = Some(t("Type a number of milliseconds.").into());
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
        match self.page {
            Page::Overview => match self.looks.back() {
                Some((status, _)) => {
                    let set = status.set.as_ref();
                    let up = known(&status.up);
                    let up = [("version", &*status.version), ("time", &up)];
                    match set {
                        Some(set) => tf(
                            "MongoDB {version}, replica set {set}, up {time}",
                            &[up[0], up[1], ("set", set)],
                        ),
                        None => tf("MongoDB {version}, up {time}", &up),
                    }
                }
                None if self.status_error.is_some() => String::new(),
                None => t("Reading").into(),
            },
            Page::Operations => match &self.operations {
                Some((_, all)) => {
                    let found = match self.listed.len() {
                        0 => t("No operations").into(),
                        1 => t("1 operation").into(),
                        count => tf("{count} operations", &[("count", &count.to_string())]),
                    };
                    match all {
                        true => found,
                        false => format!(
                            "{found}. {}",
                            t("Only your own can be seen without the clusterMonitor role")
                        ),
                    }
                }
                None if self.error.is_some() => String::new(),
                None => t("Reading").into(),
            },
            Page::Cluster => match &self.cluster {
                Some(Cluster::Alone) => {
                    t("This server stands alone. It is not in a replica set.").into()
                }
                Some(Cluster::Sharded) => {
                    t("This is a sharded cluster. Connect to a shard to see its members.").into()
                }
                Some(Cluster::Set { name, members }) => {
                    let members = match members.len() {
                        1 => t("1 member").into(),
                        count => tf("{count} members", &[("count", &count.to_string())]),
                    };
                    format!("{name}, {members}")
                }
                None if self.error.is_some() => String::new(),
                None => t("Reading").into(),
            },
            Page::Profiler => match (&self.database, &self.profiled) {
                (None, _) => t("Choose a database.").into(),
                (_, Some((profiling, shapes))) => {
                    let state = match profiling.level {
                        0 => t("The profiler is off.").into(),
                        1 => tf(
                            "The profiler keeps what takes over {count} ms.",
                            &[("count", &profiling.slow.to_string())],
                        ),
                        _ => t("The profiler keeps everything.").to_string(),
                    };
                    let shapes = match shapes.len() {
                        0 => t("No shapes").into(),
                        1 => t("1 shape").into(),
                        count => tf("{count} shapes", &[("count", &count.to_string())]),
                    };
                    format!("{state} {shapes}")
                }
                _ if self.error.is_some() => String::new(),
                _ => t("Reading").into(),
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
            0 => t("now").to_string(),
            seconds if seconds < 60 => tf("{time} ago", &[("time", &format!("{seconds} s"))]),
            seconds => {
                let time = format!("{} min {} s", seconds / 60, seconds % 60);
                tf("{time} ago", &[("time", &time)])
            }
        };
        let chart = LineChart::new(points)
            .id((id, 1usize))
            .accessibility_label(tf("{name} over the last five minutes", &[("name", name)]))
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
        let unknown = || t("Not known yet").to_string();
        let of = |part: &str, all: &str| tf("{done} of {total}", &[("done", part), ("total", all)]);
        let a_second = |number: f64| format!("{number:.0}");
        let size = |number: f64| bytes(number as u64);
        let all = |rates: &Rates| {
            rates.query + rates.insert + rates.update + rates.delete + rates.command
        };
        let operations = rates.as_ref();
        let kinds = operations.map(|rates| {
            tf(
                "Read {read}, insert {insert}, update {update}, delete {delete}, other {other}",
                &[
                    ("read", &a_second(rates.query)),
                    ("insert", &a_second(rates.insert)),
                    ("update", &a_second(rates.update)),
                    ("delete", &a_second(rates.delete)),
                    ("other", &a_second(rates.command)),
                ],
            )
        });
        let traffic = operations.map(|rates| {
            let values = [("in", &*size(rates.received)), ("out", &size(rates.sent))];
            tf("In {in}, out {out}", &values)
        });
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
                t("Operations"),
                (
                    operations.map_or_else(unknown, |rates| {
                        tf("{count} a second", &[("count", &a_second(all(rates)))])
                    }),
                    kinds.unwrap_or_default(),
                ),
                move |(_, rates)| rates.as_ref().map(all),
                a_second,
                cx,
            ))
            .child(self.card(
                "card-connections",
                t("Connections"),
                (
                    of(&status.open.to_string(), &status.most.to_string()),
                    status.active.map_or_else(String::new, |active| {
                        tf("{count} active", &[("count", &active.to_string())])
                    }),
                ),
                |(status, _)| Some(status.open as f64),
                a_second,
                cx,
            ))
            .child(self.card(
                "card-network",
                t("Network"),
                (
                    operations.map_or_else(unknown, |rates| {
                        let size = size(rates.received + rates.sent);
                        tf("{count} a second", &[("count", &size)])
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
                    t("Cache"),
                    (of(&bytes(used), &bytes(most)), String::new()),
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
                    let away = tf("{name} cannot be reached.", &[("name", &member.name)]);
                    Some(away + &said)
                }
                Some(behind) if behind > BEHIND => Some(tf(
                    "{name} is {count} seconds behind. Reads from it can miss recent writes.",
                    &[("name", &member.name), ("count", &format!("{behind:.0}"))],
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
            .label(label.unwrap_or_else(|| t("Database").into()))
            .dropdown_caret(true)
            .disabled(names.is_empty())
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
        let levels = [t("Off"), t("Slow only"), t("Everything")]
            .into_iter()
            .enumerate();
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
                            .child(t("Slow is over"))
                            .child(
                                Input::new(&self.limit)
                                    .id("slow-limit")
                                    .aria_label(t("Slow, in milliseconds"))
                                    .small()
                                    .w(px(80.)),
                            )
                            .child("ms")
                    }),
            )
            .when(writable, |this| {
                this.child(div().text_size(px(12.)).text_color(muted).child(
                    t("Keeping everything makes a busy server slower. All databases of the server share the limit."),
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
                    (t("Collection"), shown.place.clone()),
                    (t("Running"), known(&shown.running)),
                    (t("Plan"), known(&shown.plan)),
                    (t("Client"), client),
                    (t("User"), shown.user.clone()),
                    (t("Progress"), shown.progress.clone()),
                    (
                        t("Waiting"),
                        if shown.waiting { t("For a lock") } else { "" }.into(),
                    ),
                ];
                let stop = match now {
                    Some(_) if !self.connection.may_manage() => None,
                    Some(operation) => {
                        let operation = operation.clone();
                        let button = Button::new("stop-operation")
                            .danger()
                            .label(t("Stop operation"))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                this.ask_to_stop(&operation, window, cx)
                            }));
                        Some(button.into_any_element())
                    }
                    None => {
                        let over = t("This operation is over.");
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
                (heading, facts.to_vec(), t("Command"), text, stop)
            }
            Beside::Shape { shape, text } => {
                let facts = [
                    (t("Collection"), shape.collection.clone()),
                    (t("Shape"), shape.shape.clone()),
                    (t("Plan"), known(&shape.plan)),
                    (t("Count"), shape.count.to_string()),
                    (t("Longest"), format!("{} ms", shape.longest)),
                    (t("Last"), shape.last.clone()),
                ];
                (
                    shape.kind.clone(),
                    facts.to_vec(),
                    t("The slowest one"),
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
            .accessibility_label(t("Close"))
            .tooltip(t("Close"))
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
            .child(tab("show-overview", t("Overview"), Page::Overview))
            .when(self.connection.may_look_into(), |this| {
                this.child(tab("show-operations", t("Operations"), Page::Operations))
                    .child(tab("show-profiler", t("Profiler"), Page::Profiler))
            })
            .child(tab("show-cluster", t("Cluster"), Page::Cluster));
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
                    .accessibility_label(t("Read again"))
                    .tooltip(t("Read again"))
                    .on_click(cx.listener(|this, _, window, cx| this.read(window, cx))),
            )
            .child(
                Button::new("live")
                    .outline()
                    .small()
                    .label(if self.live { t("Pause") } else { t("Resume") })
                    .tooltip(t("Reads every 5 seconds"))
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
                    .child(title(tf("Monitor {name}", &[("name", &self.name)])))
                    .child(actions),
            )
            .child(tabs)
            .when(self.page == Page::Operations, |this| {
                this.child(
                    div().flex_none().px(px(16.)).pb(px(10.)).child(
                        Input::new(&self.filter)
                            .id("operations-filter")
                            .aria_label(t("Filter operations")),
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
