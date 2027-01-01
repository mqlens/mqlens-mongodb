//! What an unlocked vault opens to: the saved connections, and the databases and
//! documents of those that are open.

use crate::agents::AgentsView;
use crate::change::{ChangeView, Changed, Thing, What};
use crate::collection::{CollectionView, SaveView};
use crate::compare::{self, CompareView};
use crate::copy::{CopyEvent, CopyView, Target};
use crate::document::{Place, unless_unsaved};
use crate::dump::{self, DumpView};
use crate::engine;
use crate::files::FilesView;
use crate::generate::GenerateView;
use crate::import::{ImportEvent, ImportView};
use crate::language::{known, t, tf};
use crate::manage::{self, ManageView};
use crate::monitor::MonitorView;
use crate::restore::RestoreView;
use crate::servers::{ServerEvent, ServerView};
use crate::share::{self, ShareView};
use crate::shell::{self, ShellView};
use crate::tasks::{State, Tasks};
use crate::theme::danger_text;
use crate::users::UsersView;
use crate::watch::WatchView;
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::WindowExt as _;
use gpui_kit::component::{
    ActiveTheme as _, Icon, Sizable as _,
    button::{Button, ButtonVariants as _},
    h_flex,
    list::ListItem,
    menu::{PopupMenu, PopupMenuItem},
    spinner::Spinner,
    tree::{TreeEvent, TreeItem, TreeState, tree},
    v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    AnyElement, App, Context, Entity, FontWeight, Hsla, IntoElement, Role, SharedString,
    Subscription, Task, Window, div, px, rgb,
};
use mqlens_core::browse::CollectionInfo;
use mqlens_core::collections::OWN;
use mqlens_core::connect::Connection;
use mqlens_core::connection_test::{PhaseUpdate, TestPhase, test_saved};
use mqlens_core::files::buckets;
use mqlens_core::mcp::Shared;
use mqlens_core::oidc::{BrowserOpener, OidcError};
use mqlens_core::profiles::{ConnectionMode, ConnectionProfile};
use mqlens_core::server::accounts::ServerAccount;
use mqlens_core::server::signed_in::SharedConnection;
use mqlens_core::summary::summarize;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::sync::Arc;
use tokio::sync::mpsc::unbounded_channel;

/// The group of the tree that holds them.
const BUCKETS: &str = "GridFS buckets";

pub struct Workspace {
    saved: Vec<Saved>,
    /// Those opened through a server, numbered after the saved ones. One that is
    /// closed leaves its number unused.
    shared: Vec<Option<ThroughServer>>,
    servers: Vec<Entity<ServerView>>,
    /// Why there are none.
    servers_error: Option<SharedString>,
    tree: Entity<TreeState>,
    expanded: HashSet<SharedString>,
    /// What is on show instead of the connection list.
    showing: Option<Showing>,
    tasks: Entity<Tasks>,
    agents: Entity<AgentsView>,
    /// Tasks that may add a collection or a database, each with the database.
    adding: Vec<(usize, SharedString)>,
    _tree_events: [Subscription; 2],
    _tasks: Subscription,
}

struct Saved {
    profile: Arc<ConnectionProfile>,
    row: Row,
    link: Link,
    test: Option<Test>,
}

enum Link {
    Closed(Option<SharedString>),
    Opening(Attempt),
    Open(Open),
}

/// Reaching a server, to open it or to test it. Dropping this stops it.
struct Attempt {
    _work: Task<()>,
    /// Sends the user to a company sign-in, when the server asks for one.
    browser: Task<()>,
    /// The sign-in page the browser was sent to.
    page: Option<SharedString>,
}

#[derive(Default)]
struct Test {
    running: Option<Attempt>,
    steps: BTreeMap<TestPhase, Step>,
}

enum Step {
    Running,
    Passed,
    Failed(SharedString),
}

impl Test {
    fn step(&mut self, update: PhaseUpdate) {
        let step = match (update.status.as_str(), update.message) {
            ("ok", _) => Step::Passed,
            ("fail", message) => Step::Failed(message.unwrap_or_default().into()),
            _ => Step::Running,
        };
        self.steps.insert(update.phase, step);
    }

    fn end(&mut self, result: Result<(), String>) {
        self.running = None;
        let Err(error) = result else { return };
        let explained = self.failure().is_some();
        // The driver signs in while it waits for an answer, so a failed sign-in
        // leaves that step unfinished.
        self.steps
            .retain(|_, step| !(explained && matches!(step, Step::Running)));
        for step in self.steps.values_mut() {
            if matches!(step, Step::Running) {
                *step = Step::Failed(error.clone().into());
            }
        }
    }

    fn failure(&self) -> Option<(&TestPhase, &SharedString)> {
        self.steps.iter().find_map(|(phase, step)| match step {
            Step::Failed(error) => Some((phase, error)),
            _ => None,
        })
    }

    /// How it stands, as a screen reader says it.
    fn label(&self) -> SharedString {
        match self.failure() {
            Some((phase, error)) => tf(
                "{step} failed. {error}",
                &[("step", phase_name(phase)), ("error", error)],
            )
            .into(),
            None if self.running.is_some() => t("Testing").into(),
            None => t("The test passed.").into(),
        }
    }
}

fn phase_name(phase: &TestPhase) -> &'static str {
    match phase {
        TestPhase::Parse => t("Read the address"),
        TestPhase::Resolve => t("Find the host"),
        TestPhase::Connect => t("Reach the server"),
        TestPhase::Authenticate => t("Sign in through the browser"),
        TestPhase::Ping => t("Get an answer from MongoDB"),
    }
}

struct ThroughServer {
    server: usize,
    id: String,
    name: SharedString,
    open: Open,
}

struct Open {
    connection: Arc<Connection>,
    /// What a saved one also has: its place among those agents see, and the
    /// browser, as a company sign-in that runs out needs it again.
    _own: Option<(Shared, Task<()>)>,
    databases: Load<Vec<String>>,
    collections: HashMap<String, Load<Vec<CollectionInfo>>>,
    /// By the database each was opened for, and gone with the connection.
    shells: HashMap<String, Entity<ShellView>>,
}

impl Open {
    fn new(connection: Arc<Connection>, own: Option<(Shared, Task<()>)>) -> Self {
        Self {
            connection,
            _own: own,
            databases: Load::Failed("".into()),
            collections: HashMap::new(),
            shells: HashMap::new(),
        }
    }
}

