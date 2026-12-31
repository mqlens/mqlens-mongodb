//! Copying collections to another database, on this server or another one.

use crate::collections::own;
use crate::connect::{refusal, refusal_of, Connection};
use crate::files::Progress;
use crate::import::{add, Done, Existing, BATCH, BATCH_BYTES};
use crate::indexes::{create_indexes_command, is_set, list};
use crate::profiles::{CONFIRM_MSG, READ_ONLY_MSG};
use futures::stream::TryStreamExt;
use mongodb::bson::{doc, oid::ObjectId, Document, RawDocumentBuf};
use mongodb::error::{CommandError, ErrorKind};
use mongodb::Database;
use tokio::sync::mpsc::{unbounded_channel, UnboundedSender};

/// What to do with a collection that is there already.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum There {
    /// Adds the documents it does not have.
    Keep,
    Skip,
    Replace,
}

#[derive(Clone, Debug)]
pub struct Copy {
    /// Each collection, and what it is to be called.
    pub names: Vec<(String, String)>,
    pub there: There,
    pub indexes: bool,
    /// Which documents go along.
    pub filter: Document,
}

#[derive(Clone, Debug, Default, PartialEq)]
pub struct Copied {
    pub collections: u64,
    pub added: u64,
    /// Documents that were there already.
    pub kept: u64,
    pub indexes: u64,
    /// Indexes that would have deleted documents that were there already.
    pub expiring: u64,
    /// The collections that were left as they are.
    pub left: Vec<String>,
    /// The collections that could not be copied, and why.
    pub failed: Vec<(String, String)>,
}

/// What a collection or a view can be made with.
const OPTIONS: [&str; 15] = [
    "capped",
    "size",
    "max",
    "collation",
    "timeseries",
    "expireAfterSeconds",
    "clusteredIndex",
    "changeStreamPreAndPostImages",
    "storageEngine",
    "indexOptionDefaults",
    "validator",
    "validationLevel",
    "validationAction",
    "viewOn",
    "pipeline",
];

/// Another server's words become part of a command, so only these do.
fn known(options: Document) -> Result<Document, String> {
    if options.contains_key("encryptedFields") {
        return Err("Its fields are encrypted, and a copy would not keep them so.".into());
    }
    Ok(options.into_iter().filter(|(name, _)| OPTIONS.contains(&name.as_str())).collect())
}

/// What came of one collection: its documents, how many indexes were made, and
/// how many were not, as they delete documents.
type Moved = (Done, u64, u64);

/// One collection on its way. Owns all it needs, to clean up after itself also
/// when nobody waits for it anymore.
struct Move {
    from: Database,
    name: String,
    to: Database,
    /// Where it is written to.
    into: String,
    /// What it takes the place of in the end.
    replaces: Option<String>,
    /// As the server describes it, or nothing if only documents go.
    options: Option<Document>,
    indexes: bool,
    filter: Document,
    /// Is told how many documents were read. Closes when this is to stop.
    tell: UnboundedSender<u64>,
}

impl Move {
    async fn run(self) -> Result<Moved, String> {
        let done = self.fill().await;
        if done.is_err() && self.replaces.is_some() {
            self.to.collection::<Document>(&self.into).drop().await.ok();
        }
        done
    }

    /// Whether nobody waits for this anymore.
    fn stopped(&self) -> Result<(), String> {
        if self.tell.is_closed() {
            return Err("Stopped.".into());
        }
        Ok(())
    }

