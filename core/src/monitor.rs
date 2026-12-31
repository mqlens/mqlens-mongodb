//! What a server is doing, and how it is.

use crate::connect::{refusal_of, Connection, READ_TIMEOUT};
use crate::edit::ADMIN;
use crate::query_text::{one_line, to_text};
use crate::watch::{label, moment};
use futures::TryStreamExt;
use mongodb::bson::{doc, Bson, Document, RawDocumentBuf};
use mongodb::error::{Error, ErrorKind};

/// How many operations are listed at once.
const MOST: i64 = 200;
/// By which the question for operations is known, to leave it out.
const ASKING: &str = "MQLens monitor";
const UNAUTHORIZED: i32 = 13;

#[derive(Clone, Debug, PartialEq)]
pub struct Operation {
    pub id: String,
    /// The collection, or only the database.
    pub place: String,
    /// "Find", "Create indexes".
    pub kind: String,
    /// How it finds documents, if it does.
    pub plan: String,
    pub running: String,
    /// The name of the program, or else its address.
    pub client: String,
    pub address: String,
    pub user: String,
    /// How far it is, if it tells.
    pub progress: String,
    /// Whether it waits for a lock.
    pub waiting: bool,
    pub text: String,
    key: Bson,
}

/// What a server counts, at one moment.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Status {
    pub version: String,
    /// The replica set it is in.
    pub set: Option<String>,
    pub up: String,
    pub open: u64,
    /// Nothing if it is not told.
    pub active: Option<u64>,
    pub most: u64,
    /// The bytes in use, and how many there may be.
    pub cache: Option<(u64, u64)>,
    millis: u64,
    counts: [u64; 7],
}

/// How much happened in a second.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Rates {
    pub query: f64,
    pub insert: f64,
    pub update: f64,
    pub delete: f64,
    pub command: f64,
    pub received: f64,
    pub sent: f64,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Cluster {
    Alone,
    Sharded,
    Set { name: String, members: Vec<Member> },
}

#[derive(Clone, Debug, PartialEq)]
pub struct Member {
    pub name: String,
    pub state: String,
    pub reachable: bool,
    /// Seconds behind the primary.
    pub behind: Option<f64>,
    pub ping: Option<u64>,
    pub up: String,
    /// The member it copies from.
    pub from: String,
    /// What it last said, when something is wrong.
    pub said: String,
}

async fn operations_of(client: &mongodb::Client, all: bool) -> Result<Vec<Operation>, Error> {
    let wanted = doc! {
        "active": true,
        "op": { "$ne": "none" },
        "command.comment": { "$ne": ASKING },
        // Every client waits for one of these all the time.
        "command.hello": { "$exists": false },
    };
    let stages = [
        doc! { "$currentOp": { "allUsers": all } },
        doc! { "$match": wanted },
        doc! { "$sort": { "microsecs_running": -1 } },
        doc! { "$limit": MOST },
    ];
    let admin = client.database("admin");
    let ask = admin.aggregate(stages).comment(ASKING).max_time(READ_TIMEOUT);
    ask.await?.map_ok(|operation| Operation::read(&operation)).try_collect().await
}

impl Connection {
    /// The operations that run now, the longest first, and whether those of
    /// other users are among them.
    pub async fn operations(&self) -> Result<(Vec<Operation>, bool), String> {
        if let Some(shared) = self.shared() {
            let mut operations = shared.operations().await?;
            operations.retain(|operation| {
                let command = operation.get_document("command");
                // Its own question, and what every client waits for.
                !command.is_ok_and(|command| command.contains_key("currentOp") || command.contains_key("hello"))
            });
            return Ok((operations.iter().map(Operation::read).collect(), true));
        }
        let client = self.client()?;
        match operations_of(client, true).await {
            Err(error) if code(&error) == Some(UNAUTHORIZED) => {
                let own = operations_of(client, false).await.map_err(|e| failed("operations", e))?;
                Ok((own, false))
            }
            all => Ok((all.map_err(|e| failed("operations", e))?, true)),
        }
    }

    /// Asks the server to stop it, which it does at its next chance.
    pub async fn stop_operation(&self, operation: &Operation) -> Result<(), String> {
        self.may(ADMIN)?;
        if let Some(shared) = self.shared() {
            return shared.stop_operation(&operation.id).await;
        }
        // Not a collection's, but guarded as a write to one is.
        self.writable("admin", "$cmd")?;
        self.admin("operation", doc! { "killOp": 1, "op": operation.key.clone() }).await.map(drop)
    }