enum Load<T> {
    Busy(#[allow(dead_code)] Task<()>),
    Ready(T),
    Failed(SharedString),
}

struct Showing {
    node: SharedString,
    view: View,
}

enum View {
    Collection(Entity<CollectionView>),
    Users(Entity<UsersView>),
    Files(Entity<FilesView>),
    Watch(Entity<WatchView>),
    Monitor(Entity<MonitorView>),
    Import(Entity<ImportView>),
    Dump(Entity<DumpView>),
    Share(Entity<ShareView>),
    Restore(Entity<RestoreView>),
    Shell(Entity<ShellView>),
    Generate(Entity<GenerateView>),
    Copy(Entity<CopyView>),
    Compare(Entity<CompareView>),
    Manage(Entity<ManageView>),
    Tasks,
    Agents,
}

/// What a tree row stands for, written as its id: "0/shop/Collections/orders",
/// "0//users" or "0/shop//changes", for no database or group has an empty name.
/// A collection's name may hold a slash, a database's may not.
#[derive(Debug, PartialEq)]
enum Node<'a> {
    Connection(usize),
    Database(usize, &'a str),
    Collection(usize, &'a str, &'a str),
    Users(usize),
    Monitor(usize),
    /// Of a database, or of the server when it has no name.
    Changes(usize, &'a str),
    Other,
}

impl<'a> Node<'a> {
    fn parse(id: &'a str) -> Self {
        let mut parts = id.splitn(4, '/');
        let Some(ix) = parts.next().and_then(|ix| ix.parse().ok()) else {
            return Node::Other;
        };
        match (parts.next(), parts.next(), parts.next()) {
            (None, ..) => Node::Connection(ix),
            (Some(""), Some("users"), None) => Node::Users(ix),
            (Some(""), Some("monitor"), None) => Node::Monitor(ix),
            (Some(""), Some("changes"), None) => Node::Changes(ix, ""),
            (Some(database), Some(""), Some("changes")) => Node::Changes(ix, database),
            (Some(database), None, _) => Node::Database(ix, database),
            (Some(database), Some(_), Some(collection)) => {
                Node::Collection(ix, database, collection)
            }
            _ => Node::Other,
        }
    }
}

/// Whether `node` is `parent` or below it.
fn belongs(node: &str, parent: &str) -> bool {
    let rest = node.strip_prefix(parent);
    rest.is_some_and(|rest| rest.is_empty() || rest.starts_with('/'))
}

impl Saved {
    fn attempt(&self) -> Option<&Attempt> {
        match &self.link {
            Link::Opening(attempt) => Some(attempt),
            _ => self.test.as_ref()?.running.as_ref(),
        }
    }

    fn attempt_mut(&mut self) -> Option<&mut Attempt> {
        match &mut self.link {
            Link::Opening(attempt) => Some(attempt),
            _ => self.test.as_mut()?.running.as_mut(),
        }
    }
}

/// What the list shows of a connection.
pub struct Row {
    name: SharedString,
    hosts: SharedString,
    topology: SharedString,
    sign_in: SharedString,
    safeguard: Option<SharedString>,
    /// None is the theme's own.
    color: Option<Hsla>,
}

impl Row {
    fn new(profile: &ConnectionProfile) -> Self {
        let summary = summarize(profile);
        Self {
            name: profile.name.clone().into(),
            hosts: summary.hosts.into(),
            topology: known(summary.topology).into(),
            sign_in: known(&summary.sign_in).into(),
            safeguard: safeguard(profile.connection_mode),
            color: profile.color_tag.as_deref().and_then(parse_color),
        }
    }

    /// Of one an MQLens Server shares, with what the account `may` do.
    pub fn shared(shared: &SharedConnection, may: SharedString) -> Self {
        Self {
            name: shared.name.clone().into(),
            hosts: shared.tags.join(", ").into(),
            topology: known(&shared.kind).into(),
            sign_in: may,
            safeguard: safeguard(shared.mode),
            color: None,
        }
    }

    /// The row as a screen reader says it.
    pub fn label(&self) -> SharedString {
        let mut parts = vec![&self.name, &self.hosts, &self.topology, &self.sign_in];
        parts.extend(&self.safeguard);
        parts.retain(|part| !part.is_empty());
        parts
            .iter()
            .map(|part| part.as_ref())
            .collect::<Vec<&str>>()
            .join(", ")
            .into()
    }
}

fn safeguard(mode: ConnectionMode) -> Option<SharedString> {
    match mode {
        ConnectionMode::Normal => None,
        ConnectionMode::ConfirmDestructive => Some(t("Confirm destructive").into()),
        ConnectionMode::ReadOnly => Some(t("Read-only").into()),
    }
}

fn parse_color(hex: &str) -> Option<Hsla> {
    let digits = hex.strip_prefix('#').filter(|digits| digits.len() == 6)?;
    u32::from_str_radix(digits, 16)
        .ok()
        .map(|value| rgb(value).into())
}

impl Workspace {
    pub fn new(
        profiles: Vec<ConnectionProfile>,
        servers: Result<Vec<ServerAccount>, String>,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Self {
        let tree = cx.new(|cx| TreeState::new(cx));
        let events = [
            cx.subscribe(&tree, |this, _, event, cx| match event {
                TreeEvent::Expanded(id) => {
                    this.expanded.insert(id.clone());
                    this.load(id, false, cx);
                }
                TreeEvent::Collapsed(id) => {
                    this.expanded.remove(id);
                }
            }),
            cx.observe_in(&tree, window, |this, tree, window, cx| {
                let selected = tree.read(cx).selected_item().map(|item| item.id.clone());
                if let Some(id) = selected {
                    this.show(id, window, cx);
                }
            }),
        ];
        let tasks = Tasks::all(cx);
        let watching = cx.observe(&tasks, |this, tasks, cx| {
            let runs = |(task, _): &mut (usize, _)| {
                let state = tasks.read(cx).state(*task);
                !matches!(state, Some((State::Running(_), _)))
            };
            let ended: Vec<_> = this.adding.extract_if(.., runs).collect();
            for (_, database) in ended {
                let connection = database.split('/').next().unwrap_or_default();
                this.load(connection, true, cx);
                this.load(&database, true, cx);
            }
            cx.notify();
        });
        let this = cx.entity().downgrade();
        window.on_window_should_close(cx, move |window, cx| {
            this.update(cx, |this, cx| this.may_close(window, cx))
                .unwrap_or(true)
        });
        let (servers, servers_error) = match servers {
            Ok(servers) => (servers, None),
            Err(error) => {
                let error = tf(
                    "MQLens could not read your MQLens Servers: {error}",
                    &[("error", &error)],
                );
                (Vec::new(), Some(error.into()))
            }
        };
        let agents = cx.new(|cx| AgentsView::new(profiles.clone(), window, cx));
        Self {
            saved: profiles
                .into_iter()
                .map(|profile| Saved {
                    row: Row::new(&profile),
                    profile: Arc::new(profile),
                    link: Link::Closed(None),
                    test: None,
                })
                .collect(),
            shared: Vec::new(),
            servers: servers
                .into_iter()
                .enumerate()
                .map(|(ix, account)| {
                    let view = cx.new(|cx| ServerView::new(ix, account, cx));
                    cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
                        this.on_server(ix, event, window, cx)
                    })
                    .detach();
                    view
                })
                .collect(),
            servers_error,
            tree,
            expanded: HashSet::new(),
            showing: None,
            tasks,
            agents,
            adding: Vec::new(),
            _tree_events: events,
            _tasks: watching,
        }
    }

    fn open_mut(&mut self, ix: usize) -> Option<&mut Open> {
        if let Some(through) = ix.checked_sub(self.saved.len()) {
            return Some(&mut self.shared.get_mut(through)?.as_mut()?.open);
        }
        match &mut self.saved[ix].link {
            Link::Open(open) => Some(open),
            _ => None,
        }
    }

    /// Every open connection, with its number and name.
    fn opens(&self) -> impl Iterator<Item = (usize, &SharedString, &Open)> {
        let saved = self.saved.iter().map(|saved| match &saved.link {
            Link::Open(open) => Some((&saved.row.name, open)),
            _ => None,
        });
        let shared = self.shared.iter();
        let shared = shared.map(|one| one.as_ref().map(|one| (&one.name, &one.open)));
        let all = saved.chain(shared).enumerate();
        all.filter_map(|(ix, open)| open.map(|(name, open)| (ix, name, open)))
    }

    fn open_named(&self, ix: usize) -> Option<(SharedString, &Open)> {
        let mut opens = self.opens().filter(|(other, ..)| *other == ix);
        opens.next().map(|(_, name, open)| (name.clone(), open))
    }

    /// Connects, stops connecting, or disconnects.
    fn toggle(&mut self, ix: usize, cx: &mut Context<Self>) {
        let saved = &mut self.saved[ix];
        if matches!(saved.link, Link::Closed(_)) {
            let profile = saved.profile.clone();
            let (browser, sent) = self.browser(ix, cx);
            let opened = engine::run(async move { Connection::open(&profile, browser).await });
            let saved = &mut self.saved[ix];
            saved.test = None;
            saved.link = Link::Opening(Attempt {
                _work: cx.spawn(async move |this, cx| {
                    let opened = opened.await;
                    this.update(cx, |this, cx| this.opened(ix, opened, cx)).ok();
                }),
                browser: sent,
                page: None,
            });
        } else {
            saved.link = Link::Closed(None);
            self.closed(ix, cx);
        }
        cx.notify();
    }

    /// Opens the page a company sign-in asks for, for as long as the task lives.
    fn browser(&self, ix: usize, cx: &mut Context<Self>) -> (BrowserOpener, Task<()>) {
        let (ask, mut asked) = unbounded_channel::<String>();
        let sent = cx.spawn(async move |this, cx| {
            while let Some(page) = asked.recv().await {
                this.update(cx, |this, cx| {
                    open_page(&page, cx);
                    if let Some(attempt) = this.saved[ix].attempt_mut() {
                        attempt.page = Some(page.into());
                        cx.notify();
                    }
                })
                .ok();
            }
        });
        let browser = move |page: &str| {
            ask.send(page.to_string())
                .map_err(|_| OidcError::BrowserLaunchFailed)
        };
        (Arc::new(browser), sent)
    }

    /// Tests a closed connection, or stops testing it.
    fn toggle_test(&mut self, ix: usize, cx: &mut Context<Self>) {
        cx.notify();
        let running = |test: Test| test.running.is_some();
        if self.saved[ix].test.take().is_some_and(running) {
            return;
        }
        let profile = self.saved[ix].profile.clone();
        let (browser, sent) = self.browser(ix, cx);
        let (tell, mut told) = unbounded_channel();
        let tested = engine::run(async move {
            let emit = move |update| drop(tell.send(update));
            test_saved(&profile, browser, &emit).await
        });
        let work = cx.spawn(async move |this, cx| {
            while let Some(update) = told.recv().await {
                this.update(cx, |this, cx| {
                    this.on_test(ix, cx, |test| test.step(update))
                })
                .ok();
            }
            let result = tested.await;
            this.update(cx, |this, cx| this.on_test(ix, cx, |test| test.end(result)))
                .ok();
        });
        let saved = &mut self.saved[ix];
        saved.link = Link::Closed(None);
        saved.test = Some(Test {
            running: Some(Attempt {
                _work: work,
                browser: sent,
                page: None,
            }),
            ..Test::default()
        });
    }

    fn on_test(&mut self, ix: usize, cx: &mut Context<Self>, change: impl FnOnce(&mut Test)) {
        if let Some(test) = &mut self.saved[ix].test {
            change(test);
            cx.notify();
        }
    }

    fn opened(&mut self, ix: usize, opened: Result<Connection, String>, cx: &mut Context<Self>) {
        let Saved { link, profile, .. } = &mut self.saved[ix];
        let Link::Opening(opening) = std::mem::replace(link, Link::Closed(None)) else {
            return;
        };
        match opened {
            Ok(connection) => {
                let connection = Arc::new(connection);
                let agents = &self.agents.read(cx).agents;
                let shared = agents.share(&profile.id, connection.clone());
                *link = Link::Open(Open::new(connection, Some((shared, opening.browser))));
                self.list(ix, cx);
            }
            Err(error) => *link = Link::Closed(Some(error.into())),
        }
        cx.notify();
    }

    fn list(&mut self, ix: usize, cx: &mut Context<Self>) {
        let id: SharedString = ix.to_string().into();
        self.expanded.insert(id.clone());
        self.load(&id, false, cx);
    }

    /// Opens or closes what a server shares.
    //
    // Agents do not get these: what they may do is chosen for saved ones only.
    fn on_server(
        &mut self,
        server: usize,
        event: &ServerEvent,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        match event {
            ServerEvent::Opened(shared, connection) => {
                self.shared.push(Some(ThroughServer {
                    server,
                    id: shared.id.clone(),
                    name: shared.name.clone().into(),
                    open: Open::new(connection.clone(), None),
                }));
                self.list(self.saved.len() + self.shared.len() - 1, cx);
            }
            ServerEvent::Closed(id) => {
                let is_it = |one: &mut ThroughServer| one.server == server && one.id == *id;
                let mut all = self.shared.iter_mut();
                if let Some(at) = all.position(|one| one.take_if(is_it).is_some()) {
                    self.closed(self.saved.len() + at, cx);
                }
            }
            ServerEvent::Manage(signed_in, name) => {
                let (signed_in, name) = (signed_in.clone(), name.clone());
                let view = cx.new(|cx| ManageView::new(signed_in, name, window, cx));
                cx.subscribe(&view, move |this, _, _: &manage::Closed, cx| {
                    this.showing = None;
                    this.select_shown(cx);
                    // What it shares may have changed.
                    this.servers[server].update(cx, |view, cx| view.read(cx));
                    cx.notify();
                })
                .detach();
                // No row of the tree has this name.
                let node = "manage".into();
                let view = View::Manage(view);
                self.showing = Some(Showing { node, view });
                self.select_shown(cx);
            }
        }
        cx.notify();
    }

    /// Takes what belongs to a closed connection off the screen.
    fn closed(&mut self, ix: usize, cx: &mut Context<Self>) {
        let id = ix.to_string();
        self.expanded.retain(|node| !belongs(node, &id));
        self.showing.take_if(|showing| belongs(&showing.node, &id));
        self.rebuild_tree(cx);
    }

    /// Lists what an expanded row holds, unless it is listed already and need
    /// not be `again`. A listing that failed is tried again.
    fn load(&mut self, id: &str, again: bool, cx: &mut Context<Self>) {
        match Node::parse(id) {
            Node::Connection(ix) => {
                let Some(open) = self.open_mut(ix) else {
                    return;
                };
                if !again && !matches!(open.databases, Load::Failed(_)) {
                    return;
                }
                let connection = open.connection.clone();
                let listed = engine::run(async move { connection.databases().await });
                let task = cx.spawn(async move |this, cx| {
                    let listed = listed.await;
                    this.update(cx, |this, cx| {
                        if let Some(open) = this.open_mut(ix) {
                            open.databases = Load::from(listed);
                            this.rebuild_tree(cx);
                        }
                    })
                    .ok();
                });
                // The old list stays until the new one is there.
                match open.databases {
                    Load::Ready(_) => task.detach(),
                    _ => open.databases = Load::Busy(task),
                }
            }
            Node::Database(ix, database) => {
                let Some(open) = self.open_mut(ix) else {
                    return;
                };
                let listed = open.collections.get(database);
                if !again && !matches!(listed, None | Some(Load::Failed(_))) {
                    return;
                }
                let connection = open.connection.clone();
                let name = database.to_string();
                let listed = engine::run(async move { connection.collections(&name).await });
                let name = database.to_string();
                let task = cx.spawn(async move |this, cx| {
                    let listed = listed.await;
                    this.update(cx, |this, cx| {
                        if let Some(open) = this.open_mut(ix) {
                            let group = format!("{ix}/{name}/Collections");
                            open.collections.insert(name, Load::from(listed));
                            this.expanded.insert(group.into());
                            this.rebuild_tree(cx);
                        }
                    })
                    .ok();
                });
                match open.collections.get(database) {
                    Some(Load::Ready(_)) => task.detach(),
                    _ => {
                        let database = database.to_string();
                        open.collections.insert(database, Load::Busy(task));
                    }
                }
            }
            _ => return,
        }
        self.rebuild_tree(cx);
    }

    /// Opens a collection, or the users and roles, if `id` is one of them.
    fn show(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        if !matches!(
            Node::parse(&id),
            Node::Collection(..) | Node::Users(_) | Node::Changes(..) | Node::Monitor(_)
        ) {
            return;
        }
        if self
            .showing
            .as_ref()
            .is_some_and(|showing| showing.node == id)
        {
            return;
        }
        if self.is_unsaved(cx) {
            self.select_shown(cx);
        }
        self.leave(window, cx, move |this, window, cx| {
            let view = match Node::parse(&id) {
                Node::Collection(ix, database, collection) => {
                    let Some(open) = this.open_mut(ix) else {
                        return;
                    };
                    let is_view = id.starts_with(&format!("{ix}/{database}/Views/"));
                    let place = Place {
                        writable: !open.connection.is_read_only() && !is_view,
                        is_view,
                        connection: open.connection.clone(),
                        database: database.into(),
                        collection: collection.into(),
                    };
                    if id.starts_with(&format!("{ix}/{database}/{BUCKETS}/")) {
                        View::Files(cx.new(|cx| FilesView::new(place, window, cx)))
                    } else {
                        let (database, source) = (place.database.clone(), place.collection.clone());
                        let view = cx.new(|cx| CollectionView::new(place, window, cx));
                        cx.subscribe_in(&view, window, move |this, _, event, window, cx| {
                            let SaveView(pipeline) = event;
                            let what = What::View {
                                database: database.clone(),
                                source: source.clone(),
                                pipeline: pipeline.clone(),
                            };
                            // The pipeline stays on show.
                            this.change(ix, what, None, false, window, cx);
                        })
                        .detach();
                        View::Collection(view)
                    }
                }
                Node::Users(ix) => {
                    let Some((server, open)) = this.open_named(ix) else {
                        return;
                    };
                    let connection = open.connection.clone();
                    View::Users(cx.new(|cx| UsersView::new(connection, server, window, cx)))
                }
                Node::Monitor(ix) => {
                    let Some((server, open)) = this.open_named(ix) else {
                        return;
                    };
                    let connection = open.connection.clone();
                    let names = match &open.databases {
                        Load::Ready(names) => names.clone(),
                        _ => Vec::new(),
                    };
                    View::Monitor(
                        cx.new(|cx| MonitorView::new(connection, server, names, window, cx)),
                    )
                }
                Node::Changes(ix, database) => {
                    let Some((server, open)) = this.open_named(ix) else {
                        return;
                    };
                    let connection = open.connection.clone();
                    let mut names: Vec<_> = match open.collections.get(database) {
                        Some(Load::Ready(collections)) => collections
                            .iter()
                            .filter(|collection| collection.collection_type != "view")
                            .map(|collection| collection.name.clone())
                            .collect(),
                        _ => Vec::new(),
                    };
                    names.sort();
                    let database = (!database.is_empty()).then(|| database.to_string());
                    let title = database.clone().map_or(server, Into::into);
                    View::Watch(
                        cx.new(|cx| WatchView::new(connection, title, database, names, window, cx)),
                    )
                }
                _ => return,
            };
            let node = id.clone();
            this.showing = Some(Showing { node, view });
            this.select_shown(cx);
            cx.notify();
        });
    }

    /// Asks for what `what` needs and does it. `node` is what goes, or goes by
    /// another name. What is made is shown if it `opens`.
    fn change(
        &mut self,
        ix: usize,
        what: What,
        node: Option<SharedString>,
        opens: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let Some(open) = self.open_mut(ix) else {
            return;
        };
        let connection = open.connection.clone();
        let goes = |showing: &Showing| {
            let node = node.as_ref();
            node.is_some_and(|node| belongs(&showing.node, node))
        };
        let unsaved = self.showing.as_ref().is_some_and(goes) && self.is_unsaved(cx);
        let view = ChangeView::open(connection, what, unsaved, window, cx);
        cx.subscribe_in(&view, window, move |this, _, changed, window, cx| {
            this.changed(ix, changed, node.as_deref(), opens, window, cx);
        })
        .detach();
    }

    fn changed(
        &mut self,
        ix: usize,
        changed: &Changed,
        gone: Option<&str>,
        opens: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        let mut opens = opens;
        if let Some(gone) = gone {
            let shown = |showing: &mut Showing| belongs(&showing.node, gone);
            opens = self.showing.take_if(shown).is_some();
            // Or the row, which is still there, would be shown again.
            self.select_shown(cx);
            self.expanded.retain(|node| !belongs(node, gone));
            if let (Node::Database(_, name), Some(open)) = (Node::parse(gone), self.open_mut(ix)) {
                open.collections.remove(name);
            }
        }
        self.load(&ix.to_string(), true, cx);
        if let Some(database) = &changed.database {
            let id = format!("{ix}/{database}");
            self.expanded.insert(id.clone().into());
            self.load(&id, true, cx);
            let made = changed.made.as_ref();
            if let Some((group, _)) = made.and_then(|made| made.split_once('/')) {
                self.expanded.insert(format!("{id}/{group}").into());
            }
            if let Some(made) = made.filter(|_| opens) {
                self.show(format!("{id}/{made}").into(), window, cx);
            }
        }
        cx.notify();
    }

    /// What can be done with a row of the tree.
    fn menu(&self, id: &SharedString, menu: PopupMenu, cx: &Context<Self>) -> PopupMenu {
        let (Node::Connection(ix) | Node::Database(ix, _) | Node::Collection(ix, ..)) =
            Node::parse(id)
        else {
            return menu;
        };
        let Some((_, _, open)) = self.opens().find(|open| open.0 == ix) else {
            return menu;
        };
        let writable = !open.connection.is_read_only();
        let shapes = open.connection.may_shape();
        let item = |name: &'static str, what: What, goes: bool| {
            let node = goes.then(|| id.clone());
            PopupMenuItem::new(name).on_click(cx.listener(move |this, _, window, cx| {
                this.change(ix, what.clone(), node.clone(), !goes, window, cx)
            }))
        };
        let again = {
            let id = id.clone();
            let again = cx.listener(move |this: &mut Self, _, _, cx| this.load(&id, true, cx));
            PopupMenuItem::new(t("Read again")).on_click(again)
        };
        let copy = {
            let id = id.clone();
            let copy = cx
                .listener(move |this: &mut Self, _, window, cx| this.copy(id.clone(), window, cx));
            PopupMenuItem::new(t("Copy to")).on_click(copy)
        };
        let dump = {
            let id = id.clone();
            let dump = cx
                .listener(move |this: &mut Self, _, window, cx| this.dump(id.clone(), window, cx));
            PopupMenuItem::new(t("Dump")).on_click(dump)
        };
        let shell = {
            let id = id.clone();
            let shell = cx
                .listener(move |this: &mut Self, _, window, cx| this.shell(id.clone(), window, cx));
            PopupMenuItem::new(t("Open shell")).on_click(shell)
        };
        let view = |database: &str, source: &str| What::View {
            database: database.into(),
            source: source.into(),
            pipeline: "[\n  { $match: {  } }\n]".into(),
        };
        match Node::parse(id) {
            Node::Connection(ix) => menu
                .item(again)
                // One of the whole server has its accounts too.
                .when(open.connection.may_look_into(), |menu| menu.item(dump))
                .when(shapes, |menu| {
                    let restore = cx.listener(move |this: &mut Self, _, window, cx| {
                        this.restore(ix, window, cx)
                    });
                    menu.item(PopupMenuItem::new(t("Restore")).on_click(restore))
                })
                .when(open.connection.may_manage(), |menu| menu.item(shell))
                .when(shapes, |menu| {
                    menu.item(item(t("New database"), What::Collection(None), false))
                }),
            Node::Database(_, database) => {
                let whole = Thing::Database(database.into());
                menu.item(again)
                    .item(copy)
                    .item(dump)
                    .when(open.connection.may_manage(), |menu| menu.item(shell))
                    .when(shapes, |menu| {
                        let collection = What::Collection(Some(database.into()));
                        menu.item(item(t("New collection"), collection, false))
                    })
                    .when(writable, |menu| {
                        let add = |generates| {
                            let id = id.clone();
                            cx.listener(move |this: &mut Self, _, window, cx| {
                                this.add_to(id.clone(), generates, window, cx)
                            })
                        };
                        let (import, generate) = (add(false), add(true));
                        menu.item(PopupMenuItem::new(t("Import")).on_click(import))
                            .item(PopupMenuItem::new(t("Generate")).on_click(generate))
                    })
                    .when(shapes, |menu| {
                        menu.item(item(t("New view"), view(database, ""), false))
                    })
                    .when(shapes && !OWN.contains(&database), |menu| {
                        menu.separator()
                            .item(item(t("Rename"), What::Rename(whole.clone()), true))
                            .item(item(t("Drop database"), What::Drop(whole), true).danger())
                    })
            }
            Node::Collection(_, database, name) => {
                let (place, name) = (database.to_string(), name.to_string());
                let group = id.strip_prefix(&format!("{ix}/{database}/"));
                let group = group.and_then(|rest| rest.split('/').next());
                let menu = menu.when(group != Some(BUCKETS), |menu| {
                    let id = id.clone();
                    let export = cx.listener(move |this: &mut Self, _, window, cx| {
                        this.open_page(id.clone(), window, cx, CollectionView::show_export)
                    });
                    menu.item(PopupMenuItem::new(t("Export")).on_click(export))
                });
                let copies = matches!(group, Some("Collections" | "Views"));
                let menu = menu.when(copies, |menu| {
                    let id = id.clone();
                    let compare = cx.listener(move |this: &mut Self, _, window, cx| {
                        this.compare(id.clone(), window, cx)
                    });
                    menu.item(copy)
                        .item(dump)
                        .item(PopupMenuItem::new(t("Compare with")).on_click(compare))
                });
                let menu = menu.when(writable && group == Some("Collections"), |menu| {
                    let there = id.clone();
                    let import = cx.listener(move |this: &mut Self, _, window, cx| {
                        this.open_page(there.clone(), window, cx, CollectionView::show_import)
                    });
                    let id = id.clone();
                    let generate = cx.listener(move |this: &mut Self, _, window, cx| {
                        this.open_page(id.clone(), window, cx, CollectionView::show_generate)
                    });
                    menu.item(PopupMenuItem::new(t("Import")).on_click(import))
                        .item(PopupMenuItem::new(t("Generate")).on_click(generate))
                });
                match group.filter(|_| shapes) {
                    Some("Collections") => {
                        let thing = Thing::Collection(place, name.clone());
                        menu.item(item(t("New view"), view(database, &name), false))
                            .separator()
                            .item(item(t("Rename"), What::Rename(thing.clone()), true))
                            .item(item(t("Drop collection"), What::Drop(thing), true).danger())
                    }
                    Some("Views") => {
                        let thing = Thing::View(place, name.clone());
                        menu.item(item(t("New view"), view(database, &name), false))
                            .separator()
                            .item(item(t("Drop view"), What::Drop(thing), true).danger())
                    }
                    Some(BUCKETS) => {
                        let thing = Thing::Bucket(place, name);
                        menu.item(item(t("Drop bucket"), What::Drop(thing), true).danger())
                    }
                    _ => menu,
                }
            }
            _ => menu,
        }
    }

