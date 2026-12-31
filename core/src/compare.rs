//! Comparing two collections, and taking the differences over.
//!
//! Comparing never writes. A sync names a comparison and never a list of
//! writes, so it does what the user was shown. It reads every document again
//! and leaves alone any that changed since, and each write matches only the
//! exact document just read.

use crate::connect::{cell, Connection};
use crate::files::Progress;
use crate::profiles::CONFIRM_MSG;
use futures::stream::TryStreamExt;
use mongodb::bson::{doc, Bson, Document, RawDocumentBuf};
use mongodb::error::{Error, ErrorKind, WriteFailure};
use mongodb::Collection;
use sha2::{Digest, Sha256};
use std::collections::{HashMap, HashSet};
use std::fmt;
use std::sync::Arc;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

const BATCH: usize = 200;
/// How much of one side is held at once.
const BATCH_BYTES: usize = 16 << 20;
/// ponytail: differences are kept in memory, so they stop here and the user is
/// told to narrow the comparison, or to sync and compare again.
const MOST: usize = 100_000;
/// How many changed fields of one document are named.
const FIELDS: usize = 20;
/// How many failures are told one by one.
const FAILURES: usize = 20;

type Raw = Collection<RawDocumentBuf>;
type Hash = [u8; 32];

#[derive(Clone)]
pub struct Side {
    pub connection: Arc<Connection>,
    pub database: String,
    pub collection: String,
}

impl Side {
    /// Raw, because `Collection<Document>` rewrites some documents.
    fn open(&self) -> Result<Raw, String> {
        Ok(self.connection.client()?.database(&self.database).collection(&self.collection))
    }

    fn unread(&self, e: Error) -> String {
        format!("Could not read {self}: {e}")
    }
}

impl fmt::Display for Side {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{}.{}", self.database, self.collection)
    }
}

#[derive(Clone)]
pub struct Request {
    pub source: Side,
    pub target: Side,
    /// The field that says two documents are the same one.
    pub key: String,
    /// A document is compared when either side matches it.
    pub filter: Document,
    /// Dotted paths that are no difference and that an update leaves alone. A
    /// new document is inserted whole, these included.
    pub ignore: Vec<String>,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Added,
    Changed,
    Removed,
}

/// A document on one side, as it was when compared.
#[derive(Debug)]
struct Seen {
    id: Bson,
    hash: Hash,
}

#[derive(Debug)]
pub struct Difference {
    key: Bson,
    source: Option<Seen>,
    target: Option<Seen>,
    fields: Vec<String>,
}

impl Difference {
    pub fn kind(&self) -> Kind {
        match (&self.source, &self.target) {
            (Some(_), Some(_)) => Kind::Changed,
            (Some(_), None) => Kind::Added,
            _ => Kind::Removed,
        }
    }

    /// The value that the documents are matched by.
    pub fn name(&self) -> String {
        cell(&self.key)
    }

    /// The first of the fields that differ, as dotted paths.
    pub fn fields(&self) -> &[String] {
        &self.fields
    }
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Counts {
    pub added: u64,
    pub changed: u64,
    pub removed: u64,
    pub same: u64,
    /// There are more differences than are kept, and only those can be synced.
    pub cut: bool,
}

pub struct Comparison {
    request: Request,
    pub counts: Counts,
    pub differences: Vec<Difference>,
}

#[derive(Clone, Debug, Default)]
pub struct Choice {
    pub insert: bool,
    pub update: bool,
    pub delete: bool,
    /// Differences to leave as they are, by their place in the list.
    pub left_out: HashSet<usize>,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Synced {
    pub inserted: u64,
    pub updated: u64,
    pub deleted: u64,
    /// Left alone, because a side changed after the comparison.
    pub skipped: u64,
    pub failed: u64,
    /// The first that failed, and why.
    pub failures: Vec<(String, String)>,
    /// Nothing was deleted, because not every other document was written.
    pub held: bool,
}

/// The value at a dotted path. Lists are not looked into.
fn at<'a>(document: &'a Document, path: &str) -> Option<&'a Bson> {
    match path.split_once('.') {
        None => document.get(path),
        Some((head, rest)) => at(document.get_document(head).ok()?, rest),
    }
}