    async fn fill(&self) -> Result<Moved, String> {
        let mut rules = doc! { "collMod": &self.into };
        if let Some(options) = &self.options {
            let mut command = doc! { "create": &self.into };
            for (name, value) in options {
                // Documents may be older than the rules, so these come last.
                let rule = ["validator", "validationLevel", "validationAction"].contains(&name.as_str());
                if rule { &mut rules } else { &mut command }.insert(name, value);
            }
            let made = self.to.run_command(command).await;
            made.map_err(|e| refusal_of("create", "the collection", e))?;
        }
        let mut done = Done::default();
        let failed = |e| refusal("read", e);
        let source = self.from.collection::<RawDocumentBuf>(&self.name);
        let target = self.to.collection::<RawDocumentBuf>(&self.into);
        let mut found = source.find(self.filter.clone()).await.map_err(failed)?;
        let (mut batch, mut bytes, mut read) = (Vec::new(), 0, 0);
        loop {
            let next = found.try_next().await.map_err(failed)?;
            let ends = next.is_none();
            if let Some(document) = next {
                bytes += document.as_bytes().len();
                batch.push(document);
            }
            if !batch.is_empty() && (ends || batch.len() == BATCH || bytes >= BATCH_BYTES) {
                add(&target, &batch, Existing::Skip, &mut done).await?;
                read += batch.len() as u64;
                self.tell.send(read).ok();
                (batch, bytes) = (Vec::new(), 0);
            }
            self.stopped()?;
            if ends {
                break;
            }
        }
        let (made, expiring) = if self.indexes { self.copy_indexes().await? } else { (0, 0) };
        if rules.len() > 1 {
            self.to.run_command(rules).await.map_err(|e| refusal_of("copy", "the rules", e))?;
        }
        self.stopped()?;
        if let Some(name) = &self.replaces {
            let full = |name| format!("{}.{name}", self.to.name());
            let command = doc! { "renameCollection": full(&self.into), "to": full(name), "dropTarget": true };
            let swapped = self.to.client().database("admin").run_command(command).await;
            swapped.map_err(|e| refusal_of("replace", "the collection", e))?;
        }
        Ok((done, made, expiring))
    }

    async fn copy_indexes(&self) -> Result<(u64, u64), String> {
        let specs = list(&self.from, &self.name).await.map_err(|e| refusal_of("read", "the indexes", e))?;
        let (mut made, mut expiring) = (0, 0);
        for mut spec in specs {
            let name = spec.get_str("name").unwrap_or_default().to_string();
            // Comes with the collection.
            if name == "_id_" || is_set(&spec, "clustered") {
                continue;
            }
            // It would delete old documents that were there before.
            if self.options.is_none() && spec.contains_key("expireAfterSeconds") {
                expiring += 1;
                continue;
            }
            self.stopped()?;
            // Old servers tell which collection it is of.
            spec.remove("ns");
            match self.to.run_command(create_indexes_command(&self.into, spec, None)).await {
                Ok(told) => made += u64::from(told.get("numIndexesBefore") != told.get("numIndexesAfter")),
                Err(error) => match error.kind.as_ref() {
                    // One like it is there already, and stays.
                    ErrorKind::Command(CommandError { code: 85 | 86, .. }) => {}
                    _ => return Err(refusal_of("create", &format!("the index {name}"), error)),
                },
            }
        }
        Ok((made, expiring))
    }
}

impl Connection {
    /// Copies collections and views to `to`. One that fails does not hold up
    /// the others. What is replaced stays until all of the new one is there.
    /// `confirmed` as in `update_many`, to replace collections.
    pub async fn copy(
        &self,
        database: &str,
        to: &Connection,
        to_database: &str,
        copy: &Copy,
        confirmed: bool,
        progress: Progress<'_>,
    ) -> Result<Copied, String> {
        if to.is_read_only() {
            return Err(READ_ONLY_MSG.into());
        }
        if ["config", "local"].contains(&to_database) {
            return Err(own(to_database));
        }
        for (ix, (from, name)) in copy.names.iter().enumerate() {
            if name.is_empty() {
                return Err("Type a name.".into());
            }
            if name.starts_with("system.") {
                return Err(own(name));
            }
            if copy.names[..ix].iter().any(|(_, other)| other == name) {
                return Err(format!("Two collections cannot both be called {name}."));
            }
            if std::ptr::eq(self, to) && database == to_database && from == name {
                return Err(format!("This would copy {name} onto itself."));
            }
        }
        let mut copied = Copied::default();
        let mut read = 0;
        for (from, name) in &copy.names {
            let mut told = 0;
            let mut tell = |count| {
                told = count;
                progress(read + count);
            };
            match self.copy_one((database, from), to, (to_database, name), copy, confirmed, &mut tell).await {
                Ok(Some((done, indexes, expiring))) => {
                    copied.collections += 1;
                    copied.added += done.added;
                    copied.kept += done.skipped;
                    copied.indexes += indexes;
                    copied.expiring += expiring;
                }
                Ok(None) => copied.left.push(name.clone()),
                Err(error) => copied.failed.push((name.clone(), error)),
            }
            read += told;
        }
        Ok(copied)
    }