    /// Opens the collection of a tree row, and there what `show` does.
    fn open_page(
        &mut self,
        id: SharedString,
        window: &mut Window,
        cx: &mut Context<Self>,
        show: fn(&mut CollectionView, &mut Window, &mut Context<CollectionView>),
    ) {
        self.show(id.clone(), window, cx);
        // Unless what is unsaved elsewhere keeps it from opening.
        if let Some(Showing {
            node,
            view: View::Collection(view),
        }) = &self.showing
            && *node == id
        {
            view.update(cx, |view, cx| show(view, window, cx));
        }
    }

    /// Keeps up with a page that adds to a collection of the database `id`.
    fn watch<V: gpui_kit::EventEmitter<ImportEvent> + 'static>(
        view: &Entity<V>,
        id: SharedString,
        cx: &mut Context<Self>,
    ) {
        cx.subscribe(view, move |this, _, event, cx| match event {
            ImportEvent::Started(task) => this.adding.push((*task, id.clone())),
            ImportEvent::Closed => {
                this.showing = None;
                this.select_shown(cx);
                cx.notify();
            }
        })
        .detach();
    }

    /// Imports or generates into a collection of the database of a tree row, or
    /// a new one.
    fn add_to(
        &mut self,
        id: SharedString,
        generates: bool,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        self.leave(window, cx, move |this, window, cx| {
            let Node::Database(ix, database) = Node::parse(&id) else {
                return;
            };
            let Some(open) = this.open_mut(ix) else {
                return;
            };
            let place = Place {
                connection: open.connection.clone(),
                database: database.into(),
                collection: String::new(),
                writable: true,
                is_view: false,
            };
            let view = if generates {
                let view = cx.new(|cx| GenerateView::new(place, window, cx));
                Self::watch(&view, id.clone(), cx);
                View::Generate(view)
            } else {
                let view = cx.new(|cx| ImportView::new(place, window, cx));
                Self::watch(&view, id.clone(), cx);
                View::Import(view)
            };
            // It goes with the database, and no row has this name.
            let node = format!("{id}//import").into();
            this.showing = Some(Showing { node, view });
            this.select_shown(cx);
            cx.notify();
        });
    }

    /// Writes the saved connections down.
    fn share(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let profiles = self.saved.iter().map(|saved| saved.profile.clone());
        let profiles = profiles.collect();
        let view = cx.new(|cx| ShareView::new(profiles, window, cx));
        cx.subscribe(&view, |this, _, _: &share::Closed, cx| {
            this.showing = None;
            this.select_shown(cx);
            cx.notify();
        })
        .detach();
        // No row of the tree has this name.
        let node = "share".into();
        let view = View::Share(view);
        self.showing = Some(Showing { node, view });
        self.select_shown(cx);
        cx.notify();
    }

    /// Writes a server, a database or a collection to files.
    fn dump(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx, move |this, window, cx| {
            let (ix, database, collection) = match Node::parse(&id) {
                Node::Connection(ix) => (ix, "", ""),
                Node::Database(ix, database) => (ix, database, ""),
                Node::Collection(ix, database, collection) => (ix, database, collection),
                _ => return,
            };
            let from = this.open_connections().into_iter().find(|to| to.ix == ix);
            let Some(from) = from else {
                return;
            };
            let place = Place {
                connection: from.connection,
                database: database.into(),
                collection: collection.into(),
                writable: false,
                is_view: false,
            };
            let view = cx.new(|cx| DumpView::new(place, &from.name, window, cx));
            cx.subscribe(&view, |this, _, _: &dump::Closed, cx| {
                this.showing = None;
                this.select_shown(cx);
                cx.notify();
            })
            .detach();
            // It goes with what is dumped, and no row has this name.
            let node = format!("{id}//dump").into();
            let view = View::Dump(view);
            this.showing = Some(Showing { node, view });
            this.select_shown(cx);
            cx.notify();
        });
    }

    /// Shows the shell of a database, or of the connection.
    fn shell(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx, move |this, window, cx| {
            let (ix, database) = match Node::parse(&id) {
                // Where mongosh starts by itself.
                Node::Connection(ix) => (ix, "test"),
                Node::Database(ix, database) => (ix, database),
                _ => return,
            };
            let Some(open) = this.open_mut(ix) else {
                return;
            };
            let view = match open.shells.get(database) {
                Some(view) => view.clone(),
                None => {
                    let connection = open.connection.clone();
                    let view = cx.new(|cx| ShellView::new(connection, database, window, cx));
                    cx.subscribe(&view, |this, _, _: &shell::Closed, cx| {
                        this.showing = None;
                        this.select_shown(cx);
                        cx.notify();
                    })
                    .detach();
                    if let Some(open) = this.open_mut(ix) {
                        open.shells.insert(database.into(), view.clone());
                    }
                    view
                }
            };
            let node = format!("{id}//shell").into();
            let view = View::Shell(view);
            this.showing = Some(Showing { node, view });
            this.select_shown(cx);
            cx.notify();
        });
    }

    /// Restores a dump to a connection.
    fn restore(&mut self, ix: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx, move |this, window, cx| {
            let to = this.open_connections().into_iter().find(|to| to.ix == ix);
            let Some(to) = to else {
                return;
            };
            let view = cx.new(|cx| RestoreView::new(to.connection, ix, to.name, window, cx));
            cx.subscribe(&view, Self::copied).detach();
            let node = format!("{ix}//restore").into();
            let view = View::Restore(view);
            this.showing = Some(Showing { node, view });
            this.select_shown(cx);
            cx.notify();
        });
    }

    /// Keeps up with a page that adds to databases.
    fn copied<V>(&mut self, _: Entity<V>, event: &CopyEvent, cx: &mut Context<Self>) {
        match event {
            CopyEvent::Started(task, ix, database) => {
                self.adding.push((*task, format!("{ix}/{database}").into()))
            }
            CopyEvent::Closed => {
                self.showing = None;
                self.select_shown(cx);
                cx.notify();
            }
        }
    }

    fn open_connections(&self) -> Vec<Target> {
        let targets = self.opens().map(|(ix, name, open)| Target {
            ix,
            name: name.clone(),
            connection: open.connection.clone(),
        });
        targets.collect()
    }

    /// Compares a collection with another one, on any open connection.
    fn compare(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx, move |this, window, cx| {
            let Node::Collection(ix, database, collection) = Node::parse(&id) else {
                return;
            };
            let targets = this.open_connections();
            let Some(source) = targets.iter().find(|to| to.ix == ix) else {
                return;
            };
            let place = Place {
                connection: source.connection.clone(),
                database: database.into(),
                collection: collection.into(),
                writable: false,
                is_view: false,
            };
            let view = cx.new(|cx| CompareView::new(place, ix, targets, window, cx));
            cx.subscribe(&view, |this, _, _: &compare::Closed, cx| {
                this.showing = None;
                this.select_shown(cx);
                cx.notify();
            })
            .detach();
            // It goes with what is compared, and no row has this name.
            let node = format!("{id}//compare").into();
            let view = View::Compare(view);
            this.showing = Some(Showing { node, view });
            this.select_shown(cx);
            cx.notify();
        });
    }

    /// Copies a collection, or a whole database, to an open connection.
    fn copy(&mut self, id: SharedString, window: &mut Window, cx: &mut Context<Self>) {
        self.leave(window, cx, move |this, window, cx| {
            let (ix, database, collection) = match Node::parse(&id) {
                Node::Database(ix, database) => (ix, database, ""),
                Node::Collection(ix, database, collection) => (ix, database, collection),
                _ => return,
            };
            let mut targets = this.open_connections();
            let Some(source) = targets.iter().find(|to| to.ix == ix) else {
                return;
            };
            let place = Place {
                connection: source.connection.clone(),
                database: database.into(),
                collection: collection.into(),
                writable: false,
                is_view: false,
            };
            targets.retain(|to| !to.connection.is_read_only());
            let view = cx.new(|cx| CopyView::new(place, targets, window, cx));
            cx.subscribe(&view, Self::copied).detach();
            // It goes with what is copied, and no row has this name.
            let node = format!("{id}//copy").into();
            let view = View::Copy(view);
            this.showing = Some(Showing { node, view });
            this.select_shown(cx);
            cx.notify();
        });
    }

    /// Whether the window can go now. If not, the user is asked, and it closes
    /// when they agree.
    pub fn may_close(&mut self, window: &mut Window, cx: &mut Context<Self>) -> bool {
        // What still runs ends with the window.
        let unsaved = self.is_unsaved(cx) || self.tasks.read(cx).running() > 0;
        if unsaved && !window.has_active_dialog(cx) {
            unless_unsaved(self, unsaved, window, cx, |_, window, _| {
                window.remove_window()
            });
        }
        !unsaved
    }

    fn is_unsaved(&self, cx: &App) -> bool {
        let showing = self.showing.as_ref();
        showing.is_some_and(|showing| match &showing.view {
            View::Collection(view) => view.read(cx).is_unsaved(cx),
            View::Users(view) => view.read(cx).is_changed(cx),
            View::Files(view) => view.read(cx).is_changed(cx),
            View::Manage(view) => view.read(cx).is_changed(cx),
            View::Watch(_)
            | View::Monitor(_)
            | View::Import(_)
            | View::Dump(_)
            | View::Share(_)
            | View::Restore(_)
            // It stays as long as the connection does.
            | View::Shell(_)
            | View::Generate(_)
            | View::Copy(_)
            | View::Compare(_)
            | View::Tasks
            | View::Agents => false,
        })
    }

    /// Goes on with `then`, which leaves what is on show.
    fn leave(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
        then: impl Fn(&mut Self, &mut Window, &mut Context<Self>) + 'static,
    ) {
        let unsaved = self.is_unsaved(cx);
        unless_unsaved(self, unsaved, window, cx, then);
    }

    /// Selects what is on show in the tree.
    fn select_shown(&self, cx: &mut Context<Self>) {
        let node = self.showing.as_ref().map(|showing| showing.node.clone());
        self.tree.update(cx, |tree, cx| {
            let ix = node.and_then(|node| tree.index_of(&node));
            tree.set_selected_index(ix, cx);
        });
    }

    fn rebuild_tree(&mut self, cx: &mut Context<Self>) {
        let items: Vec<TreeItem> = self
            .opens()
            .map(|(ix, name, open)| {
                let id = ix.to_string();
                let mut children = open.databases.items(&id, |names| {
                    names
                        .iter()
                        .map(|name| self.database_item(&id, name, open))
                        .collect()
                });
                let mut own = vec![TreeItem::new(format!("{id}//monitor"), t("Monitor"))];
                if open.connection.may_look_into() {
                    own.push(TreeItem::new(format!("{id}//users"), t("Users and roles")));
                }
                own.push(TreeItem::new(format!("{id}//changes"), t("Live changes")));
                children.splice(0..0, own);
                self.folder(id, name.clone(), children)
            })
            .collect();
        let shown = self.showing.as_ref().map(|showing| showing.node.clone());
        self.tree.update(cx, |tree, cx| {
            let selected = tree.selected_item().map(|item| item.id.clone());
            tree.set_items(items, cx);
            let ix = selected.or(shown).and_then(|id| tree.index_of(&id));
            tree.set_selected_index(ix, cx);
        });
        cx.notify();
    }

    fn folder(
        &self,
        id: String,
        label: impl Into<SharedString>,
        children: Vec<TreeItem>,
    ) -> TreeItem {
        let expanded = self.expanded.contains(id.as_str());
        TreeItem::new(id, label)
            .folder(true)
            .expanded(expanded)
            .children(children)
    }

    fn database_item(&self, parent: &str, name: &str, open: &Open) -> TreeItem {
        let id = format!("{parent}/{name}");
        let children = match open.collections.get(name) {
            None => Vec::new(),
            Some(load) => load.items(&id, |collections| {
                let changes = TreeItem::new(format!("{id}//changes"), t("Live changes"));
                let groups = self.groups(&id, collections);
                [changes].into_iter().chain(groups).collect()
            }),
        };
        self.folder(id, name.to_string(), children)
    }

    fn groups(&self, parent: &str, collections: &[CollectionInfo]) -> Vec<TreeItem> {
        let mut groups = [
            ("Collections", Vec::new()),
            ("Views", Vec::new()),
            (BUCKETS, Vec::new()),
            ("System", Vec::new()),
        ];
        let names = collections
            .iter()
            .map(|collection| collection.name.as_str());
        groups[2].1 = buckets(names).into_iter().map(String::from).collect();
        let in_bucket = |name: &str| {
            let bucket = name.strip_suffix(".files").or(name.strip_suffix(".chunks"));
            bucket.is_some_and(|bucket| groups[2].1.iter().any(|other| other == bucket))
        };
        let others: Vec<_> = collections
            .iter()
            .filter(|collection| !in_bucket(&collection.name))
            .collect();
        for collection in others {
            let group = match collection.collection_type.as_str() {
                _ if collection.name.starts_with("system.") => 3,
                "view" => 1,
                _ => 0,
            };
            groups[group].1.push(collection.name.clone());
        }
        groups
            .into_iter()
            .filter(|(_, names)| !names.is_empty())
            .map(|(group, mut names)| {
                names.sort();
                let id = format!("{parent}/{group}");
                let label = format!("{}, {}", known(group), names.len());
                let children = names
                    .into_iter()
                    .map(|name| TreeItem::new(format!("{id}/{name}"), name))
                    .collect();
                self.folder(id, label, children)
            })
            .collect()
    }

    fn render_sidebar(&self, cx: &Context<Self>) -> impl IntoElement {
        let this = cx.entity();
        panel(cx)
            .w(px(280.))
            .flex_none()
            .child(
                Button::new("show-connections")
                    .ghost()
                    // With what fills the rest, the name is at the left.
                    .child(div().flex_1())
                    .m(px(8.))
                    .icon(IconName::Server)
                    .label(t("All connections"))
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.leave(window, cx, |this, _, cx| {
                            this.showing = None;
                            this.select_shown(cx);
                            cx.notify();
                        });
                    })),
            )
            .child(
                Button::new("show-tasks")
                    .ghost()
                    // With what fills the rest, the name is at the left.
                    .child(div().flex_1())
                    .mx(px(8.))
                    .mb(px(8.))
                    .icon(IconName::ListTodo)
                    .label(match self.tasks.read(cx).running() {
                        0 => t("Tasks").to_string(),
                        running => tf("Tasks, {count} running", &[("count", &running.to_string())]),
                    })
                    .on_click(cx.listener(|this, _, window, cx| {
                        this.leave(window, cx, |this, _, cx| {
                            // No row of the tree has this name.
                            let node = "tasks".into();
                            let view = View::Tasks;
                            this.showing = Some(Showing { node, view });
                            this.select_shown(cx);
                            cx.notify();
                        });
                    })),
            )
            .child(self.agents_button(cx).mx(px(8.)).mb(px(8.)))
            .child(
                div().flex_1().min_h_0().px(px(6.)).pb(px(6.)).child(
                    tree(&self.tree, |_, entry, _, _, cx| {
                        let item = entry.item();
                        let icon = match Node::parse(&item.id) {
                            _ if entry.is_disabled() => None,
                            Node::Connection(_) => Some(IconName::Server),
                            Node::Database(..) => Some(IconName::Database),
                            Node::Collection(..) if item.id.contains("/Views/") => {
                                Some(IconName::Eye)
                            }
                            Node::Collection(..) if item.id.contains(&format!("/{BUCKETS}/")) => {
                                Some(IconName::Archive)
                            }
                            Node::Collection(..) => Some(IconName::Layers),
                            Node::Users(_) => Some(IconName::Users),
                            Node::Changes(..) => Some(IconName::Activity),
                            Node::Monitor(_) => Some(IconName::Gauge),
                            Node::Other => Some(IconName::Folder),
                        };
                        let chevron = if entry.is_expanded() {
                            IconName::ChevronDown
                        } else {
                            IconName::ChevronRight
                        };
                        let muted = cx.theme().muted_foreground;
                        ListItem::new(item.id.clone())
                            .h(px(27.))
                            .py_0()
                            .px(px(6.))
                            .pl(px(6. + 13. * entry.depth() as f32))
                            .rounded(px(6.))
                            .text_size(px(13.))
                            .child(
                                h_flex()
                                    .gap(px(6.))
                                    .child(div().w(px(12.)).flex_none().when(
                                        entry.is_folder(),
                                        |slot| {
                                            slot.child(
                                                Icon::new(chevron)
                                                    .with_size(px(12.))
                                                    .text_color(muted),
                                            )
                                        },
                                    ))
                                    .children(icon.map(|icon| {
                                        Icon::new(icon).with_size(px(14.)).text_color(muted)
                                    }))
                                    .child(
                                        div()
                                            .flex_1()
                                            .min_w_0()
                                            .truncate()
                                            .child(item.label.clone()),
                                    ),
                            )
                    })
                    .context_menu(move |_, entry, menu, _, cx| {
                        let id = entry.item().id.clone();
                        this.update(cx, |this, cx| this.menu(&id, menu, cx))
                    }),
                ),
            )
    }

    fn agents_button(&self, cx: &Context<Self>) -> Button {
        Button::new("show-agents")
            .ghost()
            // With what fills the rest, the name is at the left.
            .child(div().flex_1())
            .icon(IconName::Plug)
            .label(match self.agents.read(cx).is_on() {
                true => t("AI agents, on"),
                false => t("AI agents"),
            })
            .on_click(cx.listener(|this, _, window, cx| {
                this.leave(window, cx, |this, _, cx| {
                    // No row of the tree has this name.
                    let node = "agents".into();
                    let view = View::Agents;
                    this.showing = Some(Showing { node, view });
                    this.select_shown(cx);
                    cx.notify();
                });
            }))
    }

    fn has_sidebar(&self, cx: &App) -> bool {
        let any_open = self.opens().next().is_some();
        let agents = matches!(&self.showing, Some(showing) if matches!(showing.view, View::Agents));
        // It brings its own.
        let manage =
            matches!(&self.showing, Some(showing) if matches!(showing.view, View::Manage(_)));
        if manage {
            return false;
        }
        any_open || agents || self.agents.read(cx).is_on() || !self.tasks.read(cx).is_empty()
    }

    fn render_connections(&self, cx: &Context<Self>) -> AnyElement {
        let muted = cx.theme().muted_foreground;
        panel(cx)
            .flex_1()
            .min_w_0()
            .child(
                bar(cx)
                    .child(title(t("Connections")))
                    .child(div().text_color(muted).child(self.saved.len().to_string()))
                    .child(div().flex_1())
                    .when(!self.has_sidebar(cx), |bar| {
                        bar.child(self.agents_button(cx))
                    })
                    .when(!self.saved.is_empty(), |bar| {
                        bar.child(
                            Button::new("export-connections")
                                .ghost()
                                .icon(IconName::Upload)
                                .label(t("Export"))
                                .on_click(
                                    cx.listener(|this, _, window, cx| this.share(window, cx)),
                                ),
                        )
                    }),
            )
            .child(
                v_flex()
                    .id("connections")
                    .role(Role::List)
                    .aria_label(t("Connections"))
                    .test_support()
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .p(px(8.))
                    .children(
                        self.saved
                            .iter()
                            .enumerate()
                            .map(|(ix, saved)| render_row(ix, saved, cx)),
                    )
                    .children(self.servers.iter().cloned())
                    .children(
                        self.servers_error
                            .as_ref()
                            .map(|error| div().p(px(10.)).child(alert("servers-error", error))),
                    )
                    .when(self.saved.is_empty() && self.servers.is_empty(), |list| {
                        list.child(
                            div()
                                .p(px(16.))
                                .text_color(muted)
                                .child(t("No saved connections yet.")),
                        )
                    }),
            )
            .into_any_element()
    }
}