/// Removes a dotted path, and the parents left empty by it.
fn remove_path(document: &mut Document, path: &str) {
    let Some((head, rest)) = path.split_once('.') else {
        document.remove(path);
        return;
    };
    if let Ok(child) = document.get_document_mut(head) {
        remove_path(child, rest);
        if child.is_empty() {
            document.remove(head);
        }
    }
}

/// False when a parent holds something other than a document.
fn set_path(document: &mut Document, path: &str, value: Bson) -> bool {
    let Some((head, rest)) = path.split_once('.') else {
        document.insert(path, value);
        return true;
    };
    if !document.contains_key(head) {
        document.insert(head, Document::new());
    }
    document.get_document_mut(head).is_ok_and(|child| set_path(child, rest, value))
}

fn sorted(value: Bson) -> Bson {
    match value {
        Bson::Document(document) => {
            let mut fields: Vec<(String, Bson)> = document.into_iter().collect();
            fields.sort_by(|a, b| a.0.cmp(&b.0));
            Bson::Document(fields.into_iter().map(|(name, value)| (name, sorted(value))).collect())
        }
        Bson::Array(items) => Bson::Array(items.into_iter().map(sorted).collect()),
        other => other,
    }
}

fn raw(document: &Document) -> Result<RawDocumentBuf, String> {
    RawDocumentBuf::from_document(document).map_err(|e| e.to_string())
}

fn stored(raw: &RawDocumentBuf) -> Result<Document, String> {
    Document::try_from(raw.as_ref()).map_err(|e| format!("Failed to read documents: {e}"))
}

/// What a value says apart from the order of its fields. Number types count: 1
/// and 1.0 are stored differently, so they differ.
fn hash(value: Bson) -> Result<Hash, String> {
    Ok(Sha256::digest(raw(&doc! { "": sorted(value) })?.as_bytes()).into())
}

fn fingerprint(document: &Document, ignore: &[String]) -> Result<Hash, String> {
    let mut document = document.clone();
    for path in ignore {
        remove_path(&mut document, path);
    }
    hash(Bson::Document(document))
}

/// Finds which fields differ, down to those inside documents.
fn changed(source: &Document, target: &Document, ignore: &[String], under: &str, found: &mut Vec<String>) {
    let extra = target.keys().filter(|name| !source.contains_key(name));
    for name in source.keys().chain(extra) {
        if found.len() == FIELDS {
            return;
        }
        let path = format!("{under}{name}");
        if ignore.contains(&path) {
            continue;
        }
        match (source.get(name), target.get(name)) {
            (Some(Bson::Document(a)), Some(Bson::Document(b))) => changed(a, b, ignore, &format!("{path}."), found),
            (Some(a), Some(b)) if hash(a.clone()) == hash(b.clone()) => {}
            _ => found.push(path),
        }
    }
}

/// Gives the fields the order they have in `like`, and the others after them.
pub(crate) fn in_order_of(like: &Bson, value: Bson) -> Bson {
    match (like, value) {
        (Bson::Document(like), Bson::Document(mut value)) => {
            let mut ordered = Document::new();
            for (name, like) in like {
                if let Some(value) = value.remove(name) {
                    ordered.insert(name, in_order_of(like, value));
                }
            }
            ordered.extend(value);
            Bson::Document(ordered)
        }
        (Bson::Array(like), Bson::Array(value)) => {
            let like = like.iter().map(Some).chain(std::iter::repeat(None));
            let in_order = |(value, like): (Bson, Option<&Bson>)| match like {
                Some(like) => in_order_of(like, value),
                None => value,
            };
            Bson::Array(value.into_iter().zip(like).map(in_order).collect())
        }
        (_, value) => value,
    }
}

/// A key as MongoDB matches it, where 1 and 1.0 are the same value.
fn lookup_key(key: &Bson) -> Result<Vec<u8>, String> {
    let key = match key {
        Bson::Int32(n) => Bson::Int64(i64::from(*n)),
        // Past 2^53 a double no longer names one integer.
        Bson::Double(n) if n.fract() == 0.0 && n.abs() <= 9_007_199_254_740_992.0 => Bson::Int64(*n as i64),
        other => other.clone(),
    };
    Ok(raw(&doc! { "": key })?.into_bytes())
}

