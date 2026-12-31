//! A connection that an MQLens Server opens for this app, which gets neither
//! its address nor its password.

use crate::browse::{CollectionInfo, UNKNOWN_COLLECTION_TYPE};
use crate::connect::Documents;
use crate::server::channel::client;
use crate::server::pb::mqlens::v1::capability_service_client::CapabilityServiceClient;
use crate::server::pb::mqlens::v1::data_service_client::DataServiceClient;
use crate::server::pb::mqlens::v1::ddl_service_client::DdlServiceClient;
use crate::server::pb::mqlens::v1::metadata_service_client::MetadataServiceClient;
use crate::server::pb::mqlens::v1::stats_service_client::StatsServiceClient;
use crate::server::pb::mqlens::v1::{
    AggregateRequest, CountRequest, FindBatch, FindRequest, GetCapabilitiesRequest, GetCollectionOptionsRequest,
    IndexStat, IndexStatsRequest, ListCollectionsRequest, ListDatabasesRequest, ListIndexesRequest,
    MongoVersionRequest,
};
use crate::server::session::{next_message, AccountSession, Speaking};
use futures::{StreamExt as _, TryStreamExt as _};
use mongodb::bson::{doc, Bson, Document, RawDocument, RawDocumentBuf};
use std::sync::Arc;
use tonic::Streaming;

/// The MQLens API versions both apps speak. 2 is the first with documents
/// as raw BSON, which every document read needs; 4 adds change streams; 5 bulk
/// inserts, index specs and collection options, for copies; 8 dumps and
/// restores the server runs, each deleted once done with; 9 changes a TTL
/// index's expiry.
pub const API_VERSIONS: (u32, u32) = (2, 14);

/// The version to speak with a server that serves `server_min` to
/// `server_max`: the highest both serve, or why there is none.
pub fn negotiate(server_min: u32, server_max: u32) -> Result<u32, String> {
    let (min, max) = API_VERSIONS;
    let version = server_max.min(max);
    if version >= min && version >= server_min {
        return Ok(version);
    }
    let speaks = format!("This MQLens Server speaks API versions {server_min} to {server_max}");
    if server_max < min {
        Err(format!("{speaks}, and this app needs {min} or later. Update MQLens Server."))
    } else {
        Err(format!("{speaks}, and this app speaks up to {max}. Update this app."))
    }
}

/// Reads through the server. What it refuses, it says in words already.
pub(crate) struct Shared {
    id: String,
    speaking: Speaking,
}

/// Calls one method of the server with a request for this connection.
macro_rules! ask {
    ($self:ident, $service:ident.$method:ident, $request:ident { $($field:ident: $value:expr),* $(,)? }) => {
        $self
            .speaking
            .call($request { connection_id: $self.id.clone(), $($field: $value),* }, |channel, request| async move {
                client!($service, channel).$method(request).await
            })
            .await
    };
}

impl Shared {
    /// Agrees on a version, and has the server reach the deployment.
    pub(crate) async fn open(session: Arc<AccountSession>, id: String) -> Result<Self, String> {
        let request = GetCapabilitiesRequest { connection_ids: vec![id.clone()] };
        let able = session.call(request, |channel, request| async move {
            client!(CapabilityServiceClient, channel).get_capabilities(request).await
        });
        let able = able.await?;
        // Nothing is allowed on one it does not share, whether or not it exists.
        if !able.connections.iter().any(|one| one.connection_id == id && !one.op_classes.is_empty()) {
            return Err("This connection is no longer shared with you.".into());
        }
        let version = negotiate(able.min_api_version, able.max_api_version)?;
        let this = Self { id, speaking: Speaking::new(session, version) };
        ask!(this, MetadataServiceClient.mongo_version, MongoVersionRequest {})?;
        Ok(this)
    }

    pub(crate) async fn databases(&self) -> Result<Vec<String>, String> {
        Ok(ask!(self, MetadataServiceClient.list_databases, ListDatabasesRequest {})?.databases)
    }