    pub async fn status(&self) -> Result<Status, String> {
        if let Some(shared) = self.shared() {
            return Ok(Status::read(&shared.status().await?));
        }
        let status = self.admin("status", doc! { "serverStatus": 1, "metrics": 0, "locks": 0, "tcmalloc": 0 });
        Ok(Status::read(&status.await?))
    }

    pub async fn cluster(&self) -> Result<Cluster, String> {
        if let Some(shared) = self.shared() {
            let (kind, status) = shared.cluster().await?;
            return Ok(match kind.as_str() {
                "sharded" => Cluster::Sharded,
                "replicaSet" => Cluster::read(&status),
                _ => Cluster::Alone,
            });
        }
        let hello = self.admin("cluster", doc! { "hello": 1 }).await?;
        if hello.get_str("msg") == Ok("isdbgrid") {
            Ok(Cluster::Sharded)
        } else if !hello.contains_key("setName") {
            Ok(Cluster::Alone)
        } else {
            Ok(Cluster::read(&self.admin("cluster", doc! { "replSetGetStatus": 1 }).await?))
        }
    }

    async fn admin(&self, what: &str, command: Document) -> Result<Document, String> {
        self.client()?.database("admin").run_command(command).await.map_err(|e| failed(what, e))
    }
}

fn code(error: &Error) -> Option<i32> {
    match error.kind.as_ref() {
        ErrorKind::Command(error) => Some(error.code),
        _ => None,
    }
}

fn failed(what: &str, error: Error) -> String {
    let unauthorized = code(&error) == Some(UNAUTHORIZED);
    let said = refusal_of("read", &format!("the {what}"), error);
    if unauthorized {
        format!("{}. Monitoring needs the clusterMonitor role.", said.trim_end_matches('.'))
    } else {
        said
    }
}

pub(crate) fn number(document: &Document, name: &str) -> f64 {
    match document.get(name) {
        Some(Bson::Int32(number)) => f64::from(*number),
        Some(Bson::Int64(number)) => *number as f64,
        Some(Bson::Double(number)) => *number,
        _ => 0.,
    }
}

fn text(document: &Document, name: &str) -> String {
    document.get_str(name).unwrap_or_default().into()
}

/// "0.8 s", "3 min 20 s", "12 days 4 h".
fn time(seconds: f64) -> String {
    let whole = seconds as u64;
    let days = if whole < 2 * 86_400 { "day" } else { "days" };
    match whole {
        0..10 => format!("{:.1} s", (seconds * 10.).floor() / 10.),
        10..60 => format!("{whole} s"),
        60..3600 => format!("{} min {} s", whole / 60, whole % 60),
        3600..86_400 => format!("{} h {} min", whole / 3600, whole % 3600 / 60),
        _ => format!("{} {days} {} h", whole / 86_400, whole % 86_400 / 3600),
    }
}

impl Operation {
    pub fn read(operation: &Document) -> Self {
        let mut command = operation.get_document("command").cloned().unwrap_or_default();
        let kind = match operation.get_str("op").unwrap_or_default() {
            "command" | "query" => command.keys().next().map(String::as_str).unwrap_or("query"),
            "remove" => "delete",
            "getmore" => "getMore",
            other => other,
        };
        let kind = label(kind);
        for name in ["lsid", "$clusterTime", "$db", "$readPreference"] {
            command.remove(name);
        }
        let place = operation.get_str("ns").unwrap_or_default();
        let plan = match operation.get_str("planSummary").unwrap_or_default() {
            plan if plan.contains("COLLSCAN") => "Collection scan",
            plan if plan.contains("IXSCAN") => "Index scan",
            "IDHACK" | "EXPRESS_IXSCAN" => "By _id",
            other => other,
        };
        let address = operation.get_str("client").or_else(|_| operation.get_str("client_s")).unwrap_or_default();
        let users = operation.get_array("effectiveUsers");
        let user = users.ok().and_then(|users| users.first()?.as_document());
        let progress = operation.get_document("progress").ok().filter(|progress| number(progress, "total") > 0.);
        let done = progress.map(|progress| 100. * number(progress, "done") / number(progress, "total"));
        let doing = text(operation, "msg");
        let running = match number(operation, "microsecs_running") {
            0. => number(operation, "secs_running"),
            micros => micros / 1e6,
        };
        Self {
            id: match operation.get("opid") {
                Some(Bson::String(id)) => id.clone(),
                Some(id) => id.to_string(),
                None => String::new(),
            },
            key: operation.get("opid").cloned().unwrap_or(Bson::Null),
            place: place.split_once(".$cmd").map_or(place, |(database, _)| database).into(),
            kind,
            plan: plan.into(),
            running: time(running),
            client: operation.get_str("appName").unwrap_or(address).into(),
            address: address.into(),
            user: user.map(|user| text(user, "user")).unwrap_or_default(),
            progress: match done {
                Some(done) if doing.is_empty() => format!("{done:.0}%"),
                Some(done) => format!("{doing}, {done:.0}%"),
                None => doing,
            },
            waiting: operation.get_bool("waitingForLock").unwrap_or(false),
            text: operation.get_str("cut").map_or_else(|_| to_text(&command), String::from),
        }
    }
}