/// The target's new content: the source's, with the target's `_id` and its own
/// values at ignored paths. An error if the source leaves no place for one.
fn replacement(source: &Document, target: &Document, ignore: &[String]) -> Result<Document, String> {
    let mut new = source.clone();
    for path in ignore {
        remove_path(&mut new, path);
        if let Some(value) = at(target, path) {
            if !set_path(&mut new, path, value.clone()) {
                return Err(format!("The update would lose the ignored field \"{path}\", so it was left out."));
            }
        }
    }
    if let Some(id) = target.get("_id") {
        new.insert("_id", id.clone());
    }
    Ok(new)
}

/// The paths that a comparison leaves out. Matched by another field, two
/// documents are expected to have an `_id` of their own.
fn left_out(request: &Request) -> Vec<String> {
    let mut ignore = request.ignore.clone();
    if request.key != "_id" {
        ignore.push("_id".into());
    }
    ignore
}

fn key_of<'a>(document: &'a Document, key: &str, side: &Side) -> Result<&'a Bson, String> {
    match at(document, key) {
        None | Some(Bson::Null | Bson::Undefined | Bson::Array(_) | Bson::RegularExpression(_)) => Err(format!(
            "Some documents in {side} have no single value in \"{key}\", so they cannot be matched by it. Choose another field or narrow the filter."
        )),
        Some(value) => Ok(value),
    }
}

fn shared_key(key: &str, side: &Side) -> String {
    format!("Several documents in {side} share the same \"{key}\". Choose a field that is unique.")
}

/// Files a document that MongoDB returned for the `wanted` keys under its key.
///
/// MongoDB can see a match where the bytes differ: a collection that ignores
/// case, or a decimal equal to an integer. Read as missing, the other side's
/// document would be deleted, so the comparison stops instead.
fn file_under(
    found: &mut HashMap<Vec<u8>, Document>,
    wanted: &HashSet<Vec<u8>>,
    document: Document,
    field: &str,
    side: &Side,
) -> Result<(), String> {
    let key = lookup_key(key_of(&document, field, side)?)?;
    if !wanted.contains(&key) {
        return Err(format!(
            "{side} has a \"{field}\" that MongoDB matches to one written differently on the other side. These collections cannot be compared by this field."
        ));
    }
    match found.insert(key, document) {
        Some(_) => Err(shared_key(field, side)),
        None => Ok(()),
    }
}

/// The documents whose `field` is one of `keys`, by that field.
async fn lookup(
    collection: &Raw,
    side: &Side,
    field: &str,
    keys: Vec<Bson>,
) -> Result<HashMap<Vec<u8>, Document>, String> {
    let mut found = HashMap::new();
    if keys.is_empty() {
        return Ok(found);
    }
    let wanted = keys.iter().map(lookup_key).collect::<Result<HashSet<_>, _>>()?;
    let mut cursor = collection.find(doc! { field: { "$in": keys } }).await.map_err(|e| side.unread(e))?;
    while let Some(document) = cursor.try_next().await.map_err(|e| side.unread(e))? {
        file_under(&mut found, &wanted, stored(&document)?, field, side)?;
    }
    Ok(found)
}

/// Finds a key that two documents share before anything is matched by it.
async fn refuse_shared(collection: &Raw, side: &Side, key: &str) -> Result<(), String> {
    if key == "_id" {
        return Ok(());
    }
    let mut cursor = collection
        .aggregate([
            doc! { "$match": { key: { "$ne": Bson::Null } } },
            doc! { "$group": { "_id": format!("${key}"), "n": { "$sum": 1 } } },
            doc! { "$match": { "n": { "$gt": 1 } } },
            doc! { "$limit": 1 },
        ])
        .allow_disk_use(true)
        .await
        .map_err(|e| side.unread(e))?;
    match cursor.try_next().await.map_err(|e| side.unread(e))? {
        Some(_) => Err(shared_key(key, side)),
        None => Ok(()),
    }
}

struct Comparer<'a> {
    request: &'a Request,
    ignore: Vec<String>,
    source: Raw,
    target: Raw,
    counts: Counts,
    differences: Vec<Difference>,
}

