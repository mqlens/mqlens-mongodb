//! A database to copy or import into, or to copy from, whether this app
//! reaches it itself or an MQLens Server does.

use crate::compare::in_order_of;
use crate::connect::{refusal, refusal_of, Connection};
use crate::edit::changes;
use crate::indexes::{create_indexes_command, list, with_simple_collation};
use crate::server::shared::Shared;
use futures::stream::{BoxStream, StreamExt, TryStreamExt};
use mongodb::bson::{doc, oid::ObjectId, Bson, Document, RawDocumentBuf};
use mongodb::error::{CommandError, Error, ErrorKind, InsertManyError, WriteFailure};
use mongodb::Database;
use std::sync::Arc;

/// As they are stored, also what a `Document` cannot hold.
pub(crate) type Raws = BoxStream<'static, Result<RawDocumentBuf, String>>;

/// A document that was not added.
pub(crate) struct Refused {
    pub index: usize,
    pub code: i32,
    pub message: String,
}

/// Why a document was not written.
#[derive(Debug)]
pub(crate) enum Failed {
    /// MongoDB would not take this one: a duplicate key, or a failed rule.
    Refused(String),
    /// Anything else, such as a lost connection.
    Broken(String),
}

impl Failed {
    /// As a find-and-replace reports these as command errors.
    fn of(error: Error) -> Self {
        let refused = match &*error.kind {
            ErrorKind::Write(WriteFailure::WriteError(_)) => true,
            ErrorKind::Command(error) => matches!(error.code, 11000 | 121),
            _ => false,
        };
        let kind = if refused { Self::Refused } else { Self::Broken };
        kind(error.to_string())
    }

    /// A server passes on only the words of MongoDB.
    fn told(error: String) -> Self {
        let refused = ["E11000 ", "Document failed validation"].iter().any(|words| error.contains(words));
        let kind = if refused { Self::Refused } else { Self::Broken };
        kind(error)
    }
}

#[derive(Clone)]
pub(crate) enum Place {
    Direct(Database),
    Shared(Arc<Shared>, String),
}

impl Connection {
    /// For writing to it, ask `may` first.
    pub(crate) fn place(&self, database: &str) -> Result<Place, String> {
        Ok(match self.shared() {
            Some(shared) => Place::Shared(shared.clone(), database.into()),
            None => Place::Direct(self.client()?.database(database)),
        })
    }
}

fn before(bytes: prost::bytes::Bytes) -> Result<Option<RawDocumentBuf>, Failed> {
    if bytes.is_empty() {
        return Ok(None);
    }
    RawDocumentBuf::from_bytes(bytes.into()).map(Some).map_err(|e| Failed::Broken(e.to_string()))
}

impl Place {
    pub(crate) async fn read(&self, name: &str, filter: &Document) -> Result<Raws, String> {
        self.read_fields(name, filter, &Document::new()).await
    }

    pub(crate) async fn read_fields(&self, name: &str, filter: &Document, fields: &Document) -> Result<Raws, String> {
        let database = match self {
            Self::Shared(shared, database) => {
                return shared.find_raw(database, name, filter, &Document::new(), fields, 0, None).await;
            }
            Self::Direct(database) => database,
        };
        let failed = |e| refusal("read", e);
        let collection = database.collection::<RawDocumentBuf>(name);
        let found = collection.find(filter.clone()).projection(fields.clone());
        Ok(found.await.map_err(failed)?.map_err(failed).boxed())
    }

    pub(crate) async fn aggregate(&self, name: &str, stages: Vec<Document>) -> Result<Raws, String> {
        let database = match self {
            Self::Shared(shared, database) => return shared.aggregate_raw(database, name, stages).await,
            Self::Direct(database) => database,
        };
        let failed = |e| refusal("read", e);
        let collection = database.collection::<RawDocumentBuf>(name);
        let found = collection.aggregate(stages).allow_disk_use(true).with_type::<RawDocumentBuf>();
        Ok(found.await.map_err(failed)?.map_err(failed).boxed())
    }

    pub(crate) async fn find_id(&self, name: &str, id: &Bson) -> Result<Option<Document>, String> {
        let found = self.read(name, &doc! { "_id": { "$eq": id.clone() } }).await?.try_next().await?;
        let read = |raw: RawDocumentBuf| Document::try_from(raw.as_ref()).map_err(|e| e.to_string());
        found.map(read).transpose()
    }