impl<T> From<Result<T, String>> for Load<T> {
    fn from(result: Result<T, String>) -> Self {
        match result {
            Ok(value) => Load::Ready(value),
            Err(error) => Load::Failed(error.into()),
        }
    }
}

impl<T> Load<T> {
    /// The tree rows for this, or one row that says why there are none.
    fn items(&self, parent: &str, ready: impl FnOnce(&T) -> Vec<TreeItem>) -> Vec<TreeItem> {
        let note =
            |text: SharedString| vec![TreeItem::new(format!("{parent}//"), text).disabled(true)];
        match self {
            Load::Busy(_) => note(t("Loading").into()),
            Load::Failed(error) => note(error.clone()),
            Load::Ready(value) => {
                let items = ready(value);
                if items.is_empty() {
                    note(t("Empty").into())
                } else {
                    items
                }
            }
        }
    }
}

/// Opens a page in the user's browser. A scripted run can have the address
/// written to a file instead, to follow it there.
pub fn open_page(page: &str, cx: &App) {
    #[cfg(feature = "driver")]
    if let Some(file) = std::env::var_os("MQLENS_DRIVER_PAGE") {
        std::fs::write(file, page).expect("the page's address can be written");
        return;
    }
    cx.open_url(page);
}

pub fn panel(cx: &App) -> gpui_kit::Div {
    v_flex().h_full().rounded(px(12.)).bg(cx.theme().group_box)
}