impl Comparer<'_> {
    fn seen(&self, document: &Document) -> Result<Seen, String> {
        let id = document.get("_id").cloned().unwrap_or(Bson::Null);
        Ok(Seen { id, hash: fingerprint(document, &self.ignore)? })
    }

    fn record(&mut self, key: &Bson, source: Option<&Document>, target: Option<&Document>) -> Result<(), String> {
        let mut fields = Vec::new();
        let (from, to) = (source.map(|one| self.seen(one)).transpose()?, target.map(|one| self.seen(one)).transpose()?);
        if let (Some(from), Some(to)) = (&from, &to) {
            if from.hash == to.hash {
                self.counts.same += 1;
                return Ok(());
            }
        }
        if let (Some(source), Some(target)) = (source, target) {
            changed(source, target, &self.ignore, "", &mut fields);
        }
        let difference = Difference { key: key.clone(), source: from, target: to, fields };
        *match difference.kind() {
            Kind::Added => &mut self.counts.added,
            Kind::Changed => &mut self.counts.changed,
            Kind::Removed => &mut self.counts.removed,
        } += 1;
        if self.differences.len() < MOST {
            self.differences.push(difference);
        } else {
            self.counts.cut = true;
        }
        Ok(())
    }

    /// Looks up each of the source's documents in the target.
    async fn from_source(&mut self, batch: &[Document], keys: Vec<Bson>) -> Result<(), String> {
        let request = self.request;
        let others = lookup(&self.target, &request.target, &request.key, keys.clone()).await?;
        for (document, key) in batch.iter().zip(&keys) {
            self.record(key, Some(document), others.get(&lookup_key(key)?))?;
        }
        Ok(())
    }

    /// Finds what the first pass could not see: documents that the source
    /// lacks, and pairs where only the target's document matches the filter.
    async fn from_target(&mut self, batch: &[Document], keys: Vec<Bson>) -> Result<(), String> {
        let request = self.request;
        let others = lookup(&self.source, &request.source, &request.key, keys.clone()).await?;
        let mut done = HashSet::new();
        if !request.filter.is_empty() {
            let unread = |e| request.source.unread(e);
            let ids: Vec<Bson> = others.values().filter_map(|other| other.get("_id").cloned()).collect();
            let both = doc! { "$and": [{ "_id": { "$in": ids } }, request.filter.clone()] };
            let mut cursor = self.source.find(both).projection(doc! { "_id": 1 }).await.map_err(unread)?;
            while let Some(document) = cursor.try_next().await.map_err(unread)? {
                done.insert(lookup_key(stored(&document)?.get("_id").unwrap_or(&Bson::Null))?);
            }
        }
        for (document, key) in batch.iter().zip(&keys) {
            match others.get(&lookup_key(key)?) {
                None => self.record(key, None, Some(document))?,
                Some(_) if request.filter.is_empty() => {}
                Some(other) => {
                    if !done.contains(&lookup_key(other.get("_id").unwrap_or(&Bson::Null))?) {
                        self.record(key, Some(other), Some(document))?;
                    }
                }
            }
        }
        Ok(())
    }
}

