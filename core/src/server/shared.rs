//! A connection that an MQLens Server opens for this app, which gets neither
//! its address nor its password.

use crate::browse::{CollectionInfo, UNKNOWN_COLLECTION_TYPE};
use crate::connect::Documents;
use crate::files::{on_disk, Parts, Progress, PART};
use crate::place::{Raws, Refused};
use crate::server::channel::client;
use crate::server::pb::mqlens::v1::capability_service_client::CapabilityServiceClient;
use crate::server::pb::mqlens::v1::change_stream_service_client::ChangeStreamServiceClient;
use crate::server::pb::mqlens::v1::data_service_client::DataServiceClient;
use crate::server::pb::mqlens::v1::ddl_service_client::DdlServiceClient;
use crate::server::pb::mqlens::v1::deployment_user_service_client::DeploymentUserServiceClient;
use crate::server::pb::mqlens::v1::grid_fs_service_client::GridFsServiceClient;
use crate::server::pb::mqlens::v1::metadata_service_client::MetadataServiceClient;
use crate::server::pb::mqlens::v1::monitoring_service_client::MonitoringServiceClient;
use crate::server::pb::mqlens::v1::stats_service_client::StatsServiceClient;
use crate::server::pb::mqlens::v1::write_service_client::WriteServiceClient;
use crate::server::pb::mqlens::v1::{
    AggregateRequest, CollStatsRequest, CountRequest, CreateCollectionRequest, CreateDeploymentUserRequest,
    CreateIndexRequest, CreateViewRequest, CurrentOpsRequest, DbStatsRequest, DeleteDocumentRequest, DeleteFileRequest,
    DeleteManyRequest, DownloadFileRequest, DropCollectionRequest, DropDatabaseRequest, DropDeploymentUserRequest,
    DropIndexRequest, FindBatch, FindRequest, GetCapabilitiesRequest, GetCollectionOptionsRequest,
    GetProfilingStatusRequest, IndexStat, IndexStatsRequest, InsertManyRequest, KillOpRequest, ListCollectionsRequest,
    ListDatabasesRequest, ListDeploymentRolesRequest, ListDeploymentUsersRequest, ListFilesRequest, ListIndexesRequest,
    MongoVersionRequest, ReadProfileRequest, RenameCollectionRequest, RenameDatabaseDetailedRequest,
    ReplSetStatusRequest, RoleSpec, ServerStatusRequest, SetProfilingLevelRequest, SetValidatorRequest,
    UpdateDeploymentUserRequest, UpdateDocumentRequest, UpdateManyRequest, UploadChunk, WatchRequest, WatchResponse,
    WriteResult,
};
use crate::server::session::{next_message, AccountSession, Speaking, STREAM_IDLE_TIMEOUT};
use crate::users::RoleName;
use futures::{StreamExt as _, TryStreamExt as _};
use mongodb::bson::{doc, oid::ObjectId, Bson, DateTime, Document, RawDocument, RawDocumentBuf};
use std::future::Future;
use std::path::{Path, PathBuf};
use std::sync::Arc;
use tokio::io::AsyncReadExt as _;
use tokio::sync::mpsc;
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

/// How many bytes of documents go to a server at once, unless one is larger.
const MAX_SENT: usize = 4 << 20;