    /// Tells how many were added, and which were not. If it `stops` at the
    /// first of those, a server may still add some that came after it.
    pub(crate) async fn add(
        &self,
        name: &str,
        documents: &[RawDocumentBuf],
        stops: bool,
    ) -> Result<(u64, Vec<Refused>), String> {
        let database = match self {
            Self::Shared(shared, database) => return shared.add(database, name, documents, stops).await,
            Self::Direct(database) => database,
        };
        let collection = database.collection::<RawDocumentBuf>(name);
        let Err(error) = collection.insert_many(documents).ordered(stops).await else {
            return Ok((documents.len() as u64, Vec::new()));
        };
        let errors = match error.kind.as_ref() {
            ErrorKind::InsertMany(InsertManyError { write_errors: Some(errors), .. }) if !errors.is_empty() => errors,
            _ => return Err(refusal("add", error)),
        };
        let added = match stops {
            true => errors[0].index,
            false => documents.len() - errors.len(),
        };
        let refused =
            errors.iter().map(|error| Refused { index: error.index, code: error.code, message: error.message.clone() });
        Ok((added as u64, refused.collect()))
    }

    /// Puts `document` where the one with this `id` is.
    pub(crate) async fn replace(&self, name: &str, id: Bson, document: &RawDocumentBuf) -> Result<(), String> {
        let (shared, database) = match self {
            Self::Shared(shared, database) => (shared, database),
            Self::Direct(database) => {
                let collection = database.collection::<RawDocumentBuf>(name);
                let replaced = collection.replace_one(doc! { "_id": id }, document).await;
                return replaced.map(drop).map_err(|e| refusal("replace", e));
            }
        };
        let gone = || format!("The document with the _id {id} was changed by someone else in the meantime.");
        let old = self.find_id(name, &id).await?.ok_or_else(gone)?;
        let mut new = Document::try_from(document.as_ref()).map_err(|e| e.to_string())?;
        // 7 finds 7.0, which stays what it is.
        new.insert("_id", old.get("_id").cloned().unwrap_or(Bson::Null));
        let changes = changes(&old, &new)?;
        let unchanged = doc! { "_id": { "$eq": id.clone() }, "$expr": { "$eq": ["$$ROOT", { "$literal": old }] } };
        if !changes.is_empty() && shared.update(database, name, &unchanged, &changes).await? == 0 {
            return Err(gone());
        }
        Ok(())
    }

    pub(crate) async fn add_one(&self, name: &str, document: RawDocumentBuf) -> Result<(), Failed> {
        match self {
            Self::Shared(..) => {
                let (_, refused) = self.add(name, &[document], true).await.map_err(Failed::Broken)?;
                refused.into_iter().next().map_or(Ok(()), |one| Err(Failed::Refused(one.message)))
            }
            Self::Direct(database) => {
                let added = database.collection::<RawDocumentBuf>(name).insert_one(document).await;
                added.map(drop).map_err(Failed::of)
            }
        }
    }

    /// How `new` is stored in the place of `old`. A server gets only what
    /// differs, and MongoDB adds new fields at the end, by name.
    pub(crate) fn in_place_of(&self, old: &Document, new: Document) -> Document {
        if matches!(self, Self::Direct(_)) {
            return new;
        }
        let ordered = in_order_of(&old.clone().into(), new.into());
        let ordered = ordered.as_document().cloned().unwrap_or_default();
        let (kept, mut others): (Vec<_>, Vec<_>) = ordered.into_iter().partition(|(name, _)| old.contains_key(name));
        others.sort_by(|a, b| a.0.cmp(&b.0));
        kept.into_iter().chain(others).collect()
    }

    /// Puts `new` in the place of `old`, if `filter` finds one. Tells what
    /// was there.
    pub(crate) async fn take_for(
        &self,
        name: &str,
        filter: Document,
        old: &Document,
        new: &Document,
    ) -> Result<Option<RawDocumentBuf>, Failed> {
        match self {
            Self::Shared(shared, database) => {
                let changes = changes(old, new).map_err(Failed::Refused)?;
                let done = shared.update_one(database, name, &filter, &changes).await.map_err(Failed::told)?;
                before(done.before_bson)
            }
            Self::Direct(database) => {
                let new = RawDocumentBuf::from_document(new).map_err(|e| Failed::Refused(e.to_string()))?;
                database.collection(name).find_one_and_replace(filter, new).await.map_err(Failed::of)
            }
        }
    }

    /// Deletes a document, if `filter` finds one. Tells what was there.
    pub(crate) async fn take(&self, name: &str, filter: Document) -> Result<Option<RawDocumentBuf>, Failed> {
        match self {
            Self::Shared(shared, database) => {
                let done = shared.delete_one(database, name, &filter).await.map_err(Failed::told)?;
                before(done.before_bson)
            }
            Self::Direct(database) => database.collection(name).find_one_and_delete(filter).await.map_err(Failed::of),
        }
    }

