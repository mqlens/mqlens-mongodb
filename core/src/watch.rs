//! Following what changes in a collection, a database or a whole server.

use crate::connect::{cell, refusal_of, Connection, READ_TIMEOUT};
use crate::query_text::to_text;
use mongodb::bson::{doc, document::ValueAccessError, to_bson, Bson, DateTime, Document, RawDocumentBuf};
use mongodb::change_stream::{event::ResumeToken, ChangeStream};
use mongodb::error::{Error, ErrorKind};

/// One change.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Change {
    /// As the server calls it: "insert", "dropDatabase".
    pub kind: String,
    /// As people read it: "Insert", "Drop database".
    pub label: String,
    pub database: String,
    /// Empty when all of a database is meant.
    pub collection: String,
    /// The `_id` of the document. Empty when none is meant.
    pub document: String,
    /// How much was written.
    pub wrote: String,
    pub at: String,
    /// The document that was written, the fields that were changed, or the
    /// event itself when it is about something else.
    pub text: String,
    key: Option<Document>,
}

/// A place between two changes, from which they can be followed again.
#[derive(Clone)]
pub struct Position(ResumeToken);

#[allow(clippy::large_enum_variant)]
pub enum Step {
    Change(Change),
    /// None yet. The position may have moved on.
    Nothing,
    /// There will be no more, for what was watched is gone.
    Over,
}

pub struct Watch(ChangeStream<RawDocumentBuf>);

impl Watch {
    pub async fn next(&mut self) -> Result<Step, String> {
        let event = self.0.next_if_any().await.map_err(failed)?;
        let Some(event) = event else {
            return Ok(if self.0.is_alive() { Step::Nothing } else { Step::Over });
        };
        // Not as the driver's own event, which takes a stored
        // `{ $numberLong: "7" }` for a number.
        let event = Document::try_from(event.as_ref()).map_err(|e| failed(e.into()))?;
        Ok(Step::Change(Change::read(event)))
    }

    /// Where the last step has led.
    pub fn position(&self) -> Option<Position> {
        self.0.resume_token().map(Position)
    }
}

impl Connection {
    /// Follows the changes of these `kinds`, or of any when there are none,
    /// after `from` or from now on.
    pub async fn watch(
        &self,
        database: Option<&str>,
        collection: Option<&str>,
        kinds: &[&str],
        from: Option<Position>,
    ) -> Result<Watch, String> {
        let client = self.client()?;
        let database = database.map(|database| client.database(database));
        let collection = database.as_ref().zip(collection);
        let collection = collection.map(|(database, name)| database.collection::<Document>(name));
        let watch = match (&database, &collection) {
            (_, Some(collection)) => collection.watch(),
            (Some(database), None) => database.watch(),
            (None, None) => client.watch(),
        };
        let mut wanted = vec![doc! { "operationType": { "$in": kinds } }];
        if let Some(from) = &from {
            // The server looks for the change it starts after, and must find it.
            wanted.push(doc! { "_id": to_bson(&from.0).map_err(|e| failed(e.into()))? });
        }
        let watch = match kinds {
            [] => watch,
            _ => watch.pipeline([doc! { "$match": { "$or": wanted } }]),
        };
        // Unlike `resume_after`, this goes on after a collection was dropped.
        let watch = match from {
            Some(from) => watch.start_after(from.0),
            None => watch,
        };
        Ok(Watch(watch.await.map_err(failed)?.with_type()))
    }

    /// The document as it is now, if it is still there.
    pub async fn changed_document(&self, change: &Change) -> Result<Option<String>, String> {
        let Some(key) = &change.key else { return Ok(None) };
        let documents = self.client()?.database(&change.database).collection::<RawDocumentBuf>(&change.collection);
        let failed = |e| refusal_of("read", "the document", e);
        let document = documents.find_one(key.clone()).max_time(READ_TIMEOUT).await.map_err(failed)?;
        let document = document.map(|document| Document::try_from(document.as_ref()));
        let document = document.transpose().map_err(|e| failed(e.into()))?;
        Ok(document.as_ref().map(to_text))
    }
}

fn failed(error: Error) -> String {
    match error.kind.as_ref() {
        // The $changeStream stage is only supported on replica sets.
        ErrorKind::Command(error) if error.code == 40573 => {
            "Changes can only be watched on a replica set or a sharded cluster. This server stands alone.".into()
        }
        // The change stream history was lost.
        ErrorKind::Command(error) if error.code == 286 => {
            "The server no longer keeps the changes since you paused.".into()
        }
        _ => refusal_of("watch", "the changes", error),
    }
}

impl Change {
    fn read(mut event: Document) -> Self {
        let kind = event.get_str("operationType").unwrap_or_default().to_string();
        let place = |name| {
            let place = event.get_document("ns").and_then(|place| place.get_str(name));
            place.unwrap_or_default().to_string()
        };
        let (database, collection) = (place("db"), place("coll"));
        let key = event.get_document("documentKey").ok().cloned();
        let at = event.get_datetime("wallTime").copied().or_else(|_| {
            // Before MongoDB 6.0.
            let time = event.get_timestamp("clusterTime")?;
            Ok::<_, ValueAccessError>(DateTime::from_millis(i64::from(time.time) * 1000))
        });
        let at = at.map(moment).unwrap_or_default();
        let (wrote, written) = if let Ok(document) = event.get_document("fullDocument") {
            ("Whole document".into(), document.clone())
        } else if let Ok(update) = event.get_document("updateDescription") {
            let empty = |value: &Bson| match value {
                Bson::Array(items) => items.is_empty(),
                Bson::Document(fields) => fields.is_empty(),
                _ => false,
            };
            let update: Document = update.clone().into_iter().filter(|(_, value)| !empty(value)).collect();
            let set = update.get_document("updatedFields").map_or(0, |fields| fields.len());
            let removed = |name| update.get_array(name).map_or(0, |fields| fields.len());
            let count = set + removed("removedFields") + removed("truncatedArrays");
            (if count == 1 { "1 field".into() } else { format!("{count} fields") }, update)
        } else {
            for name in ["_id", "clusterTime", "wallTime"] {
                event.remove(name);
            }
            (String::new(), event)
        };
        Self {
            label: label(&kind),
            document: key.as_ref().and_then(|key| key.get("_id")).map(cell).unwrap_or_default(),
            text: to_text(&written),
            kind,
            database,
            collection,
            wrote,
            at,
            key,
        }
    }
}

/// "2026-12-31 10:41:08 UTC"
pub(crate) fn moment(date: DateTime) -> String {
    let date = date.try_to_rfc3339_string().unwrap_or_default();
    date.get(..19).map(|date| format!("{} UTC", date.replace('T', " "))).unwrap_or_default()
}

pub(crate) fn label(kind: &str) -> String {
    let mut label = String::new();
    for letter in kind.chars() {
        if label.is_empty() {
            label.extend(letter.to_uppercase());
        } else if letter.is_uppercase() {
            label.push(' ');
            label.extend(letter.to_lowercase());
        } else {
            label.push(letter);
        }
    }
    label
}