/// `main`, and what is open beside it. A narrow window has room for one.
pub fn beside(
    main: impl IntoElement,
    open: Option<impl IntoElement>,
    window: &Window,
) -> gpui_kit::Div {
    let narrow = is_narrow(window);
    h_flex()
        .size_full()
        .gap(px(8.))
        .when(!narrow || open.is_none(), |this| this.child(main))
        .children(open.map(|open| {
            div()
                .h_full()
                .map(|this| {
                    if narrow {
                        this.flex_1().min_w_0()
                    } else {
                        this.w(px(420.)).flex_none()
                    }
                })
                .child(open)
        }))
}

pub fn is_narrow(window: &Window) -> bool {
    window.viewport_size().width < px(1100.)
}

pub fn bar(cx: &App) -> gpui_kit::Div {
    h_flex()
        .h(px(52.))
        .flex_none()
        .px(px(16.))
        .gap(px(10.))
        .border_b_1()
        .border_color(cx.theme().border)
}

pub fn title(text: impl Into<SharedString>) -> impl IntoElement {
    div()
        .truncate()
        .text_size(px(17.))
        .font_weight(FontWeight::SEMIBOLD)
        .child(text.into())
}

pub fn alert(id: impl Into<gpui_kit::ElementId>, error: &SharedString) -> impl IntoElement {
    Alert(id.into(), error.clone())
}

