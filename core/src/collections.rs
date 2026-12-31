//! Making, renaming and dropping collections, views and databases.

use crate::connect::{refusal_of, Connection};
use crate::edit::SHAPE;
use crate::monitor::number;
use crate::pipeline::Pipeline;
use crate::profiles::CONFIRM_MSG;
use crate::query_text::parse;
use futures::stream::TryStreamExt;
use mongodb::bson::{doc, Document};

/// The databases that MongoDB keeps for itself.
pub const OWN: [&str; 3] = ["admin", "config", "local"];

pub enum Kind {
    Standard,
    /// Measurements over time, stored in buckets.
    TimeSeries {
        time: String,
        /// The field that tells one source from another, or nothing.
        source: String,
        /// How far apart measurements are: seconds, minutes or hours.
        unit: &'static str,
    },
    /// Of a fixed size, so the oldest documents make room.
    Capped {
        bytes: u64,
        documents: Option<u64>,
    },
}

pub(crate) fn own(name: &str) -> String {
    format!("MongoDB keeps its own data in {name}, so MQLens leaves it alone.")
}

impl Connection {
    fn may_make(&self) -> Result<(), String> {
        self.may(SHAPE)
    }

    /// Whether a collection, or else the database, may go or go by another name.
    fn may_lose(&self, database: &str, collection: Option<&str>, confirmed: bool) -> Result<(), String> {
        self.may_make()?;
        // People do keep collections in admin.
        if OWN.contains(&database) && !(database == "admin" && collection.is_some()) {
            return Err(own(database));
        }
        if let Some(system) = collection.filter(|name| name.starts_with("system.")) {
            return Err(own(system));
        }
        if self.asks_for_name() && !confirmed {
            return Err(CONFIRM_MSG.into());
        }
        Ok(())
    }

    /// A collection or a view as the server lists it, if there is one.
    pub(crate) async fn described(&self, database: &str, name: &str) -> Result<Option<Document>, String> {
        if let Some(shared) = self.shared() {
            return shared.described(database, name).await;
        }
        let command = doc! { "listCollections": 1, "filter": { "name": name } };
        let failed = |e| refusal_of("read about", name, e);
        let mut found = self.client()?.database(database).run_cursor_command(command).await.map_err(failed)?;
        found.try_next().await.map_err(failed)
    }

    /// The server says yes to making what is there already.
    async fn is_free(&self, database: &str, name: &str) -> Result<(), String> {
        named(name)?;
        match self.collections(database).await {
            Ok(held) if held.iter().any(|held| held.name == name) => Err(format!("{database} already has {name}.")),
            _ => Ok(()),
        }
    }

    /// `order` is a collation, or nothing to compare by byte.
    pub async fn create_collection(&self, database: &str, name: &str, kind: &Kind, order: &str) -> Result<(), String> {
        self.may_make()?;
        self.is_free(database, name).await?;
        if let Some(shared) = self.shared() {
            if !matches!(kind, Kind::Standard) || !order.trim().is_empty() {
                return Err("An MQLens Server only makes standard collections, without a collation.".into());
            }
            return shared.create_collection(database, name).await;
        }
        let mut command = doc! { "create": name };
        match kind {
            Kind::Standard => {}
            Kind::TimeSeries { time, source, unit } => {
                let mut series = doc! { "timeField": time, "granularity": unit };
                if !source.is_empty() {
                    series.insert("metaField", source);
                }
                command.insert("timeseries", series);
            }
            Kind::Capped { bytes, documents } => {
                command.extend(doc! { "capped": true, "size": *bytes as i64 });
                if let Some(documents) = documents {
                    command.insert("max", *documents as i64);
                }
            }
        }
        if !order.trim().is_empty() {
            command.insert("collation", parse(order)?);
        }
        self.shape(database, command, "create", "the collection").await
    }

    pub async fn create_view(&self, database: &str, name: &str, source: &str, pipeline: &str) -> Result<(), String> {
        self.may_make()?;
        self.is_free(database, name).await?;
        if source.is_empty() {
            return Err("Type the collection it reads from.".into());
        }
        let pipeline = Pipeline::read(pipeline)?;
        if pipeline.writes().is_some() {
            return Err("A view only reads, so its pipeline cannot write.".into());
        }
        if let Some(shared) = self.shared() {
            return shared.create_view(database, name, source, pipeline.0).await;
        }
        let command = doc! { "create": name, "viewOn": source, "pipeline": pipeline.0 };
        self.shape(database, command, "create", "the view").await
    }

    pub async fn rename_collection(&self, database: &str, from: &str, to: &str, confirmed: bool) -> Result<(), String> {
        self.may_lose(database, Some(from), confirmed)?;
        named(to)?;
        if let Some(shared) = self.shared() {
            return shared.rename_collection(database, from, to).await;
        }
        self.move_to((database, from), (database, to)).await
    }

