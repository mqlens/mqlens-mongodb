//! Changing one document at a time.

use crate::compare::in_order_of;
use crate::connect::{refusal, Connection, Direct, Find};
use crate::profiles::{ConnectionMode, CONFIRM_MSG, READ_ONLY_MSG};
use crate::query_text::{parse, parse_list, to_text};
use futures::TryStreamExt as _;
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

impl Connection {
    /// Whether nothing can be written, as the profile asks, or as this app does
    /// not write through an MQLens Server yet.
    pub fn is_read_only(&self) -> bool {
        self.is_shared() || self.mode == ConnectionMode::ReadOnly
    }

    /// The way to the server for a change. Every one asks here.
    pub(crate) fn may_write(&self) -> Result<&Direct, String> {
        let direct = self.direct()?;
        if self.is_read_only() {
            return Err(READ_ONLY_MSG.into());
        }
        Ok(direct)
    }

    /// The collection to write to.
    //
    // The third mode, a typed confirmation, is for `writable_at_once`.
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
            let all = Document::new();
            let mut found = shared.find(database, collection, &this_one, &all, &all, 0, Some(1)).await?;
            let found = found.try_next().await?;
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
        let writable = self.writable(database, collection)?;
        if let Some(why) = &opened.cannot_edit {
            return Err(why.clone());
        }
        let edited = parse(text)?;
        if edited.get("_id") != Some(&opened.id) {
            return Err("The _id cannot be changed. Insert this as a new document instead.".into());
        }
        let edited = RawDocumentBuf::from_document(&edited).map_err(|e| e.to_string())?;
        // ponytail: the comparison follows the collection's collation, so on a
        // case-insensitive collection a change of case only goes unnoticed, as
        // does 1 becoming 1.0 anywhere.
        let unchanged = doc! {
            "_id": { "$eq": opened.id.clone() },
            "$expr": { "$eq": ["$$ROOT", { "$literal": opened.document.clone() }] },
        };
        let saved = writable.replace_one(unchanged, edited).await.map_err(|e| refusal("save", e))?;
        if saved.matched_count > 0 {
            return Ok(());
        }
        let still_there =
            writable.find_one(doc! { "_id": { "$eq": opened.id.clone() } }).await.map_err(|e| refusal("read", e))?;
        Err(if still_there.is_some() {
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

    pub(crate) fn writable_at_once(
        &self,
        database: &str,
        collection: &str,
        confirmed: bool,
    ) -> Result<Collection<RawDocumentBuf>, String> {
        let writable = self.writable(database, collection)?;
        if self.asks_for_name() && !confirmed {
            return Err(CONFIRM_MSG.into());
        }
        Ok(writable)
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
        let writable = self.writable_at_once(database, collection, confirmed)?;
        let update = read_update(update)?;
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
        let writable = self.writable_at_once(database, collection, confirmed)?;
        let gone = writable.delete_many(query.filter.clone()).await.map_err(|e| refusal("delete", e))?;
        Ok(gone.deleted_count)
    }

    pub async fn delete_document(&self, database: &str, collection: &str, opened: &Opened) -> Result<(), String> {
        let writable = self.writable(database, collection)?;
        let gone = writable
            .delete_one(doc! { "_id": { "$eq": opened.id.clone() } })
            .await
            .map_err(|e| refusal("delete", e))?;
        if gone.deleted_count == 0 {
            return Err("This document was already deleted.".into());
        }
        Ok(())
    }
}