/// Works through the server. What it refuses, it says in words already.
pub(crate) struct Shared {
    pub(super) id: String,
    /// What the user's role allows, as read, write, ddl and admin.
    allows: Vec<String>,
    pub(super) speaking: Speaking,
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
        let version = negotiate(able.min_api_version, able.max_api_version);
        let mut shared = able.connections.into_iter();
        let shared = shared.find(|one| one.connection_id == id && !one.op_classes.is_empty());
        let allows = shared.ok_or("This connection is no longer shared with you.")?.op_classes;
        let this = Self { id, allows, speaking: Speaking::new(session, version?) };
        ask!(this, MetadataServiceClient.mongo_version, MongoVersionRequest {})?;
        Ok(this)
    }

    pub(crate) fn allows(&self, act: &str) -> bool {
        self.allows.iter().any(|class| class == act)
    }

    pub(super) fn needs(&self, version: u32, what: &str) -> Result<(), String> {
        if self.speaking.version() >= version {
            return Ok(());
        }
        Err(format!("This MQLens Server is too old for {what}. Update MQLens Server."))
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
        counted(request?.count)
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
        Ok(documents(self.find_raw(database, collection, filter, sort, fields, skip, most).await?))
    }

    /// As `find`, in the order of one field at most.
    #[allow(clippy::too_many_arguments)]
    pub(crate) async fn find_raw(
        &self,
        database: &str,
        collection: &str,
        filter: &Document,
        sort: &Document,
        fields: &Document,
        skip: u64,
        most: Option<u64>,
    ) -> Result<Raws, String> {
        let whole = |count| i64::try_from(count).unwrap_or(i64::MAX);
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
        Ok(raws(found.await?))
    }

    pub(crate) async fn find_one(
        &self,
        database: &str,
        collection: &str,
        filter: &Document,
    ) -> Result<Option<Document>, String> {
        let all = Document::new();
        self.find(database, collection, filter, &all, &all, 0, Some(1)).await?.try_next().await
    }

    /// Adds `document` and tells its `_id`. As one of many, for the server
    /// stores those as they are, and loses the order of the fields of one.
    pub(crate) async fn insert(
        &self,
        database: &str,
        collection: &str,
        mut document: Document,
    ) -> Result<Bson, String> {
        let id = document.entry("_id".into()).or_insert_with(|| ObjectId::new().into()).clone();
        // First, as a driver has it.
        let mut whole = doc! { "_id": id.clone() };
        whole.extend(document);
        let whole = RawDocumentBuf::from_document(&whole).map_err(|e| e.to_string())?;
        let (_, refused) = self.add(database, collection, &[whole], true).await?;
        match refused.first() {
            Some(refused) => Err(format!("The server refused this: {}", refused.message)),
            None => Ok(id),
        }
    }

    /// Tells how many were added, and which were not. The server goes on after
    /// one it refuses, so if this `stops` there, that is from the next request.
    pub(crate) async fn add(
        &self,
        database: &str,
        collection: &str,
        documents: &[RawDocumentBuf],
        stops: bool,
    ) -> Result<(u64, Vec<Refused>), String> {
        self.needs(5, "adding documents")?;
        let (mut added, mut refused, mut start) = (0, Vec::new(), 0);
        while start < documents.len() && !(stops && !refused.is_empty()) {
            let mut bytes = 0;
            let fits = documents[start..].iter().take_while(|document| {
                bytes += document.as_bytes().len();
                bytes <= MAX_SENT
            });
            let end = start + fits.count().max(1);
            let sent = documents[start..end].iter().map(|document| document.as_bytes().to_vec().into()).collect();
            let done = ask!(
                self,
                WriteServiceClient.insert_many,
                InsertManyRequest { database: database.into(), collection: collection.into(), documents_bson: sent }
            )?;
            added += counted(done.inserted_count)?;
            for one in done.refused {
                let index = usize::try_from(one.index).ok().map(|index| start + index).filter(|index| *index < end);
                let index = index.ok_or("The MQLens Server refused a document that it was not sent.")?;
                refused.push(Refused { index, code: one.code, message: one.message });
            }
            start = end;
        }
        Ok((added, refused))
    }

    /// A collection or a view as MongoDB lists it, if there is one.
    pub(crate) async fn described(&self, database: &str, name: &str) -> Result<Option<Document>, String> {
        self.needs(5, "copying collections")?;
        let held = self.collections(database).await?;
        let Some(held) = held.into_iter().find(|held| held.name == name) else { return Ok(None) };
        let options = self.options(database, name).await?;
        Ok(Some(doc! { "name": held.name, "type": held.collection_type, "options": options }))
    }

    /// Changes one document, and tells how many it found.
    pub(crate) async fn update(
        &self,
        database: &str,
        collection: &str,
        filter: &Document,
        update: &Document,
    ) -> Result<u64, String> {
        counted(self.update_one(database, collection, filter, update).await?.matched_count)
    }

    pub(crate) async fn update_one(
        &self,
        database: &str,
        collection: &str,
        filter: &Document,
        update: &Document,
    ) -> Result<WriteResult, String> {
        ask!(
            self,
            WriteServiceClient.update_document,
            UpdateDocumentRequest {
                database: database.into(),
                collection: collection.into(),
                filter_json: wire(filter.clone().into())?,
                update_json: wire(update.clone().into())?,
            }
        )
    }

    /// Tells how many documents are different now.
    pub(crate) async fn update_many(
        &self,
        database: &str,
        collection: &str,
        filter: &Document,
        update: &Document,
    ) -> Result<u64, String> {
        let request = UpdateManyRequest {
            connection_id: self.id.clone(),
            database: database.into(),
            collection: collection.into(),
            filter_json: wire(filter.clone().into())?,
            update_json: wire(update.clone().into())?,
        };
        let done = self.speaking.call_unbounded(request, |channel, request| async move {
            client!(WriteServiceClient, channel).update_many(request).await
        });
        counted(done.await?.modified_count)
    }

    pub(crate) async fn delete(&self, database: &str, collection: &str, filter: &Document) -> Result<u64, String> {
        counted(self.delete_one(database, collection, filter).await?.deleted_count)
    }

    pub(crate) async fn delete_one(
        &self,
        database: &str,
        collection: &str,
        filter: &Document,
    ) -> Result<WriteResult, String> {
        ask!(
            self,
            WriteServiceClient.delete_document,
            DeleteDocumentRequest {
                database: database.into(),
                collection: collection.into(),
                filter_json: wire(filter.clone().into())?,
            }
        )
    }

    /// Whether a write tells what it wrote over.
    pub(crate) fn tells_before(&self) -> Result<(), String> {
        self.needs(14, "taking differences over")
    }

    pub(crate) async fn delete_many(&self, database: &str, collection: &str, filter: &Document) -> Result<u64, String> {
        let request = DeleteManyRequest {
            connection_id: self.id.clone(),
            database: database.into(),
            collection: collection.into(),
            filter_json: wire(filter.clone().into())?,
        };
        let done = self.speaking.call_unbounded(request, |channel, request| async move {
            client!(WriteServiceClient, channel).delete_many(request).await
        });
        counted(done.await?.deleted_count)
    }

    pub(crate) async fn create_collection(&self, database: &str, name: &str) -> Result<(), String> {
        ask!(
            self,
            DdlServiceClient.create_collection,
            CreateCollectionRequest { database: database.into(), collection: name.into() }
        )
        .map(drop)
    }

    pub(crate) async fn create_view(
        &self,
        database: &str,
        name: &str,
        source: &str,
        stages: Vec<Document>,
    ) -> Result<(), String> {
        let pipeline_json = wire(stages.into())?;
        ask!(
            self,
            DdlServiceClient.create_view,
            CreateViewRequest {
                database: database.into(),
                view: name.into(),
                view_on: source.into(),
                pipeline_json: pipeline_json,
            }
        )
        .map(drop)
    }

    pub(crate) async fn rename_collection(&self, database: &str, from: &str, to: &str) -> Result<(), String> {
        ask!(
            self,
            DdlServiceClient.rename_collection,
            RenameCollectionRequest { database: database.into(), collection: from.into(), new_name: to.into() }
        )
        .map(drop)
    }

    pub(crate) async fn drop_collection(&self, database: &str, name: &str) -> Result<(), String> {
        ask!(
            self,
            DdlServiceClient.drop_collection,
            DropCollectionRequest { database: database.into(), collection: name.into() }
        )
        .map(drop)
    }

    pub(crate) async fn drop_database(&self, name: &str) -> Result<(), String> {
        ask!(self, DdlServiceClient.drop_database, DropDatabaseRequest { database: name.into() }).map(drop)
    }

    /// The server copies all of it, compares, and only then drops the first.
    pub(crate) async fn rename_database(&self, from: &str, to: &str) -> Result<(), String> {
        let request = RenameDatabaseDetailedRequest {
            connection_id: self.id.clone(),
            database: from.into(),
            new_name: to.into(),
            drop_source: true,
        };
        let done = self.speaking.call_unbounded(request, |channel, request| async move {
            client!(DdlServiceClient, channel).rename_database_detailed(request).await
        });
        done.await.map(drop)
    }

    /// The fields of `collStats`, or else `dbStats`, that tell what is held.
    pub(crate) async fn held(&self, database: &str, collection: Option<&str>) -> Result<Document, String> {
        if let Some(collection) = collection {
            let told = ask!(
                self,
                StatsServiceClient.coll_stats,
                CollStatsRequest { database: database.into(), collection: collection.into() }
            )?;
            return Ok(doc! { "count": told.count, "nindexes": told.nindexes });
        }
        let told = ask!(self, StatsServiceClient.db_stats, DbStatsRequest { database: database.into() })?;
        Ok(doc! { "collections": told.collections, "objects": told.objects })
    }

    pub(crate) async fn create_index(&self, database: &str, collection: &str, spec: &Document) -> Result<(), String> {
        self.needs(5, "making indexes")?;
        let request = CreateIndexRequest {
            connection_id: self.id.clone(),
            database: database.into(),
            collection: collection.into(),
            spec_bson: RawDocumentBuf::from_document(spec).map_err(|e| e.to_string())?.into_bytes().into(),
            ..Default::default()
        };
        // It takes as long as the collection is large.
        let done = self.speaking.call_unbounded(request, |channel, request| async move {
            client!(MetadataServiceClient, channel).create_index(request).await
        });
        done.await.map(drop)
    }

    pub(crate) async fn drop_index(&self, database: &str, collection: &str, name: &str) -> Result<(), String> {
        ask!(
            self,
            MetadataServiceClient.drop_index,
            DropIndexRequest { database: database.into(), collection: collection.into(), name: name.into() }
        )
        .map(drop)
    }

    pub(crate) async fn set_rules(
        &self,
        database: &str,
        collection: &str,
        validator: Document,
        level: &str,
        action: &str,
    ) -> Result<(), String> {
        let validator = wire(validator.into())?;
        ask!(
            self,
            DdlServiceClient.set_validator,
            SetValidatorRequest {
                database: database.into(),
                collection: collection.into(),
                validator: validator,
                validation_level: level.into(),
                validation_action: action.into(),
            }
        )
        .map(drop)
    }

    pub(crate) async fn aggregate(
        &self,
        database: &str,
        collection: &str,
        stages: Vec<Document>,
    ) -> Result<Documents, String> {
        Ok(documents(self.aggregate_raw(database, collection, stages).await?))
    }

    pub(crate) async fn aggregate_raw(
        &self,
        database: &str,
        collection: &str,
        stages: Vec<Document>,
    ) -> Result<Raws, String> {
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
        Ok(raws(found.await?))
    }

    /// What is stored about each file of a bucket.
    pub(crate) async fn files(&self, database: &str, bucket: &str) -> Result<Vec<Document>, String> {
        let found = ask!(
            self,
            GridFsServiceClient.list_files,
            ListFilesRequest { database: database.into(), bucket: bucket.into(), raw_bson: true }
        )?;
        found.files_bson.iter().map(|bytes| stored(bytes)).collect()
    }

    pub(crate) async fn download(&self, database: &str, bucket: &str, file: &Bson) -> Result<Parts, String> {
        let request = DownloadFileRequest {
            connection_id: self.id.clone(),
            database: database.into(),
            bucket: bucket.into(),
            file_id_ejson: wire(doc! { "_id": file }.into())?,
        };
        let sent = self.speaking.open_stream(request, |channel, request| async move {
            client!(GridFsServiceClient, channel).download_file(request).await
        });
        let parts = futures::stream::try_unfold(sent.await?, |mut sent| async move {
            Ok(next_message(&mut sent).await?.map(|part| (part.data.to_vec(), sent)))
        });
        Ok(parts.boxed())
    }

    pub(crate) async fn delete_file(&self, database: &str, bucket: &str, file: &Bson) -> Result<(), String> {
        let file = wire(doc! { "_id": file }.into())?;
        ask!(
            self,
            GridFsServiceClient.delete_file,
            DeleteFileRequest { database: database.into(), bucket: bucket.into(), file_id_ejson: file }
        )
        .map(drop)
    }

    /// Stores the file at `path`. Dropping this breaks it off, and the server
    /// takes back what it got.
    pub(crate) async fn upload(
        &self,
        (database, bucket): (&str, &str),
        path: &Path,
        name: &str,
        kind: &str,
        metadata: Document,
        progress: Progress<'_>,
    ) -> Result<(), String> {
        let (tell, told) = mpsc::unbounded_channel();
        let metadata = if metadata.is_empty() { String::new() } else { wire(metadata.into())? };
        let first = UploadChunk {
            connection_id: self.id.clone(),
            database: database.into(),
            bucket: bucket.into(),
            filename: name.into(),
            content_type: kind.into(),
            metadata_json: metadata,
            ..Default::default()
        };
        let source = Source { first, path: path.into(), tell };
        let call = self.speaking.call_unbounded(source, |channel, request| async move {
            client!(GridFsServiceClient, channel).upload_file(request.map(chunks)).await
        });
        attended(call, told, progress).await.map(drop)
    }

    /// Follows changes after `from`, or else from now on. The server first
    /// tells where that is.
    pub(crate) async fn watch(
        &self,
        database: Option<&str>,
        collection: Option<&str>,
        kinds: &[&str],
        from: Option<Document>,
    ) -> Result<Streaming<WatchResponse>, String> {
        self.needs(4, "live changes")?;
        let from = from.map(|from| RawDocumentBuf::from_document(&from)).transpose().map_err(|e| e.to_string())?;
        let request = WatchRequest {
            connection_id: self.id.clone(),
            database: database.unwrap_or_default().into(),
            collection: collection.unwrap_or_default().into(),
            operation_types: kinds.iter().map(|kind| kind.to_string()).collect(),
            resume_after: from.map(RawDocumentBuf::into_bytes).unwrap_or_default().into(),
        };
        let sent = self.speaking.open_stream(request, |channel, request| async move {
            client!(ChangeStreamServiceClient, channel).watch(request).await
        });
        sent.await
    }

    /// As `serverStatus` has it, but without how many connections are active.
    pub(crate) async fn status(&self) -> Result<Document, String> {
        let told = ask!(self, MonitoringServiceClient.server_status, ServerStatusRequest {})?;
        let (connections, counts) = (told.connections.unwrap_or_default(), told.opcounters.unwrap_or_default());
        let network = told.network.unwrap_or_default();
        let mut status = doc! {
            "version": told.version,
            "uptime": told.uptime_seconds,
            // It tells whole seconds, too coarse to count by.
            "uptimeMillis": DateTime::now().timestamp_millis(),
            "connections": { "current": connections.current, "available": connections.available },
            "opcounters": {
                "insert": counts.insert,
                "query": counts.query,
                "update": counts.update,
                "delete": counts.delete,
                "getmore": counts.getmore,
                "command": counts.command,
            },
            "network": { "bytesIn": network.bytes_in, "bytesOut": network.bytes_out },
        };
        if let Some(cache) = told.cache {
            let cache = doc! {
                "bytes currently in the cache": cache.bytes_in_cache,
                "maximum bytes configured": cache.max_bytes,
            };
            status.insert("wiredTiger", doc! { "cache": cache });
        }
        if let Some(set) = told.repl_set {
            status.insert("repl", doc! { "setName": set });
        }
        Ok(status)
    }

    /// What kind of cluster it is, and a replica set as `replSetGetStatus` has
    /// it.
    pub(crate) async fn cluster(&self) -> Result<(String, Document), String> {
        let told = ask!(self, MonitoringServiceClient.repl_set_status, ReplSetStatusRequest {})?;
        let members = told.members.into_iter().map(|member| {
            let mut read = doc! {
                "name": member.name,
                "stateStr": member.state_str,
                "health": member.health,
                "uptime": member.uptime_secs,
                "syncSourceHost": member.sync_source,
            };
            if member.optime_date_ms > 0 {
                read.insert("optimeDate", DateTime::from_millis(member.optime_date_ms));
            }
            if let Some(ping) = member.ping_ms {
                read.insert("pingMs", ping);
            }
            read
        });
        let status = doc! { "set": told.set, "members": members.collect::<Vec<_>>() };
        Ok((told.cluster_type, status))
    }

    /// As `$currentOp` has them.
    pub(crate) async fn operations(&self) -> Result<Vec<Document>, String> {
        let told = ask!(self, MonitoringServiceClient.current_ops, CurrentOpsRequest {})?;
        let operations = told.ops.into_iter().map(|told| {
            let operation = doc! {
                "opid": told.opid,
                "op": told.op,
                "ns": told.ns,
                "secs_running": told.secs_running,
                "client": told.client,
            };
            with_command(operation, told.command)
        });
        Ok(operations.collect())
    }

    pub(crate) async fn stop_operation(&self, id: &str) -> Result<(), String> {
        ask!(self, MonitoringServiceClient.kill_op, KillOpRequest { opid: id.into() }).map(drop)
    }

    /// The level and how slow is slow.
    pub(crate) async fn profiling(&self, database: &str) -> Result<(i64, i64), String> {
        let told = ask!(
            self,
            MonitoringServiceClient.get_profiling_status,
            GetProfilingStatusRequest { database: database.into() }
        )?;
        Ok((told.level, told.slow_ms))
    }

    pub(crate) async fn set_profiling(&self, database: &str, level: i32, slow: i64) -> Result<(), String> {
        let slow = i32::try_from(slow).map_err(|_| "This is too long.")?;
        ask!(
            self,
            MonitoringServiceClient.set_profiling_level,
            SetProfilingLevelRequest { database: database.into(), level: level, slow_ms: slow }
        )
        .map(drop)
    }

    /// As `system.profile` has them, the newest first. No server gives more.
    pub(crate) async fn profiled(&self, database: &str) -> Result<Vec<Document>, String> {
        let told = ask!(
            self,
            MonitoringServiceClient.read_profile,
            ReadProfileRequest { database: database.into(), limit: 500 }
        )?;
        let kept = told.entries.into_iter().map(|told| {
            let kept = doc! {
                "op": told.op,
                "ns": told.ns,
                "millis": told.millis,
                "ts": DateTime::from_millis(told.ts_ms),
                "planSummary": told.plan_summary,
            };
            with_command(kept, told.command)
        });
        Ok(kept.collect())
    }

    /// Everyone who may sign in to the deployment, as `usersInfo` has them.
    pub(crate) async fn users(&self) -> Result<Vec<Document>, String> {
        let told =
            ask!(self, DeploymentUserServiceClient.list_users, ListDeploymentUsersRequest { database: String::new() })?;
        let users = told.users.into_iter().map(|user| {
            let roles = user.roles.into_iter().map(|role| doc! { "role": role.role, "db": role.db });
            let roles: Vec<_> = roles.collect();
            doc! { "user": user.user, "db": user.db, "roles": roles, "mechanisms": user.mechanisms }
        });
        Ok(users.collect())
    }

    /// As `rolesInfo` has them, but without what they may do.
    pub(crate) async fn roles(&self, database: &str) -> Result<Vec<Document>, String> {
        let told = ask!(
            self,
            DeploymentUserServiceClient.list_roles,
            ListDeploymentRolesRequest { database: database.into() }
        )?;
        let roles = told.roles.into_iter();
        Ok(roles.map(|role| doc! { "role": role.role, "db": role.db, "isBuiltin": role.is_builtin }).collect())
    }

    pub(crate) async fn create_user(
        &self,
        database: &str,
        name: &str,
        password: &str,
        roles: &[RoleName],
    ) -> Result<(), String> {
        ask!(
            self,
            DeploymentUserServiceClient.create_user,
            CreateDeploymentUserRequest {
                database: database.into(),
                username: name.into(),
                password: password.into(),
                roles: specs(roles),
            }
        )
        .map(drop)
    }

    /// Leaves the password alone if it is empty, and the roles if there are
    /// none given.
    pub(crate) async fn change_user(
        &self,
        database: &str,
        name: &str,
        password: &str,
        roles: Option<&[RoleName]>,
    ) -> Result<(), String> {
        ask!(
            self,
            DeploymentUserServiceClient.update_user,
            UpdateDeploymentUserRequest {
                database: database.into(),
                username: name.into(),
                password: Some(password.to_string()).filter(|password| !password.is_empty()),
                replace_roles: roles.is_some(),
                roles: specs(roles.unwrap_or_default()),
            }
        )
        .map(drop)
    }

    pub(crate) async fn drop_user(&self, database: &str, name: &str) -> Result<(), String> {
        ask!(
            self,
            DeploymentUserServiceClient.drop_user,
            DropDeploymentUserRequest { database: database.into(), username: name.into() }
        )
        .map(drop)
    }
}