impl Status {
    pub fn read(status: &Document) -> Self {
        let empty = Document::new();
        let part = |name| status.get_document(name).unwrap_or(&empty);
        let (connections, counters, network) = (part("connections"), part("opcounters"), part("network"));
        let counted = |name| number(counters, name) as u64;
        let open = number(connections, "current") as u64;
        let cache = part("wiredTiger").get_document("cache").ok();
        Self {
            version: text(status, "version"),
            set: part("repl").get_str("setName").ok().map(String::from),
            up: time(number(status, "uptime")),
            open,
            active: connections.contains_key("active").then(|| number(connections, "active") as u64),
            most: open + number(connections, "available") as u64,
            cache: cache.map(|cache| {
                let used = number(cache, "bytes currently in the cache") as u64;
                (used, number(cache, "maximum bytes configured") as u64)
            }),
            millis: number(status, "uptimeMillis") as u64,
            counts: [
                counted("query") + counted("getmore"),
                counted("insert"),
                counted("update"),
                counted("delete"),
                counted("command"),
                number(network, "bytesIn") as u64,
                number(network, "bytesOut") as u64,
            ],
        }
    }

    /// What happened after `before`. None if the server was restarted since.
    pub fn since(&self, before: &Self) -> Option<Rates> {
        let seconds = self.millis.checked_sub(before.millis).filter(|millis| *millis > 0)? as f64 / 1000.;
        let mut rates = [0.; 7];
        for (ix, rate) in rates.iter_mut().enumerate() {
            *rate = self.counts[ix].checked_sub(before.counts[ix])? as f64 / seconds;
        }
        let [query, insert, update, delete, command, received, sent] = rates;
        Some(Rates { query, insert, update, delete, command, received, sent })
    }
}

impl Cluster {
    /// Of the server's answer to `replSetGetStatus`.
    pub fn read(status: &Document) -> Self {
        let members = status.get_array("members").map(Vec::as_slice).unwrap_or_default();
        let members: Vec<_> = members.iter().filter_map(Bson::as_document).collect();
        let written = |member: &Document| {
            let date = member.get_datetime("lastAppliedWallTime").or_else(|_| member.get_datetime("optimeDate"));
            date.ok().map(|date| date.timestamp_millis())
        };
        let primary = members.iter().find(|member| member.get_str("stateStr") == Ok("PRIMARY"));
        let newest = primary.and_then(|primary| written(primary));
        let read = |member: &&Document| {
            let state = text(member, "stateStr");
            let reachable = number(member, "health") == 1.;
            let behind = newest.zip(written(member)).map(|(newest, last)| (newest - last).max(0) as f64 / 1000.);
            let copies = matches!(state.as_str(), "SECONDARY" | "RECOVERING");
            Member {
                name: text(member, "name"),
                state: if reachable { label(&state.to_lowercase()) } else { "Not reachable".into() },
                reachable,
                behind: behind.filter(|_| reachable && copies),
                ping: member.contains_key("pingMs").then(|| number(member, "pingMs") as u64),
                up: time(number(member, "uptime")),
                from: text(member, "syncSourceHost"),
                said: text(member, "lastHeartbeatMessage"),
            }
        };
        Cluster::Set { name: text(status, "set"), members: members.iter().map(read).collect() }
    }
}

/// How many of the last profiled operations are looked at.
const PROFILED: i64 = 2000;

#[derive(Clone, Debug, PartialEq)]
pub struct Profiling {
    /// 0 keeps nothing, 1 what is slow, 2 everything.
    pub level: i32,
    /// From how many milliseconds an operation is slow. All databases of a
    /// server share it.
    pub slow: i64,
}

/// Operations that differ only in their values.
#[derive(Clone, Debug, PartialEq)]
pub struct Shape {
    pub kind: String,
    pub collection: String,
    pub plan: String,
    pub shape: String,
    pub count: u64,
    /// In milliseconds, as the longest is.
    pub total: u64,
    pub longest: u64,
    pub last: String,
    /// The one that took longest.
    pub text: String,
}

