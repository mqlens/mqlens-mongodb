//! The indexes of a collection.

use crate::connect::{refusal_of, Connection};
use crate::edit::SHAPE;
use crate::query_text::{parse, to_text};
use crate::server::pb::mqlens::v1::IndexStat;
use futures::stream::TryStreamExt;
use mongodb::bson::{doc, Bson, DateTime, Document};
use mongodb::Database;
use std::collections::HashMap;

/// Every index as the server lists it. As a raw command: the driver's
/// IndexModel drops what it does not know.
pub async fn list(database: &Database, collection: &str) -> mongodb::error::Result<Vec<Document>> {
    let listed = database.run_cursor_command(doc! { "listIndexes": collection }).await?;
    let mut specs: Vec<_> = listed.try_collect().await?;
    with_simple_collation(&mut specs);
    Ok(specs)
}

/// MongoDB lists the simple collation as no collation at all, while an index
/// created without one takes the collection's default, which `_id_` lists. On
/// such a collection this says so: a rebuild would otherwise change the index,
/// or fail on a type that takes no other collation.
pub fn with_simple_collation(specs: &mut [Document]) {
    let has_default = specs
        .iter()
        .any(|spec| spec.get_str("name").is_ok_and(|name| name == "_id_") && spec.contains_key("collation"));
    if has_default {
        for spec in specs.iter_mut().filter(|spec| !spec.contains_key("collation")) {
            spec.insert("collation", doc! { "locale": "simple" });
        }
    }
}

/// Whether a flag is on. An index built long ago can hold it as a number.
pub fn is_set(spec: &Document, field: &str) -> bool {
    match spec.get(field) {
        Some(Bson::Boolean(on)) => *on,
        Some(Bson::Int32(n)) => *n != 0,
        Some(Bson::Int64(n)) => *n != 0,
        Some(Bson::Double(n)) => *n != 0.0,
        _ => false,
    }
}

pub fn ttl_seconds(spec: &Document) -> Option<i64> {
    match spec.get("expireAfterSeconds") {
        Some(Bson::Int32(n)) => Some(i64::from(*n)),
        Some(Bson::Int64(n)) => Some(*n),
        Some(Bson::Double(n)) => Some(*n as i64),
        _ => None,
    }
}

pub const TTL_SINGLE_FIELD: &str = "A TTL index must have exactly one key field";
pub const TTL_NOT_ID: &str = "A TTL index cannot be on _id";
pub const TTL_RANGE: &str = "Expire after seconds must be a whole number from 0 to 2147483647";

pub fn check_ttl_seconds(seconds: i64) -> Result<(), String> {
    if (0..=i64::from(i32::MAX)).contains(&seconds) {
        Ok(())
    } else {
        Err(TTL_RANGE.to_string())
    }
}

/// MongoDB's rules for a TTL index: one field, not `_id`, a 32-bit expiry.
pub fn check_ttl(keys: &Document, seconds: i64) -> Result<(), String> {
    if keys.len() != 1 {
        return Err(TTL_SINGLE_FIELD.to_string());
    }
    if keys.contains_key("_id") {
        return Err(TTL_NOT_ID.to_string());
    }
    check_ttl_seconds(seconds)
}

/// A number of voting members, or the name of a quorum.
pub fn commit_quorum(value: &str) -> Bson {
    match value.parse::<i32>() {
        Ok(members) => Bson::Int32(members),
        Err(_) => Bson::String(value.to_string()),
    }
}

pub fn create_indexes_command(collection: &str, spec: Document, quorum: Option<&str>) -> Document {
    let mut command = doc! { "createIndexes": collection, "indexes": [spec] };
    if let Some(quorum) = quorum {
        command.insert("commitQuorum", commit_quorum(quorum));
    }
    command
}

/// An index, described for people.
#[derive(Clone, Debug, PartialEq)]
pub struct Index {
    pub name: String,
    /// The fields and their order, as `region ↑, total ↓`.
    pub keys: String,
    pub properties: Vec<String>,
    pub hidden: bool,
    /// Whether it does more than serve queries, such as keep duplicates out.
    pub works_alone: bool,
    /// The whole of it, as the server lists it.
    pub text: String,
}

/// What an index costs and does.
#[derive(Clone, Debug, PartialEq)]
pub struct Use {
    /// In bytes.
    pub size: u64,
    /// How many queries used it since `since`, on the server that answered.
    pub uses: Option<u64>,
    /// The day counting began, as `2026-12-31`.
    pub since: Option<String>,
}