    /// Makes a collection or a view with these `options`, which are no rules.
    pub(crate) async fn create(&self, name: &str, options: Document) -> Result<(), String> {
        let (shared, database) = match self {
            Self::Shared(shared, database) => (shared, database),
            Self::Direct(database) => {
                let mut command = doc! { "create": name };
                command.extend(options);
                return database.run_command(command).await.map(drop).map_err(|e| refusal_of("create", name, e));
            }
        };
        let (mut stages, mut source, mut others) = (Vec::new(), None, Vec::new());
        for (option, value) in options {
            match (option.as_str(), value) {
                ("viewOn", Bson::String(name)) => source = Some(name),
                ("pipeline", Bson::Array(list)) => {
                    stages = list.into_iter().filter_map(|stage| stage.as_document().cloned()).collect()
                }
                _ => others.push(option),
            }
        }
        if !others.is_empty() {
            return Err(format!("An MQLens Server cannot make one with these options: {}.", others.join(", ")));
        }
        match source {
            Some(source) => shared.create_view(database, name, &source, stages).await,
            None => shared.create_collection(database, name).await,
        }
    }

    /// Changes a view that is there.
    pub(crate) async fn change_view(&self, name: &str, options: Document) -> Result<(), String> {
        let Self::Direct(database) = self else {
            return Err("An MQLens Server cannot change a view that is there. Drop it first.".into());
        };
        let mut command = doc! { "collMod": name };
        command.extend(options);
        database.run_command(command).await.map(drop).map_err(|e| refusal_of("replace", "the view", e))
    }

    pub(crate) async fn set_rules(&self, name: &str, rules: Document) -> Result<(), String> {
        match self {
            Self::Shared(shared, database) => {
                let option = |name, otherwise| rules.get_str(name).unwrap_or(otherwise);
                let (level, action) = (option("validationLevel", "strict"), option("validationAction", "error"));
                let validator = rules.get_document("validator").cloned().unwrap_or_default();
                shared.set_rules(database, name, validator, level, action).await
            }
            Self::Direct(database) => {
                let mut command = doc! { "collMod": name };
                command.extend(rules);
                database.run_command(command).await.map(drop).map_err(|e| refusal_of("copy", "the rules", e))
            }
        }
    }

    pub(crate) async fn indexes(&self, name: &str) -> Result<Vec<Document>, String> {
        match self {
            Self::Shared(shared, database) => {
                let mut specs = shared.indexes(database, name).await?;
                with_simple_collation(&mut specs);
                Ok(specs)
            }
            Self::Direct(database) => list(database, name).await.map_err(|e| refusal_of("read", "the indexes", e)),
        }
    }

    /// Makes an index, unless one like it is there already. Tells whether it did.
    pub(crate) async fn create_index(&self, name: &str, spec: Document) -> Result<bool, String> {
        let database = match self {
            Self::Shared(shared, database) => {
                // A server says yes to one that is there.
                let there = shared.indexes(database, name).await?;
                if there.iter().any(|index| index.get("name") == spec.get("name")) {
                    return Ok(false);
                }
                return match shared.create_index(database, name, &spec).await {
                    // It passes on only the words of MongoDB.
                    Err(error) if error.contains("Index already exists with a different name") => Ok(false),
                    done => done.map(|()| true),
                };
            }
            Self::Direct(database) => database,
        };
        let index = spec.get_str("name").unwrap_or_default().to_string();
        match database.run_command(create_indexes_command(name, spec, None)).await {
            Ok(told) => Ok(told.get("numIndexesBefore") != told.get("numIndexesAfter")),
            Err(error) => match error.kind.as_ref() {
                ErrorKind::Command(CommandError { code: 85 | 86, .. }) => Ok(false),
                _ => Err(refusal_of("create", &format!("the index {index}"), error)),
            },
        }
    }

    pub(crate) async fn drop_collection(&self, name: &str) -> Result<(), String> {
        match self {
            Self::Shared(shared, database) => shared.drop_collection(database, name).await,
            Self::Direct(database) => {
                database.collection::<Document>(name).drop().await.map_err(|e| refusal_of("drop", name, e))
            }
        }
    }

    /// Puts `new` in the place of `name`.
    pub(crate) async fn swap(&self, new: &str, name: &str) -> Result<(), String> {
        let (shared, database) = match self {
            Self::Shared(shared, database) => (shared, database),
            Self::Direct(database) => {
                let full = |name| format!("{}.{name}", database.name());
                let command = doc! { "renameCollection": full(new), "to": full(name), "dropTarget": true };
                let swapped = database.client().database("admin").run_command(command).await;
                return swapped.map(drop).map_err(|e| refusal_of("replace", "the collection", e));
            }
        };
        // A server does not do it in one step, so nothing is dropped before
        // the new one is in its place.
        let old = format!("tmp_mqlens_old_{}", ObjectId::new());
        shared.rename_collection(database, name, &old).await?;
        if let Err(error) = shared.rename_collection(database, new, name).await {
            return Err(match shared.rename_collection(database, &old, name).await {
                Ok(()) => error,
                Err(_) => format!("{error} What was {name} is now called {old}."),
            });
        }
        let dropped = shared.drop_collection(database, &old).await;
        dropped.map_err(|e| format!("{name} was replaced, but the old one is still there as {old}: {e}"))
    }
}
