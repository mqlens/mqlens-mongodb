//! Compare two collections and copy the differences over (#212).
//!
//! A comparison runs as a background task and is kept in memory. A sync names
//! a comparison, never a list of writes, so what it does is always what the
//! user was shown. It reads every document again and leaves alone any that
//! changed since, and each write matches only the exact document just read.

use crate::db::documents::json_to_bson_document;
use crate::db::stored;
use crate::db::tasks::{fail_task, now_ms, prune_tasks, update_task};
use crate::state::LockExt;
use crate::write_guard::{guard_writable, WriteOp, CONFIRM_MSG};
use crate::{connection_is_mock, require_real_client, AppState, CopyFailure, CopySummary, TaskInfo};
use futures::stream::TryStreamExt;
use mongodb::bson::{doc, Bson, Document, RawDocumentBuf};
use mongodb::error::{Error, ErrorKind, WriteFailure};
use mongodb::Collection;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

const BATCH: usize = 200;
/// ponytail: differences are kept in memory, so they stop here and the user is
/// told to narrow the comparison or sync and compare again. Move them to a
/// local database if larger syncs matter.
const MAX_DIFFERENCES: usize = 100_000;
const KEPT_COMPARISONS: usize = 5;
const MAX_REPORTED_FAILURES: usize = 20;

#[derive(Clone, Debug, Deserialize, Serialize, PartialEq)]
pub struct Side {
    pub id: String,
    pub database: String,
    pub collection: String,
}

impl Side {
    fn name(&self) -> String {
        format!("{}.{}", self.database, self.collection)
    }

    /// Raw, because `Collection<Document>` rewrites some documents: see `stored`.
    fn open(&self, state: &AppState) -> Result<Collection<RawDocumentBuf>, String> {
        Ok(require_real_client(state, &self.id)?.database(&self.database).collection(&self.collection))
    }
}

#[derive(Clone, Debug, Deserialize, Serialize)]
pub struct CompareRequest {
    pub source: Side,
    pub target: Side,
    /// The field that says two documents are the same one.
    pub key: String,
    /// Extended JSON. A document is compared when either side matches it.
    pub filter: Option<String>,
    /// Dotted paths that do not count as a difference and that an update leaves
    /// alone. A new document is inserted whole, these included.
    #[serde(default)]
    pub ignore: Vec<String>,
}

#[derive(Clone, Copy, Debug, Deserialize, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum DiffKind {
    Added,
    Changed,
    Removed,
}

type Hash = [u8; 32];

/// A document on one side, as it was when compared.
#[derive(Debug)]
struct Seen {
    id: Bson,
    hash: Hash,
}

#[derive(Debug)]
struct Difference {
    key: Bson,
    source: Option<Seen>,
    target: Option<Seen>,
}

impl Difference {
    fn kind(&self) -> DiffKind {
        match (&self.source, &self.target) {
            (Some(_), Some(_)) => DiffKind::Changed,
            (Some(_), None) => DiffKind::Added,
            _ => DiffKind::Removed,
        }
    }
}

#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Counts {
    pub added: u64,
    pub changed: u64,
    pub removed: u64,
    pub identical: u64,
    /// More differences than are kept: only the kept ones can be shown or synced.
    pub truncated: bool,
}

#[derive(Debug)]
pub struct Comparison {
    task_id: String,
    request: CompareRequest,
    counts: Counts,
    differences: Vec<Difference>,
}

#[derive(Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DifferenceRow {
    /// Extended JSON, like the ids, so no number loses digits on the way.
    pub key: String,
    pub source_id: Option<String>,
    pub target_id: Option<String>,
}

#[derive(Debug, Serialize)]
pub struct ComparisonPage {
    pub counts: Counts,
    pub rows: Vec<DifferenceRow>,
}

#[derive(Clone, Copy, Debug, Default, Deserialize)]
pub struct SyncChoice {
    #[serde(default)]
    pub insert: bool,
    #[serde(default)]
    pub update: bool,
    #[serde(default)]
    pub delete: bool,
}

/// The value at a dotted path. Lists are not looked into.
fn at<'a>(doc: &'a Document, path: &str) -> Option<&'a Bson> {
    match path.split_once('.') {
        None => doc.get(path),
        Some((head, rest)) => at(doc.get_document(head).ok()?, rest),
    }
}

/// Removes a dotted path, and the parents left empty by it.
fn remove_path(doc: &mut Document, path: &str) {
    let Some((head, rest)) = path.split_once('.') else {
        doc.remove(path);
        return;
    };
    if let Ok(child) = doc.get_document_mut(head) {
        remove_path(child, rest);
        if child.is_empty() {
            doc.remove(head);
        }
    }
}

/// False when a parent holds something other than a document.
fn set_path(doc: &mut Document, path: &str, value: Bson) -> bool {
    let Some((head, rest)) = path.split_once('.') else {
        doc.insert(path, value);
        return true;
    };
    if !doc.contains_key(head) {
        doc.insert(head, Document::new());
    }
    doc.get_document_mut(head).is_ok_and(|child| set_path(child, rest, value))
}

