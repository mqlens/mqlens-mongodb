//! Changing one document at a time.

use crate::compare::in_order_of;
use crate::connect::{refusal, Connection, Direct, Find};
use crate::profiles::{ConnectionMode, CONFIRM_MSG, READ_ONLY_MSG};
use crate::query_text::{parse, parse_list, to_text};
use mongodb::bson::{doc, Bson, Document, RawDocumentBuf};
use mongodb::options::UpdateModifications;
use mongodb::Collection;

/// Reads `{ $set: { … } }`, or a list of such stages. Anything else would
/// replace whole documents.
pub fn read_update(text: &str) -> Result<UpdateModifications, String> {
    let is_update = |update: &Document| !update.is_empty() && update.keys().all(|name| name.starts_with('$'));
    let what = "An update needs operators, as in { $set: { field: value } }.";
    if !text.trim_start().starts_with('[') {
        let update = parse(text)?;
        return if is_update(&update) { Ok(update.into()) } else { Err(what.into()) };
    }
    let stages: Option<Vec<Document>> = parse_list(text)?
        .into_iter()
        .map(|stage| match stage {
            Bson::Document(stage) if stage.len() == 1 && is_update(&stage) => Some(stage),
            _ => None,
        })
        .collect();
    let stages = stages.filter(|stages| !stages.is_empty());
    Ok(stages.ok_or(format!("{what} In a list, each stage has one."))?.into())
}

/// Saving sends the old document along with the new, and the server takes 16 MB.
const MAX_EDITED: usize = 8_000_000;

/// A document as it was when it was opened, in full.
#[derive(Debug)]
pub struct Opened {
    id: Bson,
    document: Document,
    pub text: String,
    /// Why saving is not possible.
    pub cannot_edit: Option<String>,
}

impl Opened {
    /// Tells the document apart from others, as `_id: 1`.
    pub fn id_text(&self) -> String {
        let text = to_text(&doc! { "_id": self.id.clone() });
        text[1..text.len() - 1].trim().to_string()
    }

    /// Its text with the fields in the order that `other` has them.
    pub fn text_beside(&self, other: &Opened) -> String {
        let ordered = in_order_of(&other.document.clone().into(), self.document.clone().into());
        ordered.as_document().map(to_text).unwrap_or_default()
    }
}

/// The update that makes `old` into `new`, or nothing if they are the same. An
/// MQLens Server loses the order of the fields in a document sent whole.
pub(crate) fn changes(old: &Document, new: &Document) -> Result<Document, String> {
    let kept = |one: &Document, other: &Document| -> Vec<String> {
        one.keys().filter(|name| other.contains_key(name)).cloned().collect()
    };
    if kept(old, new) != kept(new, old) {
        return Err("An MQLens Server cannot change the order of a document's fields.".into());
    }
    // As stored, which also tells number types and the order inside apart.
    let stored = |value: &Bson| RawDocumentBuf::from_document(&doc! { "": value }).map_err(|e| e.to_string());
    let (mut set, mut unset) = (Document::new(), Document::new());
    for (name, value) in new {
        if old.get(name).map(stored).transpose()? != Some(stored(value)?) {
            set.insert(name, value);
        }
    }
    for name in old.keys().filter(|name| !new.contains_key(name)) {
        unset.insert(name, "");
    }
    // It would be taken for a path.
    let odd = |name: &&String| name.is_empty() || name.starts_with('$') || name.contains('.');
    if let Some(name) = set.keys().chain(unset.keys()).find(odd) {
        return Err(format!("An MQLens Server cannot change a field with the name \"{name}\"."));
    }
    let both = [("$set", set), ("$unset", unset)];
    Ok(both
        .into_iter()
        .filter(|(_, fields)| !fields.is_empty())
        .map(|(act, fields)| (act.into(), fields.into()))
        .collect())
}

/// What an MQLens Server calls the kinds of change that a role allows.
pub(crate) const WRITE: &str = "write";
pub(crate) const SHAPE: &str = "ddl";
pub(crate) const ADMIN: &str = "admin";

impl Connection {
    /// Whether no document can be written, as the profile asks, or as the role
    /// says that the user has on an MQLens Server.
    pub fn is_read_only(&self) -> bool {
        self.may(WRITE).is_err()
    }

    /// Whether collections, views, indexes and rules can be changed.
    pub fn may_shape(&self) -> bool {
        self.may(SHAPE).is_ok()
    }