    pub(crate) async fn collections(&self, database: &str) -> Result<Vec<CollectionInfo>, String> {
        let request =
            ask!(self, MetadataServiceClient.list_collections, ListCollectionsRequest { database: database.into() });
        let named = request?.collections.into_iter().map(|found| CollectionInfo {
            name: found.name,
            // It says nothing when it could not tell.
            collection_type: match found.r#type.as_str() {
                "" => UNKNOWN_COLLECTION_TYPE.into(),
                _ => found.r#type,
            },
        });
        Ok(named.collect())
    }

    /// The indexes as the server has them.
    pub(crate) async fn indexes(&self, database: &str, collection: &str) -> Result<Vec<Document>, String> {
        let listed = ask!(
            self,
            MetadataServiceClient.list_indexes,
            ListIndexesRequest { database: database.into(), collection: collection.into() }
        );
        let whole = |index: crate::server::pb::mqlens::v1::IndexInfo| {
            if !index.spec_bson.is_empty() {
                return stored(&index.spec_bson);
            }
            // Before API version 5 it tells no more than this.
            let keys: serde_json::Value = serde_json::from_str(&index.keys_json).map_err(|e| e.to_string())?;
            let keys = Bson::try_from(keys).map_err(|e| e.to_string())?;
            Ok(doc! { "key": keys, "name": index.name, "unique": index.unique, "sparse": index.sparse })
        };
        listed?.indexes.into_iter().map(whole).collect()
    }

    pub(crate) async fn index_stats(&self, database: &str, collection: &str) -> Result<Vec<IndexStat>, String> {
        let request = ask!(
            self,
            StatsServiceClient.index_stats,
            IndexStatsRequest { database: database.into(), collection: collection.into() }
        );
        Ok(request?.indexes)
    }

    /// What a collection was made with, its rules among it.
    pub(crate) async fn options(&self, database: &str, collection: &str) -> Result<Document, String> {
        let told = ask!(
            self,
            DdlServiceClient.get_collection_options,
            GetCollectionOptionsRequest { database: database.into(), collection: collection.into() }
        )?;
        if !told.options_bson.is_empty() {
            return stored(&told.options_bson);
        }
        // From an older server, and none has no rules either.
        let rules: serde_json::Value = serde_json::from_str(&told.validator).map_err(|e| e.to_string())?;
        let mut options = doc! { "validator": Bson::try_from(rules).map_err(|e| e.to_string())? };
        for (name, value) in [("validationLevel", told.validation_level), ("validationAction", told.validation_action)]
        {
            if !value.is_empty() {
                options.insert(name, value);
            }
        }
        Ok(options)
    }

    pub(crate) async fn count(
        &self,
        database: &str,
        collection: &str,
        filter: &Document,
        estimate: bool,
    ) -> Result<u64, String> {
        let request = ask!(
            self,
            DataServiceClient.count,
            CountRequest {
                database: database.into(),
                collection: collection.into(),
                filter_json: wire(filter.clone().into())?,
                estimate_if_unfiltered: estimate,
            }
        );
        u64::try_from(request?.count).map_err(|_| "The MQLens Server told a count below zero.".into())
    }

    /// Without a `most`, all of them.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn find(
        &self,
        database: &str,
        collection: &str,
        filter: &Document,
        sort: &Document,
        fields: &Document,
        skip: u64,
        most: Option<u64>,
    ) -> Result<Documents, String> {
        let whole = |count| i64::try_from(count).unwrap_or(i64::MAX);
        // The server fails to find in the order of several fields, for it reads
        // them into a map, but it keeps the order within a pipeline.
        if sort.len() > 1 {
            let mut stages =
                vec![doc! { "$match": filter.clone() }, doc! { "$sort": sort.clone() }, doc! { "$skip": whole(skip) }];
            stages.extend(most.map(|most| doc! { "$limit": whole(most) }));
            if !fields.is_empty() {
                stages.push(doc! { "$project": fields.clone() });
            }
            return self.aggregate(database, collection, stages).await;
        }
        let request = FindRequest {
            connection_id: self.id.clone(),
            database: database.into(),
            collection: collection.into(),
            filter_json: wire(filter.clone().into())?,
            sort_json: wire(sort.clone().into())?,
            projection_json: wire(fields.clone().into())?,
            skip: whole(skip),
            limit: most.map_or(0, whole),
            raw_bson: true,
        };
        let found = self.speaking.open_stream(request, |channel, request| async move {
            client!(DataServiceClient, channel).find(request).await
        });
        Ok(documents(found.await?))
    }

    pub(crate) async fn aggregate(
        &self,
        database: &str,
        collection: &str,
        stages: Vec<Document>,
    ) -> Result<Documents, String> {
        let request = AggregateRequest {
            connection_id: self.id.clone(),
            database: database.into(),
            collection: collection.into(),
            pipeline_json: wire(stages.into())?,
            raw_bson: true,
        };
        let found = self.speaking.open_stream(request, |channel, request| async move {
            client!(DataServiceClient, channel).aggregate(request).await
        });
        Ok(documents(found.await?))
    }
}

fn documents(found: Streaming<FindBatch>) -> Documents {
    let batches = futures::stream::try_unfold(found, |mut found| async move {
        Ok::<_, String>(next_message(&mut found).await?.map(|batch| (batch, found)))
    });
    let documents = batches
        .map_ok(|batch: FindBatch| futures::stream::iter(batch.documents_bson.into_iter().map(|bytes| stored(&bytes))));
    documents.try_flatten().boxed()
}

/// Read as a raw document, as in `connect::first_of`.
fn stored(bytes: &[u8]) -> Result<Document, String> {
    let raw = RawDocument::from_bytes(bytes).and_then(Document::try_from);
    raw.map_err(|e| format!("The MQLens Server sent something that is not a document: {e}"))
}

/// As the Extended JSON that a server takes, unless it would read something
/// else from it: `{ "$numberLong": "7" }` stored as a document becomes 7.
fn wire(value: Bson) -> Result<String, String> {
    let text = value.clone().into_canonical_extjson().to_string();
    let bytes = |value: Bson| RawDocumentBuf::from_document(&doc! { "": value }).ok();
    let read = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|read| Bson::try_from(read).ok());
    match read.and_then(bytes) {
        Some(read) if Some(&read) == bytes(value).as_ref() => Ok(text),
        _ => Err("This has a field named like a type, such as $numberLong, and an MQLens Server would read it as one."
            .into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // The highest version both sides serve wins; with none in common, the
    // message names which side to update. A server from before versioning
    // reports 0 to 0.
    #[test]
    fn the_highest_shared_api_version_is_spoken() {
        let (min, max) = API_VERSIONS;
        assert_eq!(negotiate(1, max), Ok(max));
        assert_eq!(negotiate(min, max + 5), Ok(max));
        for (server_min, server_max) in [(1, min - 1), (0, 0)] {
            let err = negotiate(server_min, server_max).unwrap_err();
            assert!(err.contains("Update MQLens Server"), "{err}");
        }
        let err = negotiate(max + 1, max + 3).unwrap_err();
        assert!(err.contains("Update this app"), "{err}");
    }
}