/// Reads both sides, and tells how many documents were read.
/// ponytail: documents on both sides are read twice, once per pass. Read only
/// keys in the second pass if large comparisons turn out slow.
pub async fn compare(mut request: Request, progress: Progress<'_>) -> Result<Comparison, String> {
    request.key = request.key.trim().into();
    request.ignore =
        request.ignore.iter().map(|path| path.trim().into()).filter(|path: &String| !path.is_empty()).collect();
    let (source, target) = (&request.source, &request.target);
    if Arc::ptr_eq(&source.connection, &target.connection)
        && (&source.database, &source.collection) == (&target.database, &target.collection)
    {
        return Err("Choose two different collections.".into());
    }
    if request.key.is_empty() {
        return Err("Type the field that tells which documents belong together.".into());
    }
    if request.ignore.iter().any(|path| *path == request.key || request.key.starts_with(&format!("{path}."))) {
        return Err("The field that documents are matched by cannot be ignored.".into());
    }
    let mut comparer = Comparer {
        ignore: left_out(&request),
        request: &request,
        source: source.open()?,
        target: target.open()?,
        counts: Counts::default(),
        differences: Vec::new(),
    };
    // With a filter, only the keys that are compared have to be unique: see below.
    if request.filter.is_empty() {
        refuse_shared(&comparer.source, source, &request.key).await?;
        refuse_shared(&comparer.target, target, &request.key).await?;
    }
    let mut read = 0;
    for from_source in [true, false] {
        let (collection, side) = if from_source { (&comparer.source, source) } else { (&comparer.target, target) };
        let collection = &collection.clone();
        let mut cursor = collection.find(request.filter.clone()).await.map_err(|e| side.unread(e))?;
        loop {
            let (mut batch, mut keys, mut bytes) = (Vec::new(), Vec::new(), 0);
            while batch.len() < BATCH && bytes < BATCH_BYTES {
                let Some(raw) = cursor.try_next().await.map_err(|e| side.unread(e))? else { break };
                let document = stored(&raw)?;
                keys.push(key_of(&document, &request.key, side)?.clone());
                batch.push(document);
                bytes += raw.as_bytes().len();
            }
            if batch.is_empty() {
                break;
            }
            if !request.filter.is_empty() && request.key != "_id" {
                // The rest of this side, filtered out or not, must not share a key with these.
                lookup(collection, side, &request.key, keys.clone()).await?;
            }
            read += batch.len() as u64;
            if from_source {
                comparer.from_source(&batch, keys).await?;
            } else {
                comparer.from_target(&batch, keys).await?;
            }
            progress(read);
        }
    }
    let Comparer { counts, differences, .. } = comparer;
    Ok(Comparison { request, counts, differences })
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

impl Synced {
    /// Counts one write. A document that MongoDB refuses is noted and the sync
    /// goes on; anything else, such as a lost connection, ends it.
    fn note(&mut self, difference: &Difference, written: Result<bool, Error>) -> Result<(), String> {
        match written {
            Ok(false) => self.skipped += 1,
            Ok(true) => {
                *match difference.kind() {
                    Kind::Added => &mut self.inserted,
                    Kind::Changed => &mut self.updated,
                    Kind::Removed => &mut self.deleted,
                } += 1
            }
            Err(e) if refused(&e) => self.fail(difference, e.to_string()),
            Err(e) => return Err(e.to_string()),
        }
        Ok(())
    }

    fn fail(&mut self, difference: &Difference, why: String) {
        self.failed += 1;
        if self.failures.len() < FAILURES {
            self.failures.push((difference.name(), why));
        }
    }

    fn all(&self) -> u64 {
        self.inserted + self.updated + self.deleted + self.skipped + self.failed
    }
}

/// Matches this document and, but for what MongoDB calls equal, no newer
/// version of it.
fn exactly(document: &Document) -> Document {
    doc! {
        "_id": { "$eq": document.get("_id").cloned().unwrap_or(Bson::Null) },
        "$expr": { "$eq": ["$$ROOT", { "$literal": document.clone() }] },
    }
}

/// Whether the document that a write took is the one that was read. MongoDB
/// also takes 1.0 for 1, and "A" for "a" on a collection that ignores case.
fn is_same(taken: &RawDocumentBuf, read: &Document) -> bool {
    match (stored(taken), fingerprint(read, &[])) {
        (Ok(taken), Ok(read)) => fingerprint(&taken, &[]) == Ok(read),
        _ => false,
    }
}

/// Replaces the document that was read. False if it has changed since: a
/// change that only the returned document shows is put back.
///
/// ponytail: MongoDB before 7 may refuse a find-and-modify by `_id` alone on a
/// sharded collection. The sync then stops with its error, before that write.
async fn replace_exactly(target: &Raw, read: &Document, new: &Document) -> Result<bool, Error> {
    let raw = RawDocumentBuf::from_document(new).map_err(Error::custom)?;
    match target.find_one_and_replace(exactly(read), raw).await? {
        None => Ok(false),
        Some(taken) if is_same(&taken, read) => Ok(true),
        Some(taken) => match target.replace_one(exactly(new), taken).await {
            Ok(back) if back.matched_count == 1 => Ok(false),
            _ => Err(not_put_back()),
        },
    }
}

/// Deletes the document that was read, under the same rule.
async fn delete_exactly(target: &Raw, read: &Document) -> Result<bool, Error> {
    match target.find_one_and_delete(exactly(read)).await? {
        None => Ok(false),
        Some(taken) if is_same(&taken, read) => Ok(true),
        Some(taken) => target.insert_one(taken).await.map(|_| false).map_err(|_| not_put_back()),
    }
}

fn not_put_back() -> Error {
    // `Error::custom` would not show its text.
    std::io::Error::other("A document changed while it was being synced, and its new version could not be put back")
        .into()
}

/// The document, if it still is what was compared.
fn unchanged<'a>(
    found: &'a HashMap<Vec<u8>, Document>,
    seen: Option<&Seen>,
    ignore: &[String],
) -> Result<Option<&'a Document>, String> {
    let Some(seen) = seen else { return Ok(None) };
    let Some(document) = found.get(&lookup_key(&seen.id)?) else { return Ok(None) };
    Ok((fingerprint(document, ignore)? == seen.hash).then_some(document))
}