    /// Whether operations, users and the profiler can be changed.
    pub fn may_manage(&self) -> bool {
        self.may(ADMIN).is_ok()
    }

    /// Whether operations, users and what the profiler keeps can be seen.
    pub fn may_look_into(&self) -> bool {
        self.shared().is_none_or(|shared| shared.allows(ADMIN))
    }

    /// Every change asks here. `act` is what an MQLens Server calls its kind.
    pub(crate) fn may(&self, act: &str) -> Result<(), String> {
        if self.mode == ConnectionMode::ReadOnly {
            return Err(READ_ONLY_MSG.into());
        }
        if self.shared().is_some_and(|shared| !shared.allows(act)) {
            return Err("Your role on this connection does not allow this.".into());
        }
        Ok(())
    }

    /// The way to the server itself for a change.
    pub(crate) fn may_write(&self) -> Result<&Direct, String> {
        self.may(WRITE)?;
        self.direct()
    }

    /// Whether a change to many documents may go on.
    pub(crate) fn may_at_once(&self, confirmed: bool) -> Result<(), String> {
        self.may(WRITE)?;
        if self.asks_for_name() && !confirmed {
            return Err(CONFIRM_MSG.into());
        }
        Ok(())
    }

    /// The collection to write to.
    //
    // The third mode, a typed confirmation, is for `may_at_once`.
    pub(crate) fn writable(&self, database: &str, collection: &str) -> Result<Collection<RawDocumentBuf>, String> {
        Ok(self.may_write()?.client.database(database).collection(collection))
    }

    /// Reads the whole document behind `row`, which `query` found and may show
    /// in part.
    pub async fn open_document(
        &self,
        database: &str,
        collection: &str,
        query: &Find,
        row: &Document,
    ) -> Result<Opened, String> {
        // `{ _id: "$name" }` puts another value in its place, `{ "_id.a": 1 }` a part.
        let whole = !query.fields.keys().any(|name| name.starts_with("_id."));
        let stored_id = whole
            && matches!(
                query.fields.get("_id"),
                None | Some(Bson::Boolean(_) | Bson::Int32(_) | Bson::Int64(_) | Bson::Double(_))
            );
        let id = row.get("_id").filter(|_| stored_id).cloned().ok_or(
            "These results do not include the documents' own _id, so MQLens cannot tell which document this is. Add _id to the fields.",
        )?;
        let this_one = doc! { "_id": { "$eq": id.clone() } };
        let found: Option<RawDocumentBuf> = if let Some(shared) = self.shared() {
            let found = shared.find_one(database, collection, &this_one).await?;
            found.map(|found| RawDocumentBuf::from_document(&found)).transpose().map_err(|e| e.to_string())?
        } else {
            let collection = self.client()?.database(database).collection(collection);
            collection.find_one(this_one).await.map_err(|e| refusal("read", e))?
        };
        let raw = found.ok_or("This document was deleted.")?;
        let document = Document::try_from(raw.as_ref()).map_err(|e| format!("Failed to read documents: {e}"))?;
        let text = to_text(&document);
        let size = raw.as_bytes().len();
        // Compared as stored, since that also tells number types apart.
        let same = parse(&text).ok().and_then(|read| RawDocumentBuf::from_document(&read).ok()) == Some(raw);
        let cannot_edit = if size > MAX_EDITED {
            Some("This document is larger than 8 MB, so it cannot be edited here.".into())
        } else if !same {
            Some("This document holds something that text would change, such as a field named like a type ($date, $oid), so it cannot be edited here.".into())
        } else {
            None
        };
        Ok(Opened { id, document, text, cannot_edit })
    }