impl Connection {
    pub async fn profiling(&self, database: &str) -> Result<Profiling, String> {
        if let Some(shared) = self.shared() {
            let (level, slow) = shared.profiling(database).await?;
            return Ok(Profiling { level: level as i32, slow });
        }
        let database = self.client()?.database(database);
        let ask = database.run_command(doc! { "profile": -1 });
        let status = ask.await.map_err(|e| refusal_of("read", "the profiler", e))?;
        Ok(Profiling { level: number(&status, "was") as i32, slow: number(&status, "slowms") as i64 })
    }

    pub async fn set_profiling(&self, database: &str, level: i32, slow: i64) -> Result<(), String> {
        self.may(ADMIN)?;
        if let Some(shared) = self.shared() {
            return shared.set_profiling(database, level, slow).await;
        }
        self.writable(database, "system.profile")?;
        let database = self.client()?.database(database);
        let set = database.run_command(doc! { "profile": level, "slowms": slow });
        set.await.map(drop).map_err(|e| refusal_of("change", "the profiler", e))
    }

    /// What the profiler has kept lately, what took most time first.
    pub async fn profiled(&self, database: &str) -> Result<Vec<Shape>, String> {
        let own = format!("{database}.system.profile");
        if let Some(shared) = self.shared() {
            let mut kept = shared.profiled(database).await?;
            kept.retain(|operation| operation.get_str("ns") != Ok(&own));
            return Ok(shapes(kept.iter().map(|operation| Shape::read(operation, database))));
        }
        let failed = |e| refusal_of("read", "the profiler", e);
        let kept = self.client()?.database(database).collection::<RawDocumentBuf>("system.profile");
        let others = doc! { "ns": { "$ne": own } };
        let find = kept.find(others).sort(doc! { "$natural": -1 }).limit(PROFILED).max_time(READ_TIMEOUT);
        let mut found = find.await.map_err(failed)?;
        let mut read = Vec::new();
        while let Some(operation) = found.try_next().await.map_err(failed)? {
            let operation = Document::try_from(operation.as_ref()).map_err(|e| failed(e.into()))?;
            read.push(Shape::read(&operation, database));
        }
        Ok(shapes(read.into_iter()))
    }
}

/// Puts together those that are alike, of which the newest come first.
fn shapes(kept: impl Iterator<Item = Shape>) -> Vec<Shape> {
    let mut shapes: Vec<Shape> = Vec::new();
    for one in kept {
        let same = shapes.iter_mut().find(|shape| {
            (&shape.shape, &shape.kind, &shape.collection, &shape.plan)
                == (&one.shape, &one.kind, &one.collection, &one.plan)
        });
        match same {
            // `last` is right already.
            Some(shape) => {
                shape.count += 1;
                shape.total += one.total;
                if one.longest > shape.longest {
                    (shape.longest, shape.text) = (one.longest, one.text);
                }
            }
            None => shapes.push(one),
        }
    }
    shapes.sort_by_key(|shape| std::cmp::Reverse(shape.total));
    shapes
}

impl Shape {
    fn read(kept: &Document, database: &str) -> Self {
        let operation = Operation::read(kept);
        let command = kept.get_document("originatingCommand").or_else(|_| kept.get_document("command"));
        let asked = command.ok().and_then(|command| {
            let names = ["filter", "query", "q", "pipeline"];
            names.iter().find_map(|name| command.get(name))
        });
        let shape = match asked {
            Some(Bson::Document(filter)) => one_line(&without_values(filter)),
            Some(Bson::Array(stages)) => {
                let stages = stages.iter().filter_map(Bson::as_document);
                stages.map(|stage| one_line(&without_values(stage))).collect::<Vec<_>>().join(", ")
            }
            _ => String::new(),
        };
        let took = number(kept, "millis") as u64;
        let prefix = format!("{database}.");
        Self {
            kind: operation.kind,
            collection: operation.place.strip_prefix(&prefix).unwrap_or_default().into(),
            plan: operation.plan,
            // Every value was put as this text.
            shape: shape.replace("\"?\"", "?"),
            count: 1,
            total: took,
            longest: took,
            last: kept.get_datetime("ts").ok().map(|date| moment(*date)).unwrap_or_default(),
            text: operation.text,
        }
    }
}

fn without_values(document: &Document) -> Document {
    let value = |value: &Bson| match value {
        Bson::Document(inner) => Bson::Document(without_values(inner)),
        // As of $or. The values of $in are one.
        Bson::Array(items) if items.iter().any(|item| item.as_document().is_some()) => {
            let items = items.iter().filter_map(Bson::as_document);
            Bson::Array(items.map(|item| Bson::Document(without_values(item))).collect())
        }
        _ => Bson::String("?".into()),
    };
    document.iter().map(|(name, inner)| (name.clone(), value(inner))).collect()
}