impl Comparison {
    /// Both documents of a difference as they are now, with their fields in the
    /// same order.
    pub async fn open(&self, ix: usize) -> Result<(Option<Document>, Option<Document>), String> {
        let one = |side: &Side, seen: Option<&Seen>| {
            let (side, id) = (side.clone(), seen.map(|seen| seen.id.clone()));
            async move {
                let Some(id) = id else { return Ok(None) };
                let found = side.open()?.find_one(doc! { "_id": { "$eq": id } }).await.map_err(|e| side.unread(e))?;
                found.as_ref().map(stored).transpose()
            }
        };
        let difference = self.differences.get(ix).ok_or("This difference is gone.")?;
        let source = one(&self.request.source, difference.source.as_ref()).await?;
        let target = one(&self.request.target, difference.target.as_ref()).await?;
        Ok(match (source, target) {
            (Some(source), Some(target)) => {
                let source = Bson::Document(source);
                let target = in_order_of(&source, Bson::Document(target));
                (source.as_document().cloned(), target.as_document().cloned())
            }
            sides => sides,
        })
    }

    /// Writes the chosen differences to the target. Once this is no longer
    /// waited for, the write it is at is finished, and no other begins.
    pub async fn sync(
        self: Arc<Self>,
        choice: &Choice,
        confirmed: bool,
        progress: Progress<'_>,
    ) -> Result<Synced, String> {
        let to = &self.request.target;
        let target = to.connection.writable(&to.database, &to.collection)?;
        // Deletes come last, so a sync that stops early has not lost anything.
        let chosen = [(choice.insert, Kind::Added), (choice.update, Kind::Changed), (choice.delete, Kind::Removed)];
        let wanted = chosen.map(|(chosen, kind)| {
            let mut list = Vec::new();
            for (ix, difference) in self.differences.iter().enumerate() {
                if chosen && difference.kind() == kind && !choice.left_out.contains(&ix) {
                    list.push(ix);
                }
            }
            list
        });
        let [_, updates, deletes] = &wanted;
        if !confirmed && (!deletes.is_empty() || !updates.is_empty() && to.connection.asks_for_name()) {
            return Err(CONFIRM_MSG.into());
        }
        if wanted.iter().all(Vec::is_empty) {
            return Err("Choose what to take over.".into());
        }
        let (tell, mut told) = unbounded_channel();
        // A task of its own, as a write may have to be put back.
        let work = tokio::spawn(async move { self.write(&target, wanted, tell).await });
        while let Some(count) = told.recv().await {
            progress(count);
        }
        work.await.map_err(|e| format!("Failed to sync: {e}"))?
    }

    async fn write(&self, target: &Raw, wanted: [Vec<usize>; 3], tell: UnboundedSender<u64>) -> Result<Synced, String> {
        let mut synced = Synced::default();
        let mut inserts_skipped = false;
        for list in wanted {
            let Some(kind) = list.first().map(|ix| self.differences[*ix].kind()) else { continue };
            // What a failed or skipped insert was to replace may be the only copy left.
            if kind == Kind::Removed && (synced.failed > 0 || inserts_skipped) {
                synced.held = true;
                synced.skipped += list.len() as u64;
                break;
            }
            if let Err(why) = self.write_all(target, kind, &list, &mut synced, &tell).await {
                // What was already written stays, so say how much.
                let Synced { inserted, updated, deleted, .. } = synced;
                return Err(format!(
                    "{why}\nBefore this, {inserted} were inserted, {updated} updated and {deleted} deleted."
                ));
            }
            inserts_skipped |= kind == Kind::Added && synced.skipped > 0;
        }
        Ok(synced)
    }

