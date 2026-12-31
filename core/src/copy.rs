//! Copying collections to another database, on this server or another one.

use crate::collections::own;
use crate::connect::Connection;
use crate::edit::{SHAPE, WRITE};
use crate::files::Progress;
use crate::import::{add, Done, Existing, BATCH, BATCH_BYTES};
use crate::indexes::is_set;
use crate::place::Place;
use crate::profiles::CONFIRM_MSG;
use futures::stream::TryStreamExt;
use mongodb::bson::{oid::ObjectId, Document};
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
    from: Place,
    name: String,
    to: Place,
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
            self.to.drop_collection(&self.into).await.ok();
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
        let mut rules = Document::new();
        if let Some(options) = &self.options {
            let mut others = Document::new();
            for (name, value) in options {
                // Documents may be older than the rules, so these come last.
                let rule = ["validator", "validationLevel", "validationAction"].contains(&name.as_str());
                if rule { &mut rules } else { &mut others }.insert(name, value);
            }
            self.to.create(&self.into, others).await?;
        }
        let mut done = Done::default();
        let mut found = self.from.read(&self.name, &self.filter).await?;
        let (mut batch, mut bytes, mut read) = (Vec::new(), 0, 0);
        loop {
            let next = found.try_next().await?;
            let ends = next.is_none();
            if let Some(document) = next {
                bytes += document.as_bytes().len();
                batch.push(document);
            }
            if !batch.is_empty() && (ends || batch.len() == BATCH || bytes >= BATCH_BYTES) {
                add(&self.to, &self.into, &batch, Existing::Skip, &mut done).await?;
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
        if !rules.is_empty() {
            self.to.set_rules(&self.into, rules).await?;
        }
        self.stopped()?;
        if let Some(name) = &self.replaces {
            self.to.swap(&self.into, name).await?;
        }
        Ok((done, made, expiring))
    }

    async fn copy_indexes(&self) -> Result<(u64, u64), String> {
        let (mut made, mut expiring) = (0, 0);
        for mut spec in self.from.indexes(&self.name).await? {
            // Comes with the collection.
            if spec.get_str("name") == Ok("_id_") || is_set(&spec, "clustered") {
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
            made += u64::from(self.to.create_index(&self.into, spec).await?);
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
        to.may(WRITE)?;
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
        let target = to.place(to_database)?;
        if there.is_none() || copy.indexes || copy.there == There::Replace {
            let adds = there.is_some() && copy.there == There::Keep;
            let hint = if adds { " Copy it without its indexes." } else { "" };
            to.may(SHAPE).map_err(|why| format!("{why}{hint}"))?;
        }
        if what == "a view" {
            let replaces = there.is_some();
            if replaces && copy.there == There::Keep {
                return Ok(None);
            }
            if replaces {
                // The order of a view cannot be changed.
                let options = options.into_iter().filter(|(option, _)| option != "collation");
                target.change_view(name, options.collect()).await?;
            } else {
                target.create(name, options).await?;
            }
            return Ok(Some((Done::default(), 0, 0)));
        }
        let replaces = there.is_some() && copy.there == There::Replace;
        let (tell, mut told) = unbounded_channel();
        let work = Move {
            from: self.place(from_database)?,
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
    use mongodb::bson::doc;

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