    /// Replaces a document with `text`, unless it changed since it was opened.
    pub async fn save_document(
        &self,
        database: &str,
        collection: &str,
        opened: &Opened,
        text: &str,
    ) -> Result<(), String> {
        self.may(WRITE)?;
        if let Some(why) = &opened.cannot_edit {
            return Err(why.clone());
        }
        let edited = parse(text)?;
        if edited.get("_id") != Some(&opened.id) {
            return Err("The _id cannot be changed. Insert this as a new document instead.".into());
        }
        // ponytail: the comparison follows the collection's collation, so on a
        // case-insensitive collection a change of case only goes unnoticed, as
        // does 1 becoming 1.0 anywhere.
        let unchanged = doc! {
            "_id": { "$eq": opened.id.clone() },
            "$expr": { "$eq": ["$$ROOT", { "$literal": opened.document.clone() }] },
        };
        let this_one = doc! { "_id": { "$eq": opened.id.clone() } };
        let still_there = if let Some(shared) = self.shared() {
            let changes = changes(&opened.document, &edited)?;
            if changes.is_empty() || shared.update(database, collection, &unchanged, &changes).await? > 0 {
                return Ok(());
            }
            shared.find_one(database, collection, &this_one).await?.is_some()
        } else {
            let writable = self.writable(database, collection)?;
            let edited = RawDocumentBuf::from_document(&edited).map_err(|e| e.to_string())?;
            let saved = writable.replace_one(unchanged, edited).await.map_err(|e| refusal("save", e))?;
            if saved.matched_count > 0 {
                return Ok(());
            }
            writable.find_one(this_one).await.map_err(|e| refusal("read", e))?.is_some()
        };
        Err(if still_there {
            "Not saved. This document was changed by someone else since you opened it. Open it again to see the current version."
        } else {
            "Not saved. This document was deleted since you opened it."
        }
        .into())
    }

    pub async fn insert_document(&self, database: &str, collection: &str, text: &str) -> Result<(), String> {
        self.insert(database, collection, parse(text)?).await.map(|_| ())
    }

    /// Adds `document` and tells its `_id`.
    pub(crate) async fn insert(&self, database: &str, collection: &str, document: Document) -> Result<Bson, String> {
        if let Some(shared) = self.shared() {
            self.may(WRITE)?;
            return shared.insert(database, collection, document).await;
        }
        let writable = self.writable(database, collection)?;
        let document = RawDocumentBuf::from_document(&document).map_err(|e| e.to_string())?;
        let inserted = writable.insert_one(document).await.map_err(|e| refusal("insert", e))?;
        Ok(inserted.inserted_id)
    }

    /// Whether a change to many documents has to be confirmed by typing the
    /// name of the collection.
    pub fn asks_for_name(&self) -> bool {
        self.mode == ConnectionMode::ConfirmDestructive
    }

    /// How many documents a change to all that `query` finds is about.
    pub async fn count_exactly(&self, database: &str, collection: &str, query: &Find) -> Result<u64, String> {
        if let Some(shared) = self.shared() {
            return shared.count(database, collection, &query.filter, false).await;
        }
        let collection = self.client()?.database(database).collection::<Document>(collection);
        collection.count_documents(query.filter.clone()).await.map_err(|e| refusal("count", e))
    }

    /// Changes every document that `query` finds, whatever page is shown.
    /// Tells how many are different now.
    pub async fn update_many(
        &self,
        database: &str,
        collection: &str,
        query: &Find,
        update: &str,
        confirmed: bool,
    ) -> Result<u64, String> {
        self.may_at_once(confirmed)?;
        let update = read_update(update)?;
        if let Some(shared) = self.shared() {
            let UpdateModifications::Document(update) = update else {
                return Err("An MQLens Server does not take an update that is a list of stages.".into());
            };
            return shared.update_many(database, collection, &query.filter, &update).await;
        }
        let writable = self.writable(database, collection)?;
        let updated = writable.update_many(query.filter.clone(), update).await.map_err(|e| refusal("update", e))?;
        Ok(updated.modified_count)
    }

    /// Deletes every document that `query` finds, and tells how many.
    pub async fn delete_many(
        &self,
        database: &str,
        collection: &str,
        query: &Find,
        confirmed: bool,
    ) -> Result<u64, String> {
        self.may_at_once(confirmed)?;
        if let Some(shared) = self.shared() {
            return shared.delete_many(database, collection, &query.filter).await;
        }
        let writable = self.writable(database, collection)?;
        let gone = writable.delete_many(query.filter.clone()).await.map_err(|e| refusal("delete", e))?;
        Ok(gone.deleted_count)
    }

    pub async fn delete_document(&self, database: &str, collection: &str, opened: &Opened) -> Result<(), String> {
        self.may(WRITE)?;
        let this_one = doc! { "_id": { "$eq": opened.id.clone() } };
        let gone = if let Some(shared) = self.shared() {
            shared.delete(database, collection, &this_one).await?
        } else {
            let writable = self.writable(database, collection)?;
            writable.delete_one(this_one).await.map_err(|e| refusal("delete", e))?.deleted_count
        };
        if gone == 0 {
            return Err("This document was already deleted.".into());
        }
        Ok(())
    }
}