fn sorted(value: Bson) -> Bson {
    match value {
        Bson::Document(doc) => Bson::Document(sorted_document(doc)),
        Bson::Array(items) => Bson::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn sorted_document(doc: Document) -> Document {
    let mut fields: Vec<(String, Bson)> = doc.into_iter().collect();
    fields.sort_by(|a, b| a.0.cmp(&b.0));
    fields.into_iter().map(|(name, value)| (name, sorted(value))).collect()
}

/// What a document says apart from ignored paths and the order of its fields.
/// Number types count: 1 and 1.0 are stored differently, so they differ.
fn fingerprint(doc: &Document, ignore: &[String]) -> Result<Hash, String> {
    let mut doc = doc.clone();
    for path in ignore {
        remove_path(&mut doc, path);
    }
    let bytes = mongodb::bson::to_vec(&sorted_document(doc)).map_err(|e| e.to_string())?;
    Ok(Sha256::digest(bytes).into())
}

/// A key as MongoDB matches it, where 1 and 1.0 are the same value.
fn lookup_key(key: &Bson) -> Result<Vec<u8>, String> {
    let key = match key {
        Bson::Int32(n) => Bson::Int64(i64::from(*n)),
        // Past 2^53 a double no longer names one integer.
        Bson::Double(n) if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 => Bson::Int64(*n as i64),
        other => other.clone(),
    };
    mongodb::bson::to_vec(&doc! { "k": key }).map_err(|e| e.to_string())
}

/// The target's new content: the source's, with the target's `_id` and its
/// own values at ignored paths. An error if the source leaves no place for one.
fn replacement(source: &Document, target: &Document, ignore: &[String]) -> Result<Document, String> {
    let mut new = source.clone();
    for path in ignore {
        remove_path(&mut new, path);
        if let Some(value) = at(target, path) {
            if !set_path(&mut new, path, value.clone()) {
                return Err(format!("The update would drop the ignored field \"{path}\", so it was left out."));
            }
        }
    }
    if let Some(id) = target.get("_id") {
        new.insert("_id", id.clone());
    }
    Ok(new)
}

/// The paths a comparison leaves out. Matched by another field, two documents
/// are expected to have their own `_id`s.
fn left_out(request: &CompareRequest) -> Vec<String> {
    let mut ignore = request.ignore.clone();
    if request.key != "_id" {
        ignore.push("_id".into());
    }
    ignore
}

fn key_of<'a>(doc: &'a Document, key: &str, side: &Side) -> Result<&'a Bson, String> {
    match at(doc, key) {
        None | Some(Bson::Null | Bson::Undefined | Bson::Array(_) | Bson::RegularExpression(_)) => Err(format!(
            "Some documents in {} have no single value in \"{key}\", so they cannot be matched by it. Choose another field or narrow the filter.",
            side.name()
        )),
        Some(value) => Ok(value),
    }
}

fn duplicate_key(key: &str, side: &Side) -> String {
    format!("Several documents in {} share the same \"{key}\". Choose a field that is unique.", side.name())
}

fn read_error(side: &Side, e: Error) -> String {
    format!("Could not read {}: {e}", side.name())
}

/// Files a document MongoDB returned for the `wanted` keys under its key.
///
/// MongoDB can see a match where the bytes differ: a collection that ignores
/// case, or a decimal equal to an integer. Read as "missing", such a document's
/// twin would be deleted, so the comparison stops instead.
fn file_under(
    found: &mut HashMap<Vec<u8>, Document>,
    wanted: &HashSet<Vec<u8>>,
    doc: Document,
    field: &str,
    side: &Side,
) -> Result<(), String> {
    let value = key_of(&doc, field, side)?;
    let key = lookup_key(value)?;
    if !wanted.contains(&key) {
        return Err(format!(
            "{} has a \"{field}\" that MongoDB matches to one written differently on the other side. These collections cannot be compared by this field.",
            side.name()
        ));
    }
    match found.insert(key, doc) {
        Some(_) => Err(duplicate_key(field, side)),
        None => Ok(()),
    }
}

/// The documents whose `field` is one of `keys`, by that field.
async fn lookup(
    coll: &Collection<RawDocumentBuf>,
    side: &Side,
    field: &str,
    keys: Vec<Bson>,
) -> Result<HashMap<Vec<u8>, Document>, String> {
    let mut found = HashMap::new();
    let wanted = keys.iter().map(lookup_key).collect::<Result<HashSet<_>, _>>()?;
    let mut cursor = coll.find(doc! { field: { "$in": keys } }).await.map_err(|e| read_error(side, e))?;
    while let Some(doc) = cursor.try_next().await.map_err(|e| read_error(side, e))? {
        file_under(&mut found, &wanted, stored(doc)?, field, side)?;
    }
    Ok(found)
}

/// Finds a key two documents share before anything is matched by it.
async fn refuse_duplicates(coll: &Collection<RawDocumentBuf>, side: &Side, key: &str) -> Result<(), String> {
    if key == "_id" {
        return Ok(());
    }
    let mut cursor = coll
        .aggregate([
            doc! { "$match": { key: { "$ne": Bson::Null } } },
            doc! { "$group": { "_id": format!("${key}"), "n": { "$sum": 1 } } },
            doc! { "$match": { "n": { "$gt": 1 } } },
            doc! { "$limit": 1 },
        ])
        .allow_disk_use(true)
        .await
        .map_err(|e| read_error(side, e))?;
    match cursor.try_next().await.map_err(|e| read_error(side, e))? {
        Some(_) => Err(duplicate_key(key, side)),
        None => Ok(()),
    }
}