    /// Returns nothing if the one that is there was left as it is.
    async fn copy_one(
        &self,
        (from_database, from): (&str, &str),
        to: &Connection,
        (to_database, name): (&str, &str),
        copy: &Copy,
        confirmed: bool,
        progress: &mut (dyn FnMut(u64) + Send),
    ) -> Result<Option<Moved>, String> {
        let missing = || format!("There is no collection {from}.");
        let here = self.described(from_database, from).await?.ok_or_else(missing)?;
        let there = to.described(to_database, name).await?;
        let kind = |one: &Document| match one.get_str("type") {
            Ok("collection") => Ok("a collection"),
            Ok("view") => Ok("a view"),
            Ok("timeseries") => Ok("a time series"),
            // A view would become a collection.
            _ => Err("The server does not say whether this is a collection or a view."),
        };
        let what = kind(&here)?;
        if there.is_some() && copy.there == There::Skip {
            return Ok(None);
        }
        if there.is_some() && copy.there == There::Replace && to.asks_for_name() && !confirmed {
            return Err(CONFIRM_MSG.into());
        }
        if let Some(there) = &there {
            let is = kind(there)?;
            if is != what {
                return Err(format!("It is {is} there, and {what} here."));
            }
            if what == "a time series" {
                return Err("MongoDB cannot tell which measurements are there already.".into());
            }
            known(there.get_document("options").cloned().unwrap_or_default())?;
        }
        let options = known(here.get_document("options").cloned().unwrap_or_default())?;
        let target = to.client.database(to_database);
        if what == "a view" {
            let replaces = there.is_some();
            if replaces && copy.there == There::Keep {
                return Ok(None);
            }
            let mut command = doc! { if replaces { "collMod" } else { "create" }: name };
            // The order of a view cannot be changed.
            command.extend(options.into_iter().filter(|(option, _)| !replaces || option != "collation"));
            target.run_command(command).await.map_err(|e| refusal_of("create", "the view", e))?;
            return Ok(Some((Done::default(), 0, 0)));
        }
        let replaces = there.is_some() && copy.there == There::Replace;
        let (tell, mut told) = unbounded_channel();
        let work = Move {
            from: self.client.database(from_database),
            name: from.into(),
            to: target,
            into: if replaces { format!("tmp_mqlens_copy_{}", ObjectId::new()) } else { name.into() },
            replaces: replaces.then(|| name.into()),
            options: (there.is_none() || replaces).then_some(options),
            indexes: copy.indexes,
            filter: copy.filter.clone(),
            tell,
        };
        // A task of its own, which ends well also if this one is stopped.
        let work = tokio::spawn(work.run());
        while let Some(count) = told.recv().await {
            progress(count);
        }
        work.await.map_err(|e| format!("Failed to copy the collection: {e}"))?.map(Some)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The source server says what they are, and must not say more than that.
    #[test]
    fn only_options_of_a_collection_go_along() {
        let told = doc! { "create": "other", "capped": true, "size": 4096, "writeConcern": { "w": 0 }, "$db": "admin" };
        assert_eq!(known(told), Ok(doc! { "capped": true, "size": 4096 }));
        let view = doc! { "viewOn": "c", "pipeline": [], "collMod": "other", "drop": "c" };
        assert_eq!(known(view), Ok(doc! { "viewOn": "c", "pipeline": [] }));
        // A copy without this would no longer encrypt what is added to it.
        assert!(known(doc! { "encryptedFields": { "fields": [] } }).unwrap_err().contains("encrypted"));
    }
}