    /// Moves every collection to a database of the new name, for MongoDB has no
    /// renaming of its own. The server moves indexes and options along.
    pub async fn rename_database(&self, from: &str, to: &str, confirmed: bool) -> Result<(), String> {
        self.may_lose(from, None, confirmed)?;
        named(to)?;
        // The server would take the rest for the start of a collection's name.
        if to.contains('.') {
            return Err("A database's name cannot have a dot.".into());
        }
        if self.databases().await?.iter().any(|name| name == to) {
            return Err(format!("There is already a database called {to}."));
        }
        if OWN.contains(&to) {
            return Err(own(to));
        }
        let mut held = self.collections(from).await?;
        // The list of views and what the profiler kept.
        held.retain(|held| !["system.views", "system.profile"].contains(&held.name.as_str()));
        let stay = held.iter().filter(|held| ["view", "timeseries"].contains(&held.collection_type.as_str()));
        let stay: Vec<_> = stay.map(|held| held.name.as_str()).collect();
        if !stay.is_empty() {
            let stay = stay.join(", ");
            return Err(format!("MongoDB cannot move views and time series, and this database has {stay}."));
        }
        if let Some(shared) = self.shared() {
            return shared.rename_database(from, to).await;
        }
        held.sort_by(|a, b| a.name.cmp(&b.name));
        for (ix, one) in held.iter().enumerate() {
            let Err(error) = self.move_to((from, &one.name), (to, &one.name)).await else {
                continue;
            };
            let mut left = Vec::new();
            for moved in &held[..ix] {
                if self.move_to((to, &moved.name), (from, &moved.name)).await.is_err() {
                    left.push(moved.name.as_str());
                }
            }
            return Err(if left.is_empty() {
                error
            } else {
                format!("{error} These are in {to} now and could not be moved back: {}.", left.join(", "))
            });
        }
        // Without them the old name would stay. Nothing is lost if they do.
        for own in ["system.views", "system.profile"] {
            self.client()?.database(from).collection::<Document>(own).drop().await.ok();
        }
        Ok(())
    }

    /// Drops a collection or a view.
    pub async fn drop_collection(&self, database: &str, name: &str, confirmed: bool) -> Result<(), String> {
        self.may_lose(database, Some(name), confirmed)?;
        if let Some(shared) = self.shared() {
            return shared.drop_collection(database, name).await;
        }
        let dropped = self.client()?.database(database).collection::<Document>(name).drop().await;
        dropped.map_err(|e| refusal_of("drop", name, e))
    }

    /// Drops a GridFS bucket with all its files.
    pub async fn drop_bucket(&self, database: &str, name: &str, confirmed: bool) -> Result<(), String> {
        self.drop_collection(database, &format!("{name}.files"), confirmed).await?;
        self.drop_collection(database, &format!("{name}.chunks"), confirmed).await
    }

    pub async fn drop_database(&self, name: &str, confirmed: bool) -> Result<(), String> {
        self.may_lose(name, None, confirmed)?;
        if let Some(shared) = self.shared() {
            return shared.drop_database(name).await;
        }
        self.client()?.database(name).drop().await.map_err(|e| refusal_of("drop", name, e))
    }

    /// What a collection, or else the database, holds, in words.
    pub async fn held(&self, database: &str, collection: Option<&str>) -> Result<String, String> {
        let told = if let Some(shared) = self.shared() {
            shared.held(database, collection).await?
        } else {
            let command = match collection {
                Some(collection) => doc! { "collStats": collection },
                None => doc! { "dbStats": 1 },
            };
            let told = self.client()?.database(database).run_command(command).await;
            told.map_err(|e| refusal_of("measure", collection.unwrap_or(database), e))?
        };
        let many = |field: &str, one: &str, more: &str| match number(&told, field) {
            1. => format!("1 {one}"),
            count => format!("{count} {more}"),
        };
        Ok(match collection {
            Some(_) => {
                format!("{} and {}", many("count", "document", "documents"), many("nindexes", "index", "indexes"))
            }
            None => {
                let collections = many("collections", "collection", "collections");
                format!("{collections} with {}", many("objects", "document", "documents"))
            }
        })
    }

    async fn move_to(&self, from: (&str, &str), to: (&str, &str)) -> Result<(), String> {
        let name = |(database, collection)| format!("{database}.{collection}");
        // Never over another one.
        let command = doc! { "renameCollection": name(from), "to": name(to), "dropTarget": false };
        self.shape("admin", command, "rename", from.1).await
    }

    async fn shape(&self, database: &str, command: Document, act: &str, what: &str) -> Result<(), String> {
        let done = self.client()?.database(database).run_command(command).await;
        done.map(drop).map_err(|e| refusal_of(act, what, e))
    }
}

fn named(name: &str) -> Result<(), String> {
    if name.is_empty() {
        return Err("Type a name.".into());
    }
    Ok(())
}
