//! Lets AI agents on this computer use the connections that are shared with them.

use crate::connect::{Connection, Find, READ_TIMEOUT};
use crate::edit::read_update;
use crate::indexes;
use crate::mcp_tools::*;
use crate::oidc_login::no_browser_opener;
use crate::pipeline::Pipeline;
use crate::profiles::{ConnectionMode, ConnectionProfile, READ_ONLY_MSG};
use crate::query_text::to_text;
use crate::sync::constant_time_eq;
use crate::uri::uri_requests_oidc;
use axum::extract::Request;
use axum::http::{
    header::{AUTHORIZATION, CONTENT_TYPE},
    StatusCode,
};
use axum::middleware::{from_fn, Next};
use axum::response::IntoResponse as _;
use base64::Engine as _;
use futures::future::{ready, BoxFuture, FutureExt as _};
use mongodb::bson::{doc, Bson, Document};
use rand::RngExt as _;
use rmcp::handler::server::router::tool::ToolRouter;
use rmcp::handler::server::wrapper::Parameters;
use rmcp::model::{ServerCapabilities, ServerConfig};
use rmcp::transport::streamable_http_server::{session::local::LocalSessionManager, StreamableHttpService};
use rmcp::{tool, tool_handler, tool_router, ServerHandler};
use serde::Serialize;
use serde_json::{json, Value};
use sha2::{Digest as _, Sha256};
use std::collections::BTreeMap;
use std::future::Future;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError, Weak};
use std::time::Duration;
use tokio::net::TcpListener;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;

const REFUSED: &str = " was refused by the user.";
const UNANSWERED: &str = " was not confirmed by the user in time";
/// Time to read what an agent wants, but silence is no yes.
pub const ANSWER_WITHIN: Duration = Duration::from_secs(120);
const COUNT_WITHIN: Duration = Duration::from_secs(10);

/// What agents may use, and who is told what they do.
pub struct Agents {
    version: &'static str,
    profiles: Vec<ConnectionProfile>,
    /// What the person opened.
    live: Mutex<Live>,
    events: mpsc::UnboundedSender<Event>,
    /// Held while the person is asked, about one write at a time.
    asking: tokio::sync::Mutex<()>,
}

type Live = BTreeMap<String, (usize, Arc<Connection>)>;

pub enum Event {
    Write(Write),
    Called(Call),
}

/// A write that waits for `answer`. Dropping it refuses the write.
pub struct Write {
    pub tool: &'static str,
    /// The name of the connection.
    pub connection: String,
    pub namespace: String,
    pub what: String,
    pub affects: Affects,
    /// What the person types to allow it, where the connection asks for that.
    pub type_name: Option<String>,
    pub answer: oneshot::Sender<bool>,
}

#[derive(Debug, PartialEq)]
pub enum Affects {
    /// Nothing that is there already.
    New,
    About(u64),
    /// It could not be counted.
    Unknown,
}

/// What an agent did. It leaves out what was looked for or written.
pub struct Call {
    pub tool: &'static str,
    pub place: String,
    pub said: String,
    pub ok: bool,
}

/// A connection of the person that agents see until this is dropped.
pub struct Shared {
    id: String,
    agents: Weak<Agents>,
}

impl Shared {
    pub fn id(&self) -> &str {
        &self.id
    }
}

impl Drop for Shared {
    fn drop(&mut self) {
        if let Some(agents) = self.agents.upgrade() {
            lock(&agents.live).remove(&self.id);
        }
    }
}

fn lock(live: &Mutex<Live>) -> MutexGuard<'_, Live> {
    live.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Agents {
    pub fn new(version: &'static str, profiles: Vec<ConnectionProfile>) -> (Arc<Self>, mpsc::UnboundedReceiver<Event>) {
        let (events, told) = mpsc::unbounded_channel();
        (Arc::new(Self { version, profiles, live: Mutex::default(), events, asking: Default::default() }), told)
    }

    /// Shows agents a connection that the person opened, if its profile allows it.
    pub fn share(self: &Arc<Self>, profile_id: &str, connection: Arc<Connection>) -> Shared {
        let id = uuid::Uuid::new_v4().to_string();
        if let Some(ix) = self.shared_profile(profile_id) {
            lock(&self.live).insert(id.clone(), (ix, connection));
        }
        Shared { id, agents: Arc::downgrade(self) }
    }

    fn shared_profile(&self, id: &str) -> Option<usize> {
        self.profiles.iter().position(|profile| profile.id == id && profile.mcp_enabled)
    }
}