#[derive(IntoElement)]
struct Alert(gpui_kit::ElementId, SharedString);

impl RenderOnce for Alert {
    fn render(self, _: &mut Window, cx: &mut App) -> impl IntoElement {
        div()
            .id(self.0)
            .role(Role::Alert)
            .aria_label(self.1.clone())
            .test_support()
            .text_color(danger_text(cx))
            .child(self.1)
    }
}

fn render_sign_in(ix: usize, page: SharedString, cx: &App) -> impl IntoElement {
    let text = t("Finish signing in in your browser.");
    h_flex()
        .pl(px(42.))
        .pb(px(10.))
        .gap(px(12.))
        .child(
            div()
                .id(("sign-in", ix))
                .role(Role::Status)
                .aria_label(text)
                .test_support()
                .text_color(cx.theme().muted_foreground)
                .child(text),
        )
        .child(
            Button::new(("open-browser", ix))
                .link()
                .small()
                .label(t("Open browser again"))
                .on_click(move |_, _, cx| open_page(&page, cx)),
        )
}

fn render_test(ix: usize, test: &Test, cx: &App) -> impl IntoElement {
    let theme = cx.theme();
    v_flex()
        .id(("test-steps", ix))
        .role(Role::Status)
        .aria_label(test.label())
        .test_support()
        .pl(px(42.))
        .pb(px(10.))
        .gap(px(4.))
        .children(test.steps.iter().map(|(phase, step)| {
            let icon = |name, color| Icon::new(name).with_size(px(14.)).text_color(color);
            h_flex()
                .items_start()
                .gap(px(8.))
                .child(div().w(px(14.)).pt(px(3.)).flex_none().child(match step {
                    Step::Running => Spinner::new().small().into_any_element(),
                    Step::Passed => icon(IconName::Check, theme.success).into_any_element(),
                    Step::Failed(_) => icon(IconName::Close, danger_text(cx)).into_any_element(),
                }))
                .child(div().w(px(210.)).flex_none().child(phase_name(phase)))
                .child(
                    div()
                        .flex_1()
                        .min_w_0()
                        .text_color(danger_text(cx))
                        .children(match step {
                            Step::Failed(error) => Some(error.clone()),
                            _ => None,
                        }),
                )
        }))
}