impl Index {
    pub fn new(spec: &Document) -> Self {
        let empty = Document::new();
        let mut properties = Vec::new();
        let name = spec.get_str("name").unwrap_or_default();
        if name == "_id_" {
            properties.push("Default".to_string());
        }
        for (field, said) in [
            ("unique", "Unique"),
            ("prepareUnique", "Refuses new duplicates"),
            ("sparse", "Sparse"),
            ("hidden", "Hidden"),
        ] {
            if is_set(spec, field) {
                properties.push(said.into());
            }
        }
        properties.extend(ttl_seconds(spec).map(|seconds| format!("Expires after {}", duration(seconds))));
        if spec.contains_key("partialFilterExpression") {
            properties.push("Partial".into());
        }
        let collation = spec.get_document("collation").and_then(|collation| collation.get_str("locale"));
        properties.extend(collation.map(|locale| format!("Collation {locale}")));
        Self {
            name: name.into(),
            keys: keys_text(spec.get_document("key").unwrap_or(&empty), spec),
            properties,
            hidden: is_set(spec, "hidden"),
            works_alone: name == "_id_"
                || is_set(spec, "unique")
                || is_set(spec, "prepareUnique")
                || ttl_seconds(spec).is_some(),
            text: to_text(spec),
        }
    }
}

/// The largest unit that says it exactly.
fn duration(seconds: i64) -> String {
    let units = [(86_400, "day"), (3600, "hour"), (60, "minute"), (1, "second")];
    let (size, unit) = units.into_iter().find(|(size, _)| seconds != 0 && seconds % size == 0).unwrap_or((1, "second"));
    match seconds / size {
        1 => format!("1 {unit}"),
        count => format!("{count} {unit}s"),
    }
}

/// The server lists the fields of a text index apart, in `weights`.
fn keys_text(keys: &Document, spec: &Document) -> String {
    let one = |(field, kind): (&String, &Bson)| match kind {
        Bson::String(kind) if kind == "text" && field == "_fts" => {
            let fields = spec.get_document("weights").into_iter().flat_map(Document::keys);
            fields.map(|field| format!("{field} text")).collect::<Vec<_>>().join(", ")
        }
        Bson::String(kind) => format!("{field} {kind}"),
        _ if direction(kind) < 0.0 => format!("{field} ↓"),
        _ => format!("{field} ↑"),
    };
    keys.iter().filter(|(field, _)| *field != "_ftsx").map(one).collect::<Vec<_>>().join(", ")
}

fn direction(value: &Bson) -> f64 {
    match value {
        Bson::Int32(n) => f64::from(*n),
        Bson::Int64(n) => *n as f64,
        Bson::Double(n) => *n,
        _ => 1.0,
    }
}

fn number(value: Option<&Bson>) -> Option<u64> {
    value.map(direction).map(|n| n.max(0.0) as u64)
}

/// Reads `{ key: { status: 1 }, unique: true }`, and names it as the server's
/// own tools do if it has no name.
fn read_index(text: &str) -> Result<(String, Document), String> {
    let mut spec = parse(text)?;
    let keys = spec.get_document("key").ok().filter(|keys| !keys.is_empty());
    let keys = keys.ok_or("An index needs a key, as in { key: { field: 1 } }.")?;
    if let Some(seconds) = ttl_seconds(&spec) {
        check_ttl(keys, seconds)?;
    }
    let made = keys.iter().map(|(field, kind)| match kind {
        Bson::String(kind) => format!("{field}_{kind}"),
        kind => format!("{field}_{}", direction(kind)),
    });
    let made = made.collect::<Vec<_>>().join("_");
    let name = match spec.get("name") {
        None => made,
        Some(Bson::String(name)) => name.clone(),
        Some(_) => return Err("The name must be text.".into()),
    };
    spec.insert("name", name.clone());
    Ok((name, spec))
}

impl Connection {
    pub async fn indexes(&self, database: &str, collection: &str) -> Result<Vec<Index>, String> {
        if let Some(shared) = self.shared() {
            return Ok(shared.indexes(database, collection).await?.iter().map(Index::new).collect());
        }
        let specs = list(&self.client()?.database(database), collection).await;
        Ok(specs.map_err(|e| refusal_of("list", "the indexes", e))?.iter().map(Index::new).collect())
    }