struct Comparer<'a> {
    request: &'a CompareRequest,
    ignore: Vec<String>,
    source: Collection<RawDocumentBuf>,
    target: Collection<RawDocumentBuf>,
    counts: Counts,
    differences: Vec<Difference>,
}

impl Comparer<'_> {
    fn seen(&self, doc: &Document) -> Result<Seen, String> {
        Ok(Seen { id: doc.get("_id").cloned().unwrap_or(Bson::Null), hash: fingerprint(doc, &self.ignore)? })
    }

    fn record(&mut self, key: &Bson, source: Option<&Document>, target: Option<&Document>) -> Result<(), String> {
        let source = source.map(|doc| self.seen(doc)).transpose()?;
        let target = target.map(|doc| self.seen(doc)).transpose()?;
        if let (Some(s), Some(t)) = (&source, &target) {
            if s.hash == t.hash {
                self.counts.identical += 1;
                return Ok(());
            }
        }
        let difference = Difference { key: key.clone(), source, target };
        *match difference.kind() {
            DiffKind::Added => &mut self.counts.added,
            DiffKind::Changed => &mut self.counts.changed,
            DiffKind::Removed => &mut self.counts.removed,
        } += 1;
        if self.differences.len() < MAX_DIFFERENCES {
            self.differences.push(difference);
        } else {
            self.counts.truncated = true;
        }
        Ok(())
    }

    /// Looks up each of the source's documents in the target.
    async fn from_source(&mut self, batch: Vec<Document>) -> Result<(), String> {
        let request = self.request;
        let keys = batch.iter().map(|d| key_of(d, &request.key, &request.source).cloned()).collect::<Result<Vec<_>, _>>()?;
        let others = lookup(&self.target, &request.target, &request.key, keys.clone()).await?;
        for (doc, key) in batch.iter().zip(&keys) {
            self.record(key, Some(doc), others.get(&lookup_key(key)?))?;
        }
        Ok(())
    }

    /// Finds what the first pass could not see: documents the source lacks,
    /// and pairs where only the target's document matches the filter.
    async fn from_target(&mut self, batch: Vec<Document>, filter: &Document) -> Result<(), String> {
        let request = self.request;
        let keys = batch.iter().map(|d| key_of(d, &request.key, &request.target).cloned()).collect::<Result<Vec<_>, _>>()?;
        let others = lookup(&self.source, &request.source, &request.key, keys.clone()).await?;
        let mut done: Vec<Bson> = Vec::new();
        if !filter.is_empty() {
            let ids: Vec<Bson> = others.values().filter_map(|d| d.get("_id").cloned()).collect();
            let mut cursor = self
                .source
                .find(doc! { "$and": [{ "_id": { "$in": ids } }, filter.clone()] })
                .projection(doc! { "_id": 1 })
                .await
                .map_err(|e| read_error(&request.source, e))?;
            while let Some(doc) = cursor.try_next().await.map_err(|e| read_error(&request.source, e))? {
                done.extend(stored(doc)?.get("_id").cloned());
            }
        }
        let done = done.iter().map(lookup_key).collect::<Result<HashSet<_>, _>>()?;
        for (doc, key) in batch.iter().zip(&keys) {
            match others.get(&lookup_key(key)?) {
                None => self.record(key, None, Some(doc))?,
                Some(_) if filter.is_empty() => {}
                Some(other) => {
                    if !done.contains(&lookup_key(other.get("_id").unwrap_or(&Bson::Null))?) {
                        self.record(key, Some(other), Some(doc))?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Reads both sides. `None` when cancelled.
/// ponytail: matching documents are read twice, once per pass. Read only keys in
/// the second pass if large comparisons turn out slow.
async fn compare(
    mut comparer: Comparer<'_>,
    filter: &Document,
    cancel: &AtomicBool,
    progress: impl Fn(u64),
) -> Result<Option<(Counts, Vec<Difference>)>, String> {
    let request = comparer.request;
    // With a filter, only the keys compared have to be unique: see the batches below.
    if filter.is_empty() {
        refuse_duplicates(&comparer.source, &request.source, &request.key).await?;
        refuse_duplicates(&comparer.target, &request.target, &request.key).await?;
    }
    let mut processed = 0;
    for from_source in [true, false] {
        let (coll, side) = if from_source { (&comparer.source, &request.source) } else { (&comparer.target, &request.target) };
        let coll = &coll.clone();
        let mut cursor = coll.find(filter.clone()).await.map_err(|e| read_error(side, e))?;
        let mut more = true;
        while more {
            let mut batch = Vec::with_capacity(BATCH);
            while batch.len() < BATCH {
                match cursor.try_next().await.map_err(|e| read_error(side, e))? {
                    Some(doc) => batch.push(stored(doc)?),
                    None => {
                        more = false;
                        break;
                    }
                }
            }
            if cancel.load(Ordering::SeqCst) {
                return Ok(None);
            }
            if batch.is_empty() {
                break;
            }
            if !filter.is_empty() && request.key != "_id" {
                // The rest of this side, filtered out or not, must not share a key with the batch.
                let keys = batch.iter().map(|d| key_of(d, &request.key, side).cloned()).collect::<Result<Vec<_>, _>>()?;
                lookup(coll, side, &request.key, keys).await?;
            }
            processed += batch.len() as u64;
            if from_source {
                comparer.from_source(batch).await?;
            } else {
                comparer.from_target(batch, filter).await?;
            }
            progress(processed);
        }
    }
    Ok(Some((comparer.counts, comparer.differences)))
}

fn new_task(state: &AppState, kind: &str, label: String, total: Option<u64>) -> Result<TaskInfo, String> {
    let task = TaskInfo {
        id: uuid::Uuid::new_v4().to_string(),
        kind: kind.to_string(),
        label,
        status: "running".to_string(),
        processed: 0,
        total,
        message: "Queued".to_string(),
        path: None,
        error: None,
        created_at_ms: now_ms(),
        finished_at_ms: None,
        sub_label: None,
        items_processed: None,
        items_total: None,
        summary: None,
    };
    state.tasks.lock_safe()?.insert(task.id.clone(), task.clone());
    Ok(task)
}

pub async fn start_compare_impl(state: &AppState, request: CompareRequest) -> Result<TaskInfo, String> {
    crate::server::routes::refuse_deferred(state, "start_compare", &[&request.source.id, &request.target.id])?;
    let mut request = request;
    request.key = request.key.trim().to_string();
    request.ignore = request.ignore.iter().map(|p| p.trim().to_string()).filter(|p| !p.is_empty()).collect();
    if request.source == request.target {
        return Err("Source and target are the same collection".into());
    }
    if request.key.is_empty() {
        return Err("Choose a field to match documents by".into());
    }
    if request.ignore.iter().any(|p| *p == request.key || request.key.starts_with(&format!("{p}."))) {
        return Err("The match field cannot be ignored".into());
    }
    let filter = match request.filter.as_deref().map(str::trim) {
        None | Some("") => Document::new(),
        Some(text) => json_to_bson_document(text)?,
    };
    if connection_is_mock(state, &request.source.id)? || connection_is_mock(state, &request.target.id)? {
        return Err("Comparing is not supported on mock connections".into());
    }
    let (source, target) = (request.source.open(state)?, request.target.open(state)?);
    let task = new_task(state, "compare", format!("Compare {} → {}", request.source.name(), request.target.name()), None)?;
    let cancel = state.register_cancel(&task.id);
    let (tasks, cancels, comparisons) = (state.tasks.clone(), state.cancels.clone(), state.comparisons.clone());
    let id = task.id.clone();
    tokio::spawn(async move {
        update_task(&tasks, &id, |t| t.message = "Comparing documents".into());
        if let (Ok(a), Ok(b)) = (source.count_documents(filter.clone()).await, target.count_documents(filter.clone()).await) {
            update_task(&tasks, &id, |t| t.total = Some(a + b));
        }
        let comparer =
            Comparer { ignore: left_out(&request), request: &request, source, target, counts: Counts::default(), differences: Vec::new() };
        match compare(comparer, &filter, &cancel, |n| update_task(&tasks, &id, |t| t.processed = n)).await {
            Ok(Some((counts, differences))) => {
                let message = format!(
                    "{} added, {} changed, {} removed, {} identical",
                    counts.added, counts.changed, counts.removed, counts.identical
                );
                {
                    let mut kept = comparisons.lock().unwrap_or_else(|p| p.into_inner());
                    if kept.len() >= KEPT_COMPARISONS {
                        kept.remove(0);
                    }
                    kept.push(Arc::new(Comparison { task_id: id.clone(), request, counts, differences }));
                }
                end_task(&tasks, &id, "completed", message, None);
            }
            Ok(None) => end_task(&tasks, &id, "cancelled", "Cancelled".into(), None),
            Err(e) => fail_task(&tasks, &id, e),
        }
        cancels.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
    });
    Ok(task)
}

type Tasks = Arc<std::sync::Mutex<HashMap<String, TaskInfo>>>;

fn end_task(tasks: &Tasks, id: &str, status: &str, message: String, summary: Option<CopySummary>) {
    update_task(tasks, id, |t| {
        t.status = status.into();
        t.message = message;
        t.summary = summary;
        t.finished_at_ms = Some(now_ms());
    });
    prune_tasks(tasks);
}

fn comparison(state: &AppState, task_id: &str) -> Result<Arc<Comparison>, String> {
    let kept = state.comparisons.lock_safe()?;
    kept.iter().find(|c| c.task_id == task_id).cloned().ok_or_else(|| "Compare the collections again first".to_string())
}

pub fn get_comparison_impl(state: &AppState, task_id: &str, kind: DiffKind, skip: usize, limit: usize) -> Result<ComparisonPage, String> {
    let comparison = comparison(state, task_id)?;
    let text = |value: &Bson| value.clone().into_canonical_extjson().to_string();
    let rows = comparison
        .differences
        .iter()
        .filter(|d| d.kind() == kind)
        .skip(skip)
        .take(limit)
        .map(|d| DifferenceRow {
            key: text(&d.key),
            source_id: d.source.as_ref().map(|s| text(&s.id)),
            target_id: d.target.as_ref().map(|t| text(&t.id)),
        })
        .collect();
    Ok(ComparisonPage { counts: comparison.counts.clone(), rows })
}

/// MongoDB would not take this one document: a duplicate key, or a failed
/// validation rule. A find-and-replace reports these as command errors.
fn refused(e: &Error) -> bool {
    match &*e.kind {
        ErrorKind::Write(WriteFailure::WriteError(_)) => true,
        ErrorKind::Command(e) => matches!(e.code, 11000 | 121),
        _ => false,
    }
}

#[derive(Default)]
struct SyncTally {
    inserted: u64,
    updated: u64,
    deleted: u64,
    /// Left alone, because a side changed after the comparison.
    skipped: u64,
    failed: u64,
    failures: Vec<CopyFailure>,
    /// Deletions were left out, because an insert was skipped or a write failed.
    held: bool,
}

impl SyncTally {
    /// Counts one write. A document MongoDB refuses is noted and the sync goes
    /// on; anything else, such as a lost connection, ends it.
    fn note(&mut self, kind: DiffKind, key: &Bson, result: Result<u64, Error>) -> Result<(), String> {
        match result {
            Ok(0) => self.skipped += 1,
            Ok(_) => {
                *match kind {
                    DiffKind::Added => &mut self.inserted,
                    DiffKind::Changed => &mut self.updated,
                    DiffKind::Removed => &mut self.deleted,
                } += 1
            }
            Err(e) if refused(&e) => {
                self.fail(key, e.to_string());
            }
            Err(e) => return Err(e.to_string()),
        }
        Ok(())
    }

    fn fail(&mut self, key: &Bson, error: String) {
        self.failed += 1;
        if self.failures.len() < MAX_REPORTED_FAILURES {
            self.failures.push(CopyFailure { collection: key.to_string(), error });
        }
    }

    fn message(&self) -> String {
        format!(
            "Inserted {}, updated {}, deleted {}, skipped {}, failed {}{}",
            self.inserted,
            self.updated,
            self.deleted,
            self.skipped,
            self.failed,
            if self.held { ". Nothing was deleted, because not every other document was written." } else { "" }
        )
    }
}

/// Matches this document and, but for what MongoDB calls equal, no newer version of it.
fn exactly(doc: &Document) -> Document {
    doc! {
        "_id": doc.get("_id").cloned().unwrap_or(Bson::Null),
        "$expr": { "$eq": ["$$ROOT", { "$literal": doc.clone() }] },
    }
}

/// Whether the document a write took is the one that was read. MongoDB also
/// takes 1.0 for 1, and "A" for "a" on a collection that ignores case.
fn is_same(taken: &RawDocumentBuf, read: &Document) -> bool {
    match (stored(taken.clone()), fingerprint(read, &[])) {
        (Ok(taken), Ok(read)) => fingerprint(&taken, &[]) == Ok(read),
        _ => false,
    }
}

/// ponytail: MongoDB before 7 may refuse a find-and-modify by `_id` alone on a
/// sharded collection. The sync then stops with its error, before that write.
///
/// Replaces the document that was read. 0 if it has changed since: a change
/// only the returned document shows is put back.
pub(crate) async fn replace_exactly(target: &Collection<RawDocumentBuf>, read: &Document, new: &Document) -> Result<u64, Error> {
    let raw = RawDocumentBuf::from_document(new).map_err(Error::custom)?;
    match target.find_one_and_replace(exactly(read), raw).await? {
        None => Ok(0),
        Some(taken) if is_same(&taken, read) => Ok(1),
        Some(taken) => match target.replace_one(exactly(new), taken).await {
            Ok(r) if r.matched_count == 1 => Ok(0),
            _ => Err(not_put_back()),
        },
    }
}

/// Deletes the document that was read, under the same rule.
pub(crate) async fn delete_exactly(target: &Collection<RawDocumentBuf>, read: &Document) -> Result<u64, Error> {
    match target.find_one_and_delete(exactly(read)).await? {
        None => Ok(0),
        Some(taken) if is_same(&taken, read) => Ok(1),
        Some(taken) => target.insert_one(taken).await.map(|_| 0).map_err(|_| not_put_back()),
    }
}

/// Ends the sync. The driver's own error can quote the document, and the
/// activity log keeps this one.
fn not_put_back() -> Error {
    // `Error::custom` would not show its text.
    std::io::Error::other("A document changed while it was being synced, and its new version could not be put back").into()
}

fn raw(doc: &Document) -> Result<RawDocumentBuf, String> {
    RawDocumentBuf::from_document(doc).map_err(|e| e.to_string())
}

/// Applies one kind of difference. ponytail: one write per document, so each has
/// its own outcome; use bulk writes if syncs over slow links matter.
async fn sync_kind(
    comparison: &Comparison,
    kind: DiffKind,
    source: &Collection<RawDocumentBuf>,
    target: &Collection<RawDocumentBuf>,
    cancel: &AtomicBool,
    tally: &mut SyncTally,
    progress: &impl Fn(u64),
) -> Result<(), String> {
    let request = &comparison.request;
    let ignore = left_out(request);
    let wanted: Vec<&Difference> = comparison.differences.iter().filter(|d| d.kind() == kind).collect();
    for batch in wanted.chunks(BATCH) {
        let sources: Vec<Bson> = batch.iter().filter_map(|d| Some(d.source.as_ref()?.id.clone())).collect();
        let targets: Vec<Bson> = batch.iter().filter_map(|d| Some(d.target.as_ref()?.id.clone())).collect();
        let sources = lookup(source, &request.source, "_id", sources).await?;
        let targets = lookup(target, &request.target, "_id", targets).await?;
        // The document, if it still is what was compared.
        let unchanged = |docs: &HashMap<Vec<u8>, Document>, seen: Option<&Seen>| -> Result<Option<Document>, String> {
            let Some(seen) = seen else { return Ok(None) };
            let Some(doc) = docs.get(&lookup_key(&seen.id)?) else { return Ok(None) };
            Ok((fingerprint(doc, &ignore)? == seen.hash).then(|| doc.clone()))
        };
        // A document to delete, or to insert, must still be missing on the other side.
        let keys: Vec<Bson> = batch.iter().map(|d| d.key.clone()).collect();
        let appeared = match kind {
            DiffKind::Added => lookup(target, &request.target, &request.key, keys).await?,
            DiffKind::Removed => lookup(source, &request.source, &request.key, keys).await?,
            DiffKind::Changed => HashMap::new(),
        };
        for difference in batch {
            if cancel.load(Ordering::SeqCst) {
                return Ok(());
            }
            let from = unchanged(&sources, difference.source.as_ref())?;
            let to = unchanged(&targets, difference.target.as_ref())?;
            let result = match (kind, from, to) {
                _ if appeared.contains_key(&lookup_key(&difference.key)?) => Ok(0),
                (DiffKind::Added, Some(from), _) => target.insert_one(raw(&from)?).await.map(|_| 1),
                (DiffKind::Changed, Some(from), Some(to)) => match replacement(&from, &to, &ignore) {
                    Ok(new) => replace_exactly(target, &to, &new).await,
                    Err(e) => {
                        tally.fail(&difference.key, e);
                        continue;
                    }
                },
                (DiffKind::Removed, _, Some(to)) => delete_exactly(target, &to).await,
                _ => Ok(0),
            };
            tally.note(kind, &difference.key, result)?;
            progress(tally.inserted + tally.updated + tally.deleted + tally.skipped + tally.failed);
        }
    }
    Ok(())
}

pub async fn start_sync_impl(state: &AppState, task_id: &str, choice: SyncChoice, confirmed: bool) -> Result<TaskInfo, String> {
    let compared = comparison(state, task_id).ok();
    if let Some(c) = &compared {
        crate::server::routes::refuse_deferred(state, "start_sync", &[&c.request.source.id, &c.request.target.id])?;
    }
    let started = std::time::Instant::now();
    let result = claim(state, task_id).and_then(|claimed| {
        let result = start_sync_inner(state, claimed.clone(), choice, confirmed);
        if result.is_err() {
            state.comparisons.lock_safe()?.push(claimed);
        }
        result
    });
    // Once started, the task records its own outcome.
    let side = compared.map(|c| c.request.target.clone());
    crate::audit::maybe_record_task_start(
        state,
        side.as_ref().map(|s| s.id.as_str()),
        side.as_ref().map(|s| s.database.as_str()),
        side.as_ref().map(|s| s.collection.as_str()),
        "start_sync",
        started,
        "sync collections",
        None,
        &result,
    );
    result
}

/// Takes a comparison for one sync: what it says is out of date as soon as that writes.
fn claim(state: &AppState, task_id: &str) -> Result<Arc<Comparison>, String> {
    let mut kept = state.comparisons.lock_safe()?;
    match kept.iter().position(|c| c.task_id == task_id) {
        Some(i) => Ok(kept.remove(i)),
        None => Err("Compare the collections again first".into()),
    }
}

fn start_sync_inner(state: &AppState, comparison: Arc<Comparison>, choice: SyncChoice, confirmed: bool) -> Result<TaskInfo, String> {
    let request = &comparison.request;
    let into = &request.target;
    guard_writable(state, &into.id, WriteOp::CopyWrite, false)?;
    // Deletes come last, so a sync that stops early has not lost anything.
    let counts = &comparison.counts;
    let kinds: Vec<DiffKind> = [
        (choice.insert && counts.added > 0, DiffKind::Added),
        (choice.update && counts.changed > 0, DiffKind::Changed),
        (choice.delete && counts.removed > 0, DiffKind::Removed),
    ]
    .into_iter()
    .filter_map(|(chosen, kind)| chosen.then_some(kind))
    .collect();
    if kinds.contains(&DiffKind::Changed) {
        guard_writable(state, &into.id, WriteOp::UpdateMany, confirmed)?;
    }
    if kinds.contains(&DiffKind::Removed) {
        guard_writable(state, &into.id, WriteOp::DeleteMany, confirmed)?;
        if !confirmed {
            return Err(CONFIRM_MSG.into());
        }
    }
    if kinds.is_empty() {
        return Err("Choose what to sync first".into());
    }
    let (source, target) = (request.source.open(state)?, into.open(state)?);
    let total = comparison.differences.iter().filter(|d| kinds.contains(&d.kind())).count() as u64;
    let label = format!("Sync {} → {}", request.source.name(), into.name());
    let task = new_task(state, "sync", label.clone(), Some(total))?;
    let cancel = state.register_cancel(&task.id);
    let audit =
        crate::audit::TaskAuditContext::capture(state, Some(&into.id), Some(&into.database), Some(&into.collection), "start_sync", &label);
    let (tasks, cancels, id) = (state.tasks.clone(), state.cancels.clone(), task.id.clone());
    let started = std::time::Instant::now();
    tokio::spawn(async move {
        update_task(&tasks, &id, |t| t.message = "Syncing documents".into());
        let mut tally = SyncTally::default();
        let mut stopped = None;
        let mut insert_skipped = false;
        for kind in kinds {
            // What a failed or skipped insert was to replace may be the only copy left.
            if kind == DiffKind::Removed && (tally.failed > 0 || insert_skipped) {
                tally.held = true;
                tally.skipped += comparison.differences.iter().filter(|d| d.kind() == kind).count() as u64;
                break;
            }
            let progress = |n| update_task(&tasks, &id, |t| t.processed = n);
            if let Err(e) = sync_kind(&comparison, kind, &source, &target, &cancel, &mut tally, &progress).await {
                stopped = Some(e);
                break;
            }
            insert_skipped |= kind == DiffKind::Added && tally.skipped > 0;
        }
        let message = tally.message();
        match stopped {
            // What was already written stays, so say how much.
            Some(e) => fail_task(&tasks, &id, format!("{e} ({message})")),
            None => {
                let status = if cancel.load(Ordering::SeqCst) { "cancelled" } else { "completed" };
                let summary = CopySummary { failed: tally.failures, ..Default::default() };
                end_task(&tasks, &id, status, message, Some(summary));
            }
        }
        let (outcome, error) = crate::db::tasks::terminal_state(&tasks, &id, "failed");
        audit.record_terminal(&outcome, error.as_deref(), Some(started.elapsed().as_millis() as i64));
        cancels.lock().unwrap_or_else(|p| p.into_inner()).remove(&id);
    });
    Ok(task)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::ConnectionMode;
    use crate::state::ConnectionMeta;
    use crate::write_guard::READ_ONLY_MSG;

    fn same(a: Document, b: Document, ignore: &[&str]) -> bool {
        let ignore: Vec<String> = ignore.iter().map(|s| s.to_string()).collect();
        fingerprint(&a, &ignore).unwrap() == fingerprint(&b, &ignore).unwrap()
    }

    #[test]
    fn field_order_is_no_difference_but_a_number_type_or_list_order_is() {
        assert!(same(doc! { "a": 1, "b": { "x": 1, "y": f64::NAN } }, doc! { "b": { "y": f64::NAN, "x": 1 }, "a": 1 }, &[]));
        assert!(!same(doc! { "a": 1 }, doc! { "a": 1.0 }, &[]));
        assert!(!same(doc! { "a": 1 }, doc! { "a": 1_i64 }, &[]));
        assert!(!same(doc! { "a": [1, 2] }, doc! { "a": [2, 1] }, &[]));
        assert!(!same(doc! { "a": Bson::Null }, doc! {}, &[]));
    }

    #[test]
    fn an_ignored_path_is_no_difference_even_when_one_side_lacks_it() {
        let ignore = ["meta.at", "v"];
        assert!(same(doc! { "a": 1, "v": 1, "meta": { "at": 1, "by": "x" } }, doc! { "a": 1, "meta": { "by": "x" } }, &ignore));
        assert!(same(doc! { "a": 1, "meta": { "at": 1 } }, doc! { "a": 1 }, &ignore));
        assert!(same(doc! { "meta": {} }, doc! { "meta": { "at": 1 } }, &ignore));
        assert!(!same(doc! { "meta": { "by": "x" } }, doc! { "meta": { "by": "y" } }, &ignore));
    }

    #[test]
    fn keys_match_as_mongodb_matches_them() {
        let key = |b: Bson| lookup_key(&b).unwrap();
        assert_eq!(key(Bson::Int32(1)), key(Bson::Int64(1)));
        assert_eq!(key(Bson::Int32(1)), key(Bson::Double(1.0)));
        assert_ne!(key(Bson::Int32(1)), key(Bson::Double(1.5)));
        assert_ne!(key(Bson::Int32(1)), key(Bson::String("1".into())));
        // A float this large stands for many integers.
        assert_ne!(key(Bson::Int64(i64::MAX)), key(Bson::Double(i64::MAX as f64)));
    }

    /// Taking such a document for a missing one would delete its twin.
    #[test]
    fn a_match_only_mongodb_sees_stops_the_comparison() {
        let side = request("_id", &[]).source;
        let file = |asked: Bson, got: Bson| {
            let wanted = HashSet::from([lookup_key(&asked).unwrap()]);
            file_under(&mut HashMap::new(), &wanted, doc! { "_id": got }, "_id", &side)
        };
        assert!(file(1.into(), 1.0.into()).is_ok());
        // A case-insensitive collection, and an equal number of a type not normalised here.
        assert!(file("a".into(), "A".into()).unwrap_err().contains("d.c"));
        // The activity log keeps this error, so it must not carry the value.
        assert!(!file("a".into(), "private".into()).unwrap_err().contains("private"));
        assert!(file(1.into(), Bson::Decimal128("1".parse().unwrap())).is_err());
    }

    #[test]
    fn an_update_keeps_the_targets_id_and_ignored_fields() {
        let ignore = vec!["meta.at".to_string(), "v".to_string(), "gone".to_string()];
        let source = doc! { "_id": 1, "sku": "a", "n": 2, "v": 9, "meta": { "by": "s", "at": 9 }, "gone": true };
        let target = doc! { "_id": 7, "sku": "a", "n": 1, "v": 3, "meta": { "by": "t", "at": 3 }, "extra": 1 };
        let new = replacement(&source, &target, &ignore).unwrap();
        assert_eq!(new, doc! { "_id": 7, "sku": "a", "n": 2, "meta": { "by": "s", "at": 3 }, "v": 3 });
        // And it settles: compared again, nothing is left to do.
        assert_eq!(fingerprint(&new, &[ignore.clone(), vec!["_id".into()]].concat()).unwrap(), fingerprint(&source, &[ignore, vec!["_id".into()]].concat()).unwrap());
        // The target's ignored field survives where the source has no parent for it.
        assert_eq!(replacement(&doc! { "_id": 1 }, &doc! { "_id": 1, "meta": { "at": 3 } }, &["meta.at".into()]), Ok(doc! { "_id": 1, "meta": { "at": 3 } }));
    }

    fn state(mode: ConnectionMode) -> AppState {
        let state = AppState::new();
        for id in ["s", "t"] {
            state.mocks.lock().unwrap().insert(id.into(), id == "s");
            state.connection_meta.lock().unwrap().insert(
                id.into(),
                ConnectionMeta { profile_id: "p".into(), name: id.into(), via_mcp: false, mode },
            );
        }
        state
    }

    fn request(key: &str, ignore: &[&str]) -> CompareRequest {
        let side = |id: &str| Side { id: id.into(), database: "d".into(), collection: "c".into() };
        CompareRequest { source: side("s"), target: side("t"), key: key.into(), filter: None, ignore: ignore.iter().map(|s| s.to_string()).collect() }
    }

    #[tokio::test]
    async fn a_comparison_that_makes_no_sense_is_refused() {
        let state = state(ConnectionMode::Normal);
        let mut same_side = request("_id", &[]);
        same_side.target = same_side.source.clone();
        assert_eq!(start_compare_impl(&state, same_side).await.unwrap_err(), "Source and target are the same collection");
        assert_eq!(start_compare_impl(&state, request(" ", &[])).await.unwrap_err(), "Choose a field to match documents by");
        assert_eq!(start_compare_impl(&state, request("sku", &["sku"])).await.unwrap_err(), "The match field cannot be ignored");
        assert_eq!(start_compare_impl(&state, request("a.b", &["a"])).await.unwrap_err(), "The match field cannot be ignored");
        assert_eq!(start_compare_impl(&state, request("_id", &[])).await.unwrap_err(), "Comparing is not supported on mock connections");
    }

    fn compared(state: &AppState) {
        let seen = |id: i32| Some(Seen { id: id.into(), hash: [0; 32] });
        let differences = vec![
            Difference { key: 1.into(), source: seen(1), target: None },
            Difference { key: 2.into(), source: seen(2), target: seen(2) },
            Difference { key: 3.into(), source: None, target: seen(3) },
            Difference { key: 4.into(), source: seen(4), target: None },
        ];
        let counts = Counts { added: 2, changed: 1, removed: 1, identical: 5, truncated: false };
        state.comparisons.lock().unwrap().push(Arc::new(Comparison { task_id: "cmp".into(), request: request("_id", &[]), counts, differences }));
    }

    #[test]
    fn differences_are_read_by_kind_a_page_at_a_time() {
        let state = state(ConnectionMode::Normal);
        compared(&state);
        let page = get_comparison_impl(&state, "cmp", DiffKind::Added, 1, 10).unwrap();
        assert_eq!(page.counts.identical, 5);
        assert_eq!(page.rows.iter().map(|r| r.key.clone()).collect::<Vec<_>>(), vec![r#"{"$numberInt":"4"}"#]);
        assert_eq!(page.rows[0].target_id, None);
        assert!(get_comparison_impl(&state, "other", DiffKind::Added, 0, 10).is_err());
    }

    #[tokio::test]
    async fn a_sync_needs_a_comparison_a_choice_and_consent() {
        let all = SyncChoice { insert: true, update: true, delete: true };
        let delete = SyncChoice { delete: true, ..Default::default() };
        let update = SyncChoice { update: true, ..Default::default() };
        let read_only = state(ConnectionMode::ReadOnly);
        compared(&read_only);
        assert_eq!(start_sync_impl(&read_only, "cmp", all, true).await.unwrap_err(), READ_ONLY_MSG);

        let normal = state(ConnectionMode::Normal);
        assert_eq!(start_sync_impl(&normal, "cmp", all, true).await.unwrap_err(), "Compare the collections again first");
        compared(&normal);
        assert_eq!(start_sync_impl(&normal, "cmp", SyncChoice::default(), true).await.unwrap_err(), "Choose what to sync first");
        // Deleting is confirmed by name on every connection, not only a safeguarded one.
        assert_eq!(start_sync_impl(&normal, "cmp", delete, false).await.unwrap_err(), CONFIRM_MSG);
        assert_ne!(start_sync_impl(&normal, "cmp", update, false).await.unwrap_err(), CONFIRM_MSG);

        let guarded = state(ConnectionMode::ConfirmDestructive);
        compared(&guarded);
        assert_eq!(start_sync_impl(&guarded, "cmp", update, false).await.unwrap_err(), CONFIRM_MSG);
        // A refused sync leaves its comparison for the next try, and only one sync can take it.
        assert!(claim(&guarded, "cmp").is_ok());
        assert_eq!(claim(&guarded, "cmp").unwrap_err(), "Compare the collections again first");

        // What is chosen but has nothing to do needs no consent.
        let only_added = Comparison {
            task_id: "new".into(),
            request: request("_id", &[]),
            counts: Counts { added: 1, ..Default::default() },
            differences: vec![Difference { key: 1.into(), source: Some(Seen { id: 1.into(), hash: [0; 32] }), target: None }],
        };
        guarded.comparisons.lock().unwrap().push(Arc::new(only_added));
        assert_ne!(start_sync_impl(&guarded, "new", all, false).await.unwrap_err(), CONFIRM_MSG);
    }
}