    /// ponytail: one write per document, so each has its own outcome; use bulk
    /// writes if syncs over slow links matter.
    async fn write_all(
        &self,
        target: &Raw,
        kind: Kind,
        list: &[usize],
        synced: &mut Synced,
        tell: &UnboundedSender<u64>,
    ) -> Result<(), String> {
        let request = &self.request;
        let source = request.source.open()?;
        let ignore = left_out(request);
        for batch in list.chunks(BATCH) {
            let batch: Vec<&Difference> = batch.iter().map(|ix| &self.differences[*ix]).collect();
            let ids = |side: fn(&Difference) -> Option<&Seen>| {
                batch.iter().filter_map(|one| Some(side(one)?.id.clone())).collect::<Vec<Bson>>()
            };
            let sources = lookup(&source, &request.source, "_id", ids(|one| one.source.as_ref())).await?;
            let targets = lookup(target, &request.target, "_id", ids(|one| one.target.as_ref())).await?;
            // What to insert or to delete must still be missing on the other side.
            let keys = batch.iter().map(|one| one.key.clone()).collect();
            let appeared = match kind {
                Kind::Added => lookup(target, &request.target, &request.key, keys).await?,
                Kind::Removed => lookup(&source, &request.source, &request.key, keys).await?,
                Kind::Changed => HashMap::new(),
            };
            for difference in batch {
                if tell.is_closed() {
                    return Err("Stopped.".into());
                }
                let from = unchanged(&sources, difference.source.as_ref(), &ignore)?;
                let to = unchanged(&targets, difference.target.as_ref(), &ignore)?;
                let written = match (kind, from, to) {
                    _ if appeared.contains_key(&lookup_key(&difference.key)?) => Ok(false),
                    (Kind::Added, Some(from), _) => target.insert_one(raw(from)?).await.map(|_| true),
                    (Kind::Changed, Some(from), Some(to)) => match replacement(from, to, &ignore) {
                        Ok(new) => replace_exactly(target, to, &new).await,
                        Err(why) => {
                            synced.fail(difference, why);
                            continue;
                        }
                    },
                    (Kind::Removed, _, Some(to)) => delete_exactly(target, to).await,
                    _ => Ok(false),
                };
                synced.note(difference, written)?;
                tell.send(synced.all()).ok();
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn same(a: Document, b: Document, ignore: &[&str]) -> bool {
        let ignore: Vec<String> = ignore.iter().map(|path| path.to_string()).collect();
        fingerprint(&a, &ignore).unwrap() == fingerprint(&b, &ignore).unwrap()
    }

    #[test]
    fn the_order_of_fields_is_no_difference_but_a_number_type_or_the_order_of_a_list_is() {
        assert!(same(
            doc! { "a": 1, "b": { "x": 1, "y": f64::NAN } },
            doc! { "b": { "y": f64::NAN, "x": 1 }, "a": 1 },
            &[]
        ));
        assert!(!same(doc! { "a": 1 }, doc! { "a": 1.0 }, &[]));
        assert!(!same(doc! { "a": 1 }, doc! { "a": 1_i64 }, &[]));
        assert!(!same(doc! { "a": [1, 2] }, doc! { "a": [2, 1] }, &[]));
        assert!(!same(doc! { "a": Bson::Null }, doc! {}, &[]));
    }

    #[test]
    fn an_ignored_path_is_no_difference_even_when_one_side_lacks_it() {
        let ignore = ["meta.at", "v"];
        let source = doc! { "a": 1, "v": 1, "meta": { "at": 1, "by": "x" } };
        assert!(same(source, doc! { "a": 1, "meta": { "by": "x" } }, &ignore));
        assert!(same(doc! { "a": 1, "meta": { "at": 1 } }, doc! { "a": 1 }, &ignore));
        assert!(!same(doc! { "meta": { "by": "x" } }, doc! { "meta": { "by": "y" } }, &ignore));
    }

    #[test]
    fn keys_match_as_mongodb_matches_them() {
        let key = |key: Bson| lookup_key(&key).unwrap();
        assert_eq!(key(1.into()), key(1_i64.into()));
        assert_eq!(key(1.into()), key(1.0.into()));
        assert_ne!(key(1.into()), key(1.5.into()));
        assert_ne!(key(1.into()), key("1".into()));
        // A float this large stands for many integers.
        assert_ne!(key(i64::MAX.into()), key((i64::MAX as f64).into()));
    }

    #[test]
    fn an_update_keeps_the_targets_id_and_ignored_fields() {
        let ignore = ["meta.at".to_string(), "v".into(), "gone".into()];
        let source = doc! { "_id": 1, "sku": "a", "n": 2, "v": 9, "meta": { "by": "s", "at": 9 }, "gone": true };
        let target = doc! { "_id": 7, "sku": "a", "n": 1, "v": 3, "meta": { "by": "t", "at": 3 }, "extra": 1 };
        let new = replacement(&source, &target, &ignore).unwrap();
        assert_eq!(new, doc! { "_id": 7, "sku": "a", "n": 2, "meta": { "by": "s", "at": 3 }, "v": 3 });
        // Also where the source has no parent for it.
        let kept = replacement(&doc! { "_id": 1 }, &doc! { "_id": 1, "meta": { "at": 3 } }, &ignore);
        assert_eq!(kept, Ok(doc! { "_id": 1, "meta": { "at": 3 } }));
    }

    /// MongoDB calls 1 and 1.0 equal, and "a" and "A" on a collection that
    /// ignores case. Neither is the document that was read.
    #[tokio::test]
    async fn what_only_looks_like_the_document_that_was_read_is_put_back() {
        let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else { return };
        let client = mongodb::Client::with_uri_str(&uri).await.unwrap();
        let db = client.database(&format!("mqlens_core_compare_back_{}", std::process::id()));
        db.run_command(doc! { "create": "c", "collation": { "locale": "en", "strength": 2 } }).await.unwrap();
        let (all, target) = (db.collection::<Document>("c"), db.collection::<RawDocumentBuf>("c"));
        let one = |v: Bson| doc! { "_id": 1, "v": v };
        for (read, now) in [(one(1.into()), one(1.0.into())), (one("a".into()), one("A".into()))] {
            all.insert_one(&now).await.unwrap();
            assert!(!replace_exactly(&target, &read, &one(5.into())).await.unwrap());
            assert_eq!(all.find_one(doc! {}).await.unwrap(), Some(now.clone()));
            assert!(!delete_exactly(&target, &read).await.unwrap());
            assert_eq!(all.find_one(doc! {}).await.unwrap(), Some(now.clone()));
            assert!(delete_exactly(&target, &now).await.unwrap());
        }
        // The server fills in an empty timestamp, so what was written cannot be
        // found again to undo it. That is told, not counted as skipped.
        all.insert_one(one(1.0.into())).await.unwrap();
        let new = one(mongodb::bson::Timestamp { time: 0, increment: 0 }.into());
        let new = doc! { "_id": 1, "at": new.get("v").unwrap() };
        let lost = replace_exactly(&target, &one(1.into()), &new).await.unwrap_err();
        assert!(lost.to_string().contains("could not be put back"), "{lost}");

        // Taken for a missing one, the other side's document would be deleted.
        all.drop().await.unwrap();
        db.run_command(doc! { "create": "c", "collation": { "locale": "en", "strength": 2 } }).await.unwrap();
        all.insert_one(doc! { "_id": "A" }).await.unwrap();
        db.collection("d").insert_one(doc! { "_id": "a" }).await.unwrap();
        let profile = serde_json::from_value(serde_json::json!({ "id": "x", "name": "x", "uri": uri })).unwrap();
        let connection = Arc::new(Connection::open(&profile, crate::oidc_login::no_browser_opener()).await.unwrap());
        let side =
            |name: &str| Side { connection: connection.clone(), database: db.name().into(), collection: name.into() };
        let request =
            Request { source: side("d"), target: side("c"), key: "_id".into(), filter: doc! {}, ignore: Vec::new() };
        let why = compare(request, &|_| {}).await.err().unwrap();
        assert!(why.contains("written differently on the other side"), "{why}");
        db.drop().await.unwrap();
    }
}