/// What a row of the list says of a connection.
pub fn cells(row: &Row, cx: &App) -> gpui_kit::Div {
    let theme = cx.theme();
    let color = row.color.unwrap_or(theme.primary);
    h_flex()
        .h(px(54.))
        .gap(px(12.))
        .child(
            h_flex()
                .size(px(30.))
                .flex_none()
                .justify_center()
                .rounded(px(8.))
                .bg(color.opacity(0.16))
                .text_color(color)
                .child(Icon::new(IconName::Server).with_size(px(15.))),
        )
        .child(
            v_flex()
                .flex_1()
                .min_w(px(190.))
                .child(
                    div()
                        .truncate()
                        .font_weight(FontWeight::SEMIBOLD)
                        .child(row.name.clone()),
                )
                .child(
                    div()
                        .truncate()
                        .font_family(theme.mono_font_family.clone())
                        .text_size(px(12.))
                        .text_color(theme.muted_foreground)
                        .child(row.hosts.clone()),
                ),
        )
        .child(div().w(px(200.)).truncate().child(row.topology.clone()))
        .child(
            div()
                .w(px(140.))
                .truncate()
                .text_color(theme.muted_foreground)
                .child(row.sign_in.clone()),
        )
        .child(
            div()
                .w(px(160.))
                .children(row.safeguard.clone().map(|safeguard| {
                    h_flex()
                        .gap(px(6.))
                        .child(Icon::new(IconName::ShieldCheck).with_size(px(13.)))
                        .child(safeguard)
                })),
        )
}