const STALLED: &str = "The MQLens Server stopped answering while it got the file.";

/// All that is needed to send a file, also a second time.
#[derive(Clone)]
struct Source {
    first: UploadChunk,
    path: PathBuf,
    tell: Tell,
}

/// Is told how many bytes of a file are sent, or why there are no more.
pub(super) type Tell = mpsc::UnboundedSender<Result<u64, String>>;

/// Waits for a call that sends files: as long as it takes, but not without a
/// sign of life.
pub(super) async fn attended<T>(
    call: impl Future<Output = Result<T, String>>,
    mut told: mpsc::UnboundedReceiver<Result<u64, String>>,
    progress: Progress<'_>,
) -> Result<T, String> {
    tokio::pin!(call);
    loop {
        tokio::select! {
            done = &mut call => return done,
            sent = tokio::time::timeout(STREAM_IDLE_TIMEOUT, told.recv()) => match sent {
                Ok(Some(sent)) => progress(sent?),
                // All is sent.
                Ok(None) => return match tokio::time::timeout(STREAM_IDLE_TIMEOUT, &mut call).await {
                    Ok(done) => done,
                    Err(_) => Err(STALLED.into()),
                },
                Err(_) => return Err(STALLED.into()),
            },
        }
    }
}

fn chunks(source: Source) -> impl futures::Stream<Item = UploadChunk> + Send + 'static {
    let mut first = Some(source.first);
    parts(source.path, source.tell)
        .map(move |data| UploadChunk { data: data.into(), ..first.take().unwrap_or_default() })
}