/// A secret that nobody can guess.
pub fn new_token() -> String {
    let bytes: [u8; 32] = rand::rng().random();
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Answers agents until it is dropped.
pub struct Server {
    port: u16,
    /// The only one that lasts: without it nobody is let in, and what agents
    /// opened is closed.
    open: Arc<Open>,
    serving: JoinHandle<()>,
}

struct Open {
    token: String,
    /// What agents opened.
    live: Mutex<Live>,
}

impl Drop for Server {
    fn drop(&mut self) {
        self.serving.abort();
    }
}

impl Server {
    /// Listens on this computer only. Port 0 takes any that is free.
    pub async fn start(port: u16, token: String, agents: Arc<Agents>) -> Result<Self, String> {
        if token.is_empty() {
            return Err("The server needs a token.".into());
        }
        let listener = TcpListener::bind(("127.0.0.1", port)).await.map_err(|error| match error.kind() {
            std::io::ErrorKind::AddrInUse => format!("Port {port} is in use. Another MQLens may have its server on."),
            _ => format!("Port {port} could not be opened: {error}"),
        })?;
        let port = listener.local_addr().map_err(|e| e.to_string())?.port();
        let open = Arc::new(Open { token, live: Mutex::default() });
        let (session, door) = (Arc::downgrade(&open), Arc::downgrade(&open));
        let service = StreamableHttpService::new(
            move || Ok(Session { tool_router: Session::tool_router(), agents: agents.clone(), open: session.clone() }),
            Arc::new(LocalSessionManager::default()),
            Default::default(),
        );
        let router = axum::Router::new().nest_service("/mcp", service).layer(from_fn(move |request, next| {
            let door = door.clone();
            async move { let_in(&door, request, next).await }
        }));
        let serving = tokio::spawn(async move {
            // It ends only when it is stopped.
            let _ = axum::serve(listener, router.into_make_service()).await;
        });
        Ok(Self { port, open, serving })
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub fn address(&self) -> String {
        format!("http://127.0.0.1:{}/mcp", self.port)
    }

    pub fn token(&self) -> &str {
        &self.open.token
    }
}

async fn let_in(door: &Weak<Open>, request: Request, next: Next) -> axum::response::Response {
    let presented = request.headers().get(AUTHORIZATION).and_then(|value| value.to_str().ok()?.strip_prefix("Bearer "));
    // Digests, so that the time it takes tells nothing about the token.
    let knows = presented
        .zip(door.upgrade())
        .is_some_and(|(presented, open)| constant_time_eq(&Sha256::digest(presented), &Sha256::digest(&open.token)));
    if !knows {
        let body = json!({ "error": "missing or invalid bearer token" });
        return (StatusCode::UNAUTHORIZED, [(CONTENT_TYPE, "application/json")], body.to_string()).into_response();
    }
    next.run(request).await
}

/// One agent's side of the server.
#[derive(Clone)]
struct Session {
    #[allow(dead_code)] // The macros use it.
    tool_router: ToolRouter<Self>,
    agents: Arc<Agents>,
    open: Weak<Open>,
}

const NO_CONNECTION: fn() -> String = || CONNECTION_NOT_FOUND.into();

/// The answer of a tool, and a few words on it for the person.
type Done<T> = Result<(T, String), String>;

fn some(count: usize, one: &str) -> String {
    format!("{count} {one}{}", if count == 1 { "" } else { "s" })
}

fn document(json: Value, what: &str) -> Result<Document, String> {
    match Bson::try_from(json).map_err(|e| format!("Invalid {what}: {e}"))? {
        Bson::Document(document) => Ok(document),
        _ => Err(format!("Invalid {what}: it must be an object")),
    }
}

fn typed(json: Option<String>, what: &str) -> Result<Document, String> {
    let json = serde_json::from_str(&non_empty_or_empty_object(json)).map_err(|e| format!("Invalid {what}: {e}"))?;
    document(json, what)
}

fn read_only_pipeline(stages: Vec<Value>) -> Result<Pipeline, String> {
    let stages = stages.into_iter().map(|stage| document(stage, "pipeline stage")).collect::<Result<Vec<_>, _>>()?;
    let pipeline = Pipeline(stages);
    if pipeline.writes().is_some() {
        return Err("aggregation stages $out/$merge are not allowed via MCP".into());
    }
    Ok(pipeline)
}

fn relaxed(document: Document) -> Value {
    Bson::Document(document).into_relaxed_extjson()
}

fn capped(documents: Vec<Document>) -> Result<(Vec<Value>, Option<String>), String> {
    cap_and_parse(documents.into_iter().map(|d| relaxed(d).to_string()).collect(), CAP_MAX_DOCS, CAP_MAX_BYTES)
}

impl Session {
    fn live(&self, id: &str) -> Option<(usize, Arc<Connection>)> {
        let theirs = self.open.upgrade()?;
        let found = lock(&theirs.live).get(id).cloned();
        found.or_else(|| lock(&self.agents.live).get(id).cloned())
    }

    fn told<T: Serialize>(&self, tool: &'static str, place: String, done: Done<T>) -> Result<String, String> {
        let (answer, said, ok) = match done {
            Ok((answer, said)) => (serde_json::to_string(&answer).map_err(|e| e.to_string()), said, true),
            Err(error) => {
                // What the agent is told is not for the person.
                let said = match error.strip_prefix(tool) {
                    Some(rest) if rest.starts_with(REFUSED) => "You refused it".into(),
                    Some(rest) if rest.starts_with(UNANSWERED) => "It was not allowed in time".into(),
                    _ => error.clone(),
                };
                (Err(error), said, false)
            }
        };
        let _ = self.agents.events.send(Event::Called(Call { tool, place, said, ok }));
        answer
    }

    /// Does `work` on a connection that agents may use, and tells about it.
    async fn on<T: Serialize, F: Future<Output = Done<T>> + Send>(
        &self,
        tool: &'static str,
        id: &str,
        at: &str,
        work: impl FnOnce(Arc<Connection>, String) -> F + Send,
    ) -> Result<String, String> {
        let Some((ix, connection)) = self.live(id) else {
            return self.told(tool, String::new(), Err::<((), _), _>(NO_CONNECTION()));
        };
        let name = self.agents.profiles[ix].name.clone();
        let place = if at.is_empty() { name.clone() } else { format!("{name}, {at}") };
        self.told(tool, place, work(connection, name).await)
    }

    /// Waits until the person allows a write.
    async fn allowed(&self, tool: &'static str, asked: Asked<'_>) -> Result<(), String> {
        let _asking = self.agents.asking.lock().await;
        let (answer, answered) = oneshot::channel();
        let Asked { connection, namespace, what, affects, type_name } = asked;
        let (what, affects) = (to_text(&what), affects.await);
        let write = Write { tool, connection, namespace: namespace.into(), what, affects, type_name, answer };
        let sent = self.agents.events.send(Event::Write(write));
        sent.map_err(|_| format!("{tool} needs the user's confirmation and MQLens could not ask for it."))?;
        match tokio::time::timeout(ANSWER_WITHIN, answered).await {
            // Agents may have been turned off in the meantime.
            Ok(Ok(true)) if self.open.strong_count() > 0 => Ok(()),
            Ok(Ok(false)) => Err(format!(
                "{tool}{REFUSED} Do not retry it; explain what you were \
                 going to change and let them decide."
            )),
            _ => Err(format!(
                "{tool}{UNANSWERED}, so nothing was changed. \
                 Ask again in your reply rather than retrying the tool."
            )),
        }
    }
}

struct Asked<'a> {
    connection: String,
    namespace: &'a str,
    what: Document,
    /// Counts when it is awaited, so that the person sees how it is then.
    affects: BoxFuture<'a, Affects>,
    type_name: Option<String>,
}

fn may_write(connection: &Connection, confirmed: bool, tool: &str) -> Result<(), String> {
    if connection.is_read_only() {
        return Err(READ_ONLY_MSG.into());
    }
    require_confirm(confirmed, tool)
}

/// How many documents a write is about, unless that takes too long to tell.
async fn affected(connection: &Connection, database: &str, collection: &str, query: &Find) -> Affects {
    match tokio::time::timeout(COUNT_WITHIN, connection.count_exactly(database, collection, query)).await {
        Ok(Ok(count)) => Affects::About(count),
        _ => Affects::Unknown,
    }
}

#[tool_router]
impl Session {
    #[tool(
        description = "Health check for the MQLens MCP server. Returns \"pong <version>\" — call this first to confirm the server is reachable and the bearer token is valid."
    )]
    async fn ping(&self) -> String {
        format!("pong {}", self.agents.version)
    }

    #[tool(
        description = "List MongoDB connection profiles opted in to MCP access (Settings → Connection Manager → \"Expose to MCP agents\"). Returns id/name/colorTag only — never a connection string. Call this before `connect`."
    )]
    async fn list_profiles(&self) -> Result<String, String> {
        let shared = self.agents.profiles.iter().filter(|profile| profile.mcp_enabled);
        let shared: Vec<_> = shared
            .map(|p| ProfileSummary { id: p.id.clone(), name: p.name.clone(), color_tag: p.color_tag.clone() })
            .collect();
        let said = some(shared.len(), "connection");
        self.told("list_profiles", String::new(), Ok((shared, said)))
    }

    #[tool(
        description = "List currently live MongoDB connections whose profile is opted in to MCP access. Use a returned id with `find`/`aggregate`/etc, or `connect` a not-yet-connected opted-in profile first."
    )]
    async fn list_connections(&self) -> Result<String, String> {
        #[derive(Serialize)]
        #[serde(rename_all = "camelCase")]
        struct Listed<'a> {
            id: String,
            profile_id: &'a str,
            name: &'a str,
            via_mcp: bool,
            mode: ConnectionMode,
        }
        let theirs = self.open.upgrade().map(|open| lock(&open.live).clone()).unwrap_or_default();
        let persons = lock(&self.agents.live).clone();
        let all = persons.into_iter().map(|one| (one, false)).chain(theirs.into_iter().map(|one| (one, true)));
        let all: Vec<_> = all
            .map(|((id, (ix, _)), via_mcp)| {
                let profile = &self.agents.profiles[ix];
                Listed { id, profile_id: &profile.id, name: &profile.name, via_mcp, mode: profile.connection_mode }
            })
            .collect();
        let said = some(all.len(), "open connection");
        self.told("list_connections", String::new(), Ok((all, said)))
    }

    #[tool(
        description = "Open a live connection to an MCP-opted-in profile (by id, from `list_profiles`). Returns {\"connectionId\": \"...\"} for use with every other data tool. Every window's sidebar shows this connection with a \"via MCP\" badge."
    )]
    async fn connect(&self, Parameters(args): Parameters<ConnectArgs>) -> Result<String, String> {
        let Some(ix) = self.agents.shared_profile(&args.profile_id) else {
            return self.told("connect", String::new(), Err::<((), _), _>(PROFILE_NOT_FOUND.into()));
        };
        let profile = &self.agents.profiles[ix];
        let opened = async {
            // An agent must not put a sign-in page on the person's screen.
            if uri_requests_oidc(&profile.uri) {
                return Err(OIDC_LOGIN_REQUIRED.to_string());
            }
            let connection = Connection::open(profile, no_browser_opener()).await?;
            let open = self.open.upgrade().ok_or_else(NO_CONNECTION)?;
            let id = uuid::Uuid::new_v4().to_string();
            lock(&open.live).insert(id.clone(), (ix, Arc::new(connection)));
            Ok((json!({ "connectionId": id }), "Connected".to_string()))
        };
        self.told("connect", profile.name.clone(), opened.await)
    }

    #[tool(
        description = "Close a connection previously opened by this MCP session's `connect` call. Cannot disconnect a connection a human opened via the app UI, even if its profile is opted in."
    )]
    async fn disconnect(&self, Parameters(args): Parameters<ConnectionIdArgs>) -> Result<String, String> {
        let closed = self.open.upgrade().and_then(|open| lock(&open.live).remove(&args.connection_id));
        let place = closed.as_ref().map(|(ix, _)| self.agents.profiles[*ix].name.clone()).unwrap_or_default();
        let done = closed.map(|_| (json!({ "disconnected": args.connection_id }), "Disconnected".to_string()));
        self.told("disconnect", place, done.ok_or_else(NO_CONNECTION))
    }

    #[tool(description = "List database names visible on a connection.")]
    async fn list_databases(&self, Parameters(args): Parameters<ConnectionIdArgs>) -> Result<String, String> {
        self.on("list_databases", &args.connection_id, "", |connection, _| async move {
            let names = connection.databases().await?;
            let said = some(names.len(), "database");
            Ok((names, said))
        })
        .await
    }

    #[tool(description = "List collections (and their type: collection/view/timeseries) in a database.")]
    async fn list_collections(&self, Parameters(args): Parameters<DatabaseArgs>) -> Result<String, String> {
        let DatabaseArgs { connection_id, database } = args;
        let at = database.clone();
        self.on("list_collections", &connection_id, &at, |connection, _| async move {
            let all = connection.collections(&database).await?;
            let said = some(all.len(), "collection");
            Ok((all, said))
        })
        .await
    }

    #[tool(
        description = "Run a MongoDB find query. Returns {\"documents\": [...relaxed EJSON...], \"count\"?, \"truncated\"?}. Results are capped (default 50 docs / 1MB; `limit` also caps at 200) — a non-null `truncated` means narrow the filter or lower `limit`."
    )]
    async fn find(&self, Parameters(args): Parameters<FindArgs>) -> Result<String, String> {
        let at = &format!("{}.{}", args.database, args.collection);
        let id = args.connection_id.clone();
        self.on("find", &id, at, |connection, _| async move {
            let query = Find {
                filter: typed(args.filter, "filter")?,
                sort: typed(args.sort, "sort")?,
                fields: typed(args.projection, "projection")?,
            };
            let size = normalize_find_limit(args.limit) as usize;
            let skip = args.skip.unwrap_or(0).max(0) as u64;
            let page = connection.find(&args.database, &args.collection, &query, skip, size).await?;
            let (documents, truncated) = capped(page.documents)?;
            let count = match args.include_count {
                Some(true) => Some(connection.count(&args.database, &args.collection, &query).await?),
                _ => None,
            };
            let said = some(documents.len(), "document");
            Ok((FindResult { documents, count, truncated }, said))
        })
        .await
    }

    #[tool(
        description = "Run a MongoDB aggregation pipeline. Returns {\"documents\": [...relaxed EJSON...], \"truncated\"?}. Real connections only (not the demo/mock data). Stages whose sole key is $out or $merge are rejected — MCP is read-only for aggregation."
    )]
    async fn aggregate(&self, Parameters(args): Parameters<AggregateArgs>) -> Result<String, String> {
        let at = &format!("{}.{}", args.database, args.collection);
        let id = args.connection_id.clone();
        self.on("aggregate", &id, at, |connection, _| async move {
            let pipeline = read_only_pipeline(args.pipeline)?;
            let page = connection.aggregate(&args.database, &args.collection, &pipeline, false).await?;
            let (documents, truncated) = capped(page.documents)?;
            let said = some(documents.len(), "document");
            Ok((AggregateResult { documents, truncated }, said))
        })
        .await
    }

    #[tool(
        description = "Explain a find filter or an aggregation pipeline (executionStats verbosity). Pass `pipeline` for an aggregate-style explain (real connections only) or `find_filter` for a find-style explain."
    )]
    async fn explain(&self, Parameters(args): Parameters<ExplainArgs>) -> Result<String, String> {
        let at = &format!("{}.{}", args.database, args.collection);
        let id = args.connection_id.clone();
        self.on("explain", &id, at, |connection, _| async move {
            let query = match args.pipeline {
                // Explaining runs it.
                Some(pipeline) => {
                    let stages = read_only_pipeline(pipeline)?.0;
                    doc! { "aggregate": &args.collection, "pipeline": stages, "cursor": {} }
                }
                None => doc! { "find": &args.collection, "filter": typed(args.find_filter, "filter")? },
            };
            let explained = connection.explain(&args.database, query).await?;
            Ok((relaxed(explained), "Explained".to_string()))
        })
        .await
    }

    #[tool(
        description = "Infer a collection's schema by sampling documents: per-field types, presence/coverage, and low-cardinality enum values. `sampleSize` defaults to 100, hard cap 1000."
    )]
    async fn schema_analysis(&self, Parameters(args): Parameters<SchemaAnalysisArgs>) -> Result<String, String> {
        let at = &format!("{}.{}", args.database, args.collection);
        let id = args.connection_id.clone();
        self.on("schema_analysis", &id, at, |connection, _| async move {
            let size = args.sample_size.filter(|size| *size > 0).unwrap_or(DEFAULT_SCHEMA_SAMPLE).min(1000);
            let report = connection.schema(&args.database, &args.collection, size as usize, false).await?;
            let said = some(report.fields.len(), "field");
            Ok((report, said))
        })
        .await
    }

    #[tool(
        description = "List a collection's indexes merged with usage stats (size, ops since last restart) where available. Mock/demo connections report indexes with no stats."
    )]
    async fn list_indexes(&self, Parameters(args): Parameters<CollectionArgs>) -> Result<String, String> {
        let at = &format!("{}.{}", args.database, args.collection);
        let id = args.connection_id.clone();
        self.on("list_indexes", &id, at, |connection, _| async move {
            let database = connection.client.database(&args.database);
            let specs = indexes::list(&database, &args.collection).await;
            let specs = specs.map_err(|e| format!("Failed to list indexes: {e}"))?;
            let used = connection.index_use(&args.database, &args.collection).await.unwrap_or_default();
            let one = |spec: Document| {
                let name = spec.get_str("name").unwrap_or_default().to_string();
                let used = used.get(&name);
                IndexWithStats {
                    keys: relaxed(spec.get_document("key").cloned().unwrap_or_default()).to_string(),
                    unique: indexes::is_set(&spec, "unique"),
                    sparse: indexes::is_set(&spec, "sparse"),
                    expire_after_seconds: indexes::ttl_seconds(&spec),
                    size_bytes: used.map(|used| used.size as i64),
                    ops: used.and_then(|used| used.uses).map(|uses| uses as i64),
                    name,
                }
            };
            let all: Vec<_> = specs.into_iter().map(one).collect();
            let said = match all.len() {
                1 => "1 index".into(),
                count => format!("{count} indexes"),
            };
            Ok((all, said))
        })
        .await
    }

    #[tool(
        description = "Insert one document. DESTRUCTIVE — requires `_confirm: true`. Before calling with `_confirm: true`, restate to the user exactly what will be inserted (the namespace and a summary of the document) and get their go-ahead. Without `_confirm: true` the call is rejected with an error telling you to do that; call again with `_confirm: true` once you have."
    )]
    async fn insert_one(&self, Parameters(args): Parameters<InsertOneArgs>) -> Result<String, String> {
        let at = &format!("{}.{}", args.database, args.collection);
        let id = args.connection_id.clone();
        self.on("insert_one", &id, at, |connection, name| async move {
            may_write(&connection, args._confirm, "insert_one")?;
            let document = document(args.document, "document")?;
            let asked = Asked {
                connection: name,
                namespace: at,
                what: document.clone(),
                affects: ready(Affects::New).boxed(),
                type_name: None,
            };
            self.allowed("insert_one", asked).await?;
            let id = connection.insert(&args.database, &args.collection, document).await?;
            Ok((InsertOneResult { inserted_id: id.into_relaxed_extjson() }, "You allowed it, 1 added".to_string()))
        })
        .await
    }

    #[tool(
        description = "Update every document matching `filter` using operators (e.g. {\"$set\": {...}}) — bare replacement documents are rejected. DESTRUCTIVE — requires `_confirm: true`. Before calling with `_confirm: true`, restate to the user exactly what will be modified (the namespace, the filter, and the update) and get their go-ahead. Without `_confirm: true` the call is rejected with an error telling you to do that; call again with `_confirm: true` once you have."
    )]
    async fn update_many(&self, Parameters(args): Parameters<UpdateManyArgs>) -> Result<String, String> {
        let at = &format!("{}.{}", args.database, args.collection);
        let id = args.connection_id.clone();
        self.on("update_many", &id, at, |connection, name| async move {
            may_write(&connection, args._confirm, "update_many")?;
            let query = Find { filter: document(args.filter, "filter")?, ..Default::default() };
            let update = args.update.to_string();
            read_update(&update)?;
            let shown = Bson::try_from(args.update).map_err(|e| format!("Invalid update: {e}"))?;
            let asked = Asked {
                connection: name,
                namespace: at,
                what: doc! { "filter": query.filter.clone(), "update": shown },
                affects: affected(&connection, &args.database, &args.collection, &query).boxed(),
                type_name: connection.asks_for_name().then(|| args.collection.clone()),
            };
            self.allowed("update_many", asked).await?;
            let changed = connection.update_many(&args.database, &args.collection, &query, &update, true).await?;
            Ok((UpdateManyResult { modified_count: changed }, format!("You allowed it, {changed} changed")))
        })
        .await
    }

    #[tool(
        description = "Delete every document matching `filter`. DESTRUCTIVE — requires `_confirm: true`. Before calling with `_confirm: true`, restate to the user exactly what will be deleted (the namespace and the filter) and get their go-ahead. Without `_confirm: true` the call is rejected with an error telling you to do that; call again with `_confirm: true` once you have."
    )]
    async fn delete_many(&self, Parameters(args): Parameters<DeleteManyArgs>) -> Result<String, String> {
        let at = &format!("{}.{}", args.database, args.collection);
        let id = args.connection_id.clone();
        self.on("delete_many", &id, at, |connection, name| async move {
            may_write(&connection, args._confirm, "delete_many")?;
            let query = Find { filter: document(args.filter, "filter")?, ..Default::default() };
            let asked = Asked {
                connection: name,
                namespace: at,
                what: doc! { "filter": query.filter.clone() },
                affects: affected(&connection, &args.database, &args.collection, &query).boxed(),
                type_name: connection.asks_for_name().then(|| args.collection.clone()),
            };
            self.allowed("delete_many", asked).await?;
            let gone = connection.delete_many(&args.database, &args.collection, &query, true).await?;
            Ok((DeleteManyResult { deleted_count: gone }, format!("You allowed it, {gone} deleted")))
        })
        .await
    }

    #[tool(
        description = "Create an index. `name` defaults to MongoDB's own naming convention (each key's field_direction joined by `_`, e.g. `email_1`) when omitted. DESTRUCTIVE — requires `_confirm: true`. Before calling with `_confirm: true`, restate to the user exactly what will be created (the namespace and the key spec) and get their go-ahead. Without `_confirm: true` the call is rejected with an error telling you to do that; call again with `_confirm: true` once you have."
    )]
    async fn create_index(&self, Parameters(args): Parameters<CreateIndexArgs>) -> Result<String, String> {
        let at = &format!("{}.{}", args.database, args.collection);
        let id = args.connection_id.clone();
        self.on("create_index", &id, at, |connection, name| async move {
            may_write(&connection, args._confirm, "create_index")?;
            let named = match args.name.filter(|name| !name.trim().is_empty()) {
                Some(name) => name,
                None => default_index_name(&args.keys)?,
            };
            let mut index = doc! { "key": document(args.keys, "keys")?, "name": named };
            for (option, on) in [("unique", args.unique), ("sparse", args.sparse)] {
                if on == Some(true) {
                    index.insert(option, true);
                }
            }
            let text = to_text(&index);
            self.allowed(
                "create_index",
                Asked {
                    connection: name,
                    namespace: at,
                    what: index,
                    affects: ready(Affects::New).boxed(),
                    type_name: None,
                },
            )
            .await?;
            let name = connection.create_index(&args.database, &args.collection, &text).await?;
            Ok((CreateIndexResult { name }, "You allowed it, 1 index created".to_string()))
        })
        .await
    }
}

#[tool_handler]
impl ServerHandler for Session {
    fn get_info(&self) -> ServerConfig {
        ServerConfig::new(ServerCapabilities::builder().enable_tools().build()).with_instructions(AGENT_INSTRUCTIONS)
    }
}

impl Connection {
    /// How the server runs `query`, which it does to tell.
    async fn explain(&self, database: &str, query: Document) -> Result<Document, String> {
        let within = READ_TIMEOUT.as_millis() as i64;
        let command = doc! { "explain": query, "verbosity": "executionStats", "maxTimeMS": within };
        self.client.database(database).run_command(command).await.map_err(|e| format!("Explain failed: {e}"))
    }
}