fn render_row(ix: usize, saved: &Saved, cx: &Context<Workspace>) -> impl IntoElement {
    let theme = cx.theme();
    let row = &saved.row;
    let name = &[("name", row.name.as_ref())];
    let (action, label) = match saved.link {
        Link::Closed(_) => (t("Connect"), tf("Connect to {name}", name)),
        Link::Opening(_) => (t("Cancel"), tf("Cancel connecting to {name}", name)),
        Link::Open(_) => (t("Disconnect"), tf("Disconnect from {name}", name)),
    };
    let line = cells(row, cx)
        .child(
            div()
                .w(px(64.))
                .when(matches!(saved.link, Link::Closed(_)), |slot| {
                    let (action, label) = match saved.attempt() {
                        None => (t("Test"), tf("Test {name}", name)),
                        Some(_) => (t("Stop"), tf("Stop testing {name}", name)),
                    };
                    slot.child(
                        Button::new(("test", ix))
                            .ghost()
                            .small()
                            .w_full()
                            .label(action)
                            .accessibility_label(label)
                            .on_click(cx.listener(move |this, _, _, cx| this.toggle_test(ix, cx))),
                    )
                }),
        )
        // Not the button's own spinner, which would stop it taking the click.
        .child(
            div()
                .w(px(14.))
                .when(matches!(saved.link, Link::Opening(_)), |slot| {
                    slot.child(Spinner::new().small())
                }),
        )
        .child(
            Button::new(("connect", ix))
                .outline()
                .small()
                .w(px(96.))
                .label(action)
                .accessibility_label(label)
                .on_click(cx.listener(move |this, _, _, cx| this.toggle(ix, cx))),
        );
    let note = match &saved.link {
        Link::Closed(Some(error)) => Some(alert(("connect-error", ix), error)),
        _ => None,
    };
    let page = saved.attempt().and_then(|attempt| attempt.page.clone());
    v_flex()
        .id(("connection", ix))
        .role(Role::ListItem)
        .aria_label(row.label())
        .test_support()
        .flex_none()
        .px(px(10.))
        .rounded(px(8.))
        .hover(|style| style.bg(theme.list_hover))
        .child(line)
        .children(note.map(|note| div().pl(px(42.)).pb(px(10.)).child(note)))
        .children(saved.test.as_ref().map(|test| render_test(ix, test, cx)))
        .children(page.map(|page| render_sign_in(ix, page, cx)))
}

impl Render for Workspace {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        h_flex()
            .size_full()
            .gap(px(8.))
            .when(self.has_sidebar(cx), |row| {
                row.child(self.render_sidebar(cx))
            })
            .child(match &self.showing {
                Some(showing) => div()
                    .flex_1()
                    .min_w_0()
                    .h_full()
                    .child(match &showing.view {
                        View::Collection(view) => view.clone().into_any_element(),
                        View::Users(view) => view.clone().into_any_element(),
                        View::Files(view) => view.clone().into_any_element(),
                        View::Watch(view) => view.clone().into_any_element(),
                        View::Monitor(view) => view.clone().into_any_element(),
                        View::Import(view) => view.clone().into_any_element(),
                        View::Dump(view) => view.clone().into_any_element(),
                        View::Share(view) => view.clone().into_any_element(),
                        View::Restore(view) => view.clone().into_any_element(),
                        View::Shell(view) => view.clone().into_any_element(),
                        View::Generate(view) => view.clone().into_any_element(),
                        View::Copy(view) => view.clone().into_any_element(),
                        View::Compare(view) => view.clone().into_any_element(),
                        View::Manage(view) => view.clone().into_any_element(),
                        View::Tasks => self.tasks.clone().into_any_element(),
                        View::Agents => self.agents.clone().into_any_element(),
                    })
                    .into_any_element(),
                None => self.render_connections(cx),
            })
    }
}