/// The parts of a file, or a single empty one. A file that cannot be read
/// never ends, as an end would make what was sent a whole file.
pub(super) fn parts(path: PathBuf, tell: Tell) -> impl futures::Stream<Item = Vec<u8>> + Send + 'static {
    futures::stream::unfold((path, tell, None, 0), |(path, tell, file, sent)| async move {
        let first = file.is_none();
        let mut part = vec![0; PART];
        let read = async {
            let mut file = match file {
                Some(file) => file,
                None => tokio::fs::File::open(&path).await?,
            };
            let size = file.read(&mut part).await?;
            Ok((file, size))
        };
        let (file, size) = match read.await {
            Ok(read) => read,
            Err(error) => {
                tell.send(Err(on_disk(&path, error))).ok();
                return futures::future::pending().await;
            }
        };
        if size == 0 && !first {
            return None;
        }
        part.truncate(size);
        let sent = sent + size as u64;
        tell.send(Ok(sent)).ok();
        Some((part, (path, tell, Some(file), sent)))
    })
}

fn specs(roles: &[RoleName]) -> Vec<RoleSpec> {
    roles.iter().map(|role| RoleSpec { role: role.name.clone(), db: role.database.clone() }).collect()
}

/// The server cuts a long command, so that only its text can be shown.
fn with_command(mut operation: Document, text: String) -> Document {
    let read = serde_json::from_str::<serde_json::Value>(&text).ok().and_then(|read| Bson::try_from(read).ok());
    if let Some(command) = read {
        operation.insert("command", command);
    } else {
        // What kind it is, comes first.
        let kind = text.split('"').nth(1).unwrap_or_default();
        operation.insert("command", doc! { kind: 1 });
        operation.insert("cut", text);
    }
    operation
}

fn counted(count: i64) -> Result<u64, String> {
    u64::try_from(count).map_err(|_| "The MQLens Server told a count below zero.".into())
}

fn raws(found: Streaming<FindBatch>) -> Raws {
    let batches = futures::stream::try_unfold(found, |mut found| async move {
        Ok::<_, String>(next_message(&mut found).await?.map(|batch| (batch, found)))
    });
    let read = |bytes: prost::bytes::Bytes| RawDocumentBuf::from_bytes(bytes.into()).map_err(broken);
    let raws =
        batches.map_ok(move |batch: FindBatch| futures::stream::iter(batch.documents_bson.into_iter().map(read)));
    raws.try_flatten().boxed()
}

fn documents(found: Raws) -> Documents {
    found.map(|raw| Document::try_from(raw?.as_ref()).map_err(broken)).boxed()
}

fn broken(error: mongodb::bson::raw::Error) -> String {
    format!("The MQLens Server sent something that is not a document: {error}")
}

/// Read as a raw document, as in `connect::first_of`.
pub(crate) fn stored(bytes: &[u8]) -> Result<Document, String> {
    RawDocument::from_bytes(bytes).and_then(Document::try_from).map_err(broken)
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