    /// The size and use of each index by name. Not every account may ask, nor
    /// does every server count.
    pub async fn index_use(&self, database: &str, collection: &str) -> Result<HashMap<String, Use>, String> {
        if let Some(shared) = self.shared() {
            let day =
                |ms| DateTime::from_millis(ms).try_to_rfc3339_string().ok().map(|day| day.chars().take(10).collect());
            // Not counted, and not since a day, are the same to it.
            let used = |index: IndexStat| Use {
                size: index.size_bytes.max(0) as u64,
                uses: (index.since_ms > 0).then_some(index.ops.max(0) as u64),
                since: Some(index.since_ms).filter(|ms| *ms > 0).and_then(day),
            };
            let told = shared.index_stats(database, collection).await?.into_iter();
            return Ok(told.map(|index| (index.name.clone(), used(index))).collect());
        }
        let collection = self.client()?.database(database).collection::<Document>(collection);
        let failed = |e| refusal_of("measure", "the indexes", e);
        // One for each shard.
        let stats: Vec<Document> = collection
            .aggregate([doc! { "$collStats": { "storageStats": {} } }])
            .await
            .map_err(failed)?
            .try_collect()
            .await
            .map_err(failed)?;
        let mut found: HashMap<String, Use> = HashMap::new();
        for sizes in
            stats.iter().filter_map(|stats| stats.get_document("storageStats").ok()?.get_document("indexSizes").ok())
        {
            for (name, size) in sizes {
                let index = found.entry(name.clone()).or_insert(Use { size: 0, uses: None, since: None });
                index.size += number(Some(size)).unwrap_or(0);
            }
        }
        let counted: Vec<Document> = match collection.aggregate([doc! { "$indexStats": {} }]).await {
            Ok(counted) => counted.try_collect().await.unwrap_or_default(),
            Err(_) => Vec::new(),
        };
        for counted in &counted {
            let index = counted.get_str("name").ok().and_then(|name| found.get_mut(name));
            let (Some(index), Ok(accesses)) = (index, counted.get_document("accesses")) else { continue };
            index.uses = number(accesses.get("ops")).map(|uses| uses + index.uses.unwrap_or(0));
            let day = accesses.get_datetime("since").ok().and_then(|since| since.try_to_rfc3339_string().ok());
            let day = day.map(|day| day.chars().take(10).collect::<String>());
            // Counted since the last of them began.
            index.since = index.since.take().max(day);
        }
        Ok(found)
    }

    /// Creates an index from its text, and tells its name.
    pub async fn create_index(&self, database: &str, collection: &str, text: &str) -> Result<String, String> {
        self.may(SHAPE)?;
        let (name, spec) = read_index(text)?;
        let exists = || "This index already exists.".to_string();
        if let Some(shared) = self.shared() {
            // It does not tell afterwards. One like it with other options is refused.
            let held = shared.indexes(database, collection).await.unwrap_or_default();
            shared.create_index(database, collection, &spec).await?;
            let had = held.iter().any(|held| held.get_str("name") == Ok(&name));
            return if had { Err(exists()) } else { Ok(name) };
        }
        let command = create_indexes_command(collection, spec, None);
        let done = self.client()?.database(database).run_command(command).await;
        let done = done.map_err(|e| refusal_of("create", "the index", e))?;
        let (before, after) = (done.get("numIndexesBefore"), done.get("numIndexesAfter"));
        if before.is_some() && before == after {
            return Err(exists());
        }
        Ok(name)
    }

    /// A hidden index is kept up to date, but no query uses it.
    pub async fn hide_index(&self, database: &str, collection: &str, name: &str, hidden: bool) -> Result<(), String> {
        self.may(SHAPE)?;
        let command = doc! { "collMod": collection, "index": { "name": name, "hidden": hidden } };
        let done = self.client()?.database(database).run_command(command).await;
        done.map(drop).map_err(|e| refusal_of("change", "the index", e))
    }

    pub async fn drop_index(&self, database: &str, collection: &str, name: &str) -> Result<(), String> {
        self.may(SHAPE)?;
        match name {
            "_id_" => return Err("MongoDB needs the index on _id, so it cannot be dropped.".into()),
            // Every index there is.
            "*" => return Err("One index can be dropped at a time.".into()),
            _ => {}
        }
        if let Some(shared) = self.shared() {
            return shared.drop_index(database, collection, name).await;
        }
        self.writable(database, collection)?.drop_index(name).await.map_err(|e| refusal_of("drop", "the index", e))
    }
}
