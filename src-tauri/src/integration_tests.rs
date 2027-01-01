//! Integration tests that exercise the real-MongoDB code paths (find/count/explain,
//! aggregate, DDL, document CRUD + import, export, GridFS, schema, version, the live
//! connection test). These are the seams that the mock connection can't reach.
//!
//! They run ONLY when `MQLENS_TEST_MONGO_URI` points at a reachable MongoDB; otherwise
//! every test no-ops (returns early) so `cargo test` stays green without a server. CI
//! sets the variable against a service container. Each test uses a uniquely-named
//! database and drops it on the way out, so runs are isolated and self-cleaning.

#[cfg(test)]
mod integration {
    use crate::{
        analyze_schema_impl, connect_db_impl, count_documents_impl, create_collection_impl,
        create_index_impl, create_view_impl, delete_document_impl, delete_index_impl,
        delete_many_impl, delete_gridfs_file_impl, disconnect_db_impl, download_gridfs_file_impl,
        drop_collection_impl, drop_database_impl, execute_aggregate_impl, execute_mql_query_impl,
        explain_aggregate_query_impl, explain_mql_query_impl, get_mongodb_version_impl,
        import_documents_impl, insert_document_impl, list_collections_impl, list_databases_impl,
        list_gridfs_files_impl, list_indexes_impl, preflight_copy_impl, rename_collection_impl,
        rename_database_impl, start_collection_copy_impl, start_collection_export_impl,
        start_database_copy_impl, update_document_impl, update_many_impl, upload_gridfs_file_impl,
        get_collection_options_impl, set_validator_impl,
        AppState, CopyTargetRef,
    };
    use mongodb::bson::{doc, spec::BinarySubtype, Binary, Bson, Document};

    fn test_mongo_uri() -> Option<String> {
        std::env::var("MQLENS_TEST_MONGO_URI")
            .ok()
            .filter(|s| !s.trim().is_empty())
    }

    /// Connect to the test MongoDB and hand back a unique database name, or None to skip.
    async fn connect() -> Option<(AppState, String, String)> {
        let uri = test_mongo_uri()?;
        let state = AppState::new();
        let id = connect_db_impl(&state, &uri, None)
            .await
            .expect("should connect to MQLENS_TEST_MONGO_URI");
        let db = format!("mqlens_it_{}", uuid::Uuid::new_v4().simple());
        Some((state, id, db))
    }

    fn client_of(state: &AppState, id: &str) -> mongodb::Client {
        state.connections.lock().unwrap().get(id).cloned().unwrap()
    }

    async fn seed(state: &AppState, id: &str, db: &str, coll: &str, docs: Vec<Document>) {
        client_of(state, id)
            .database(db)
            .collection::<Document>(coll)
            .insert_many(docs)
            .await
            .expect("seed insert_many");
    }

    /// The main test server is a standalone; the test below runs the
    /// transactions themselves, on the replica set at MQLENS_TEST_MONGO_REPLSET_URI.
    #[tokio::test]
    async fn it_transactions_say_what_they_need_real() {
        use crate::db::transaction::{run_transaction_impl, TransactionOp};
        let Some((state, id, db)) = connect().await else { return };
        let hello = client_of(&state, &id).database("admin").run_command(doc! { "hello": 1 }).await.unwrap();
        if crate::monitoring::classify_topology(&hello) == "standalone" {
            let op = TransactionOp::Insert { database: db.clone(), collection: "a".into(), document: "{}".into() };
            let err = run_transaction_impl(&state, &id, vec![op], true, false).await.unwrap_err();
            assert_eq!(err, "Transactions need a replica set or a sharded cluster. This is a standalone server.");
        }
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_transaction_commits_all_or_nothing_real() {
        use crate::db::transaction::{run_transaction_impl, OpResult, TransactionOp};
        let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_REPLSET_URI") else { return };
        let state = AppState::new();
        let id = connect_db_impl(&state, &uri, None).await.expect("connect to the replica set");
        let db = format!("mqlens_it_{}", uuid::Uuid::new_v4().simple());
        seed(&state, &id, &db, "a", vec![doc! { "_id": 1, "n": 1 }, doc! { "_id": 2, "n": 1 }]).await;
        seed(&state, &id, &db, "b", vec![doc! { "_id": 1 }]).await;
        let insert = |key: i32| TransactionOp::Insert { database: db.clone(), collection: "b".into(), document: format!("{{\"_id\": {key}}}") };
        let update = || TransactionOp::Update {
            database: db.clone(), collection: "a".into(), filter: "{}".into(), update: "{\"$inc\": {\"n\": 1}}".into(), many: true,
        };
        let delete = || TransactionOp::Delete { database: db.clone(), collection: "a".into(), filter: "{\"_id\": 1}".into(), many: false };
        let client = client_of(&state, &id);
        let count = |coll: &'static str, filter: Document| {
            let coll = client.database(&db).collection::<Document>(coll);
            async move { coll.count_documents(filter).await.unwrap() }
        };

        // A test shows what would happen and changes nothing.
        let tried = run_transaction_impl(&state, &id, vec![insert(2), update(), delete()], false, false).await.unwrap();
        assert!(!tried.committed && tried.failed.is_none());
        let expected = vec![OpResult { matched: 1, changed: 1 }, OpResult { matched: 2, changed: 2 }, OpResult { matched: 1, changed: 1 }];
        assert_eq!(tried.results, expected);
        assert_eq!((count("b", doc! {}).await, count("a", doc! { "n": 1 }).await), (1, 2));

        // A failure at the end takes back what came before it.
        let failed = run_transaction_impl(&state, &id, vec![update(), insert(1)], true, false).await.unwrap();
        assert!(!failed.committed);
        assert_eq!(failed.results.len(), 1);
        assert_eq!(failed.failed.unwrap().index, 1);
        assert_eq!(count("a", doc! { "n": 1 }).await, 2);

        let done = run_transaction_impl(&state, &id, vec![insert(2), update(), delete()], true, false).await.unwrap();
        assert!(done.committed);
        assert_eq!(done.results, expected);
        assert_eq!((count("b", doc! {}).await, count("a", doc! { "n": 2 }).await), (2, 1));
        cleanup(&state, &id, &db).await;
    }

    async fn cleanup(state: &AppState, id: &str, db: &str) {
        let _ = client_of(state, id).database(db).drop().await;
        let _ = disconnect_db_impl(state, id).await;
    }

    #[tokio::test]
    async fn it_compares_and_syncs_two_collections_real() {
        use crate::db::compare::{get_comparison_impl, start_compare_impl, start_sync_impl, CompareRequest, DiffKind, Side, SyncChoice};
        let Some((state, id, db)) = connect().await else { return };
        let coll = |name: &str| client_of(&state, &id).database(&db).collection::<Document>(name);
        let side = |name: &str| Side { id: id.clone(), database: db.clone(), collection: name.into() };
        let request = |key: &str, filter: Option<&str>, ignore: &[&str]| CompareRequest {
            source: side("src"), target: side("dst"), key: key.into(),
            filter: filter.map(String::from), ignore: ignore.iter().map(|s| s.to_string()).collect(),
        };
        let compare = |request: CompareRequest| async {
            let task = start_compare_impl(&state, request).await.unwrap();
            wait_for_task(&state, &task.id).await
        };
        let counts = |task: &str| {
            let c = get_comparison_impl(&state, task, DiffKind::Added, 0, 10).unwrap().counts;
            (c.added, c.changed, c.removed, c.identical)
        };
        let all = SyncChoice { insert: true, update: true, delete: true };

        // More than one batch is the same on both sides; then one of each difference, and a race.
        let same: Vec<Document> = (1000..1450).map(|n| doc! { "_id": n, "n": n }).collect();
        seed(&state, &id, &db, "src", [same.clone(), vec![
            doc! { "_id": 1, "n": 1, "at": 1 }, doc! { "_id": 2, "n": 2, "at": 1 }, doc! { "_id": 4, "n": 4 },
            doc! { "_id": 5, "a": 1, "b": 2 }, doc! { "_id": 6, "n": "new" },
        ]].concat()).await;
        seed(&state, &id, &db, "dst", [same, vec![
            doc! { "_id": 2, "n": 0, "at": 9 }, doc! { "_id": 3, "n": 3 }, doc! { "_id": 4.0, "n": 4 },
            doc! { "_id": 5, "b": 2, "a": 1 }, doc! { "_id": 6, "n": "old" }, doc! { "_id": 7, "n": 7 },
        ]].concat()).await;
        // 1 is added; 2, 4 (an id of another number type) and 6 changed; 3 and 7 removed.
        let task = compare(request("_id", None, &["at"])).await;
        assert_eq!(task.status, "completed", "{:?}", task.error);
        assert_eq!(counts(&task.id), (1, 3, 2, 451));
        assert_eq!(coll("dst").count_documents(doc! {}).await.unwrap(), 456, "comparing writes nothing");

        coll("dst").update_one(doc! { "_id": 6 }, doc! { "$set": { "n": "mine" } }).await.unwrap();
        coll("dst").update_one(doc! { "_id": 7 }, doc! { "$set": { "n": "mine" } }).await.unwrap();
        let sync = start_sync_impl(&state, &task.id, all, true).await.unwrap();
        let sync = wait_for_task(&state, &sync.id).await;
        assert_eq!(sync.status, "completed", "{:?}", sync.error);
        assert_eq!(sync.message, "Inserted 1, updated 2, deleted 1, skipped 2, failed 0");
        let find = |key: i32| { let coll = coll("dst"); async move { coll.find_one(doc! { "_id": key }).await.unwrap() } };
        assert_eq!(find(1).await, Some(doc! { "_id": 1, "n": 1, "at": 1 }));
        assert_eq!(find(2).await, Some(doc! { "_id": 2, "n": 2, "at": 9 }), "an ignored field keeps the target's value");
        assert_eq!(find(3).await, None);
        assert_eq!(find(4).await, Some(doc! { "_id": 4.0, "n": 4 }), "an update never changes an _id");
        assert_eq!(find(6).await, Some(doc! { "_id": 6, "n": "mine" }), "changed since the comparison: left alone");
        assert_eq!(find(7).await, Some(doc! { "_id": 7, "n": "mine" }));
        // A comparison is used once.
        assert!(start_sync_impl(&state, &task.id, all, true).await.is_err());

        // A document that only one side's filter matches is a change, never an extra.
        coll("src").drop().await.unwrap();
        coll("dst").drop().await.unwrap();
        seed(&state, &id, &db, "src", vec![doc! { "_id": 1, "sku": "a", "on": false }, doc! { "_id": 2, "sku": "b", "on": true }]).await;
        seed(&state, &id, &db, "dst", vec![doc! { "_id": 11, "sku": "a", "on": true }, doc! { "_id": 12, "sku": "b", "on": true }]).await;
        let task = compare(request("sku", Some(r#"{"on":true}"#), &[])).await;
        assert_eq!(counts(&task.id), (0, 1, 0, 1));
        let sync = start_sync_impl(&state, &task.id, all, true).await.unwrap();
        assert_eq!(wait_for_task(&state, &sync.id).await.message, "Inserted 0, updated 1, deleted 0, skipped 0, failed 0");
        assert_eq!(find(11).await, Some(doc! { "_id": 11, "sku": "a", "on": false }));

        // An insert the target's own _id is in the way of is reported, not forced.
        coll("src").insert_one(doc! { "_id": 11, "sku": "c" }).await.unwrap();
        let task = compare(request("sku", None, &[])).await;
        let sync = start_sync_impl(&state, &task.id, all, true).await.unwrap();
        let sync = wait_for_task(&state, &sync.id).await;
        assert_eq!(sync.message, "Inserted 0, updated 0, deleted 0, skipped 0, failed 1");
        assert!(sync.summary.unwrap().failed[0].error.contains("E11000"));

        // A changed key looks like an insert and a delete. The insert is refused, so nothing may be deleted.
        coll("src").drop().await.unwrap();
        coll("dst").drop().await.unwrap();
        seed(&state, &id, &db, "src", vec![doc! { "_id": 1, "sku": "new" }]).await;
        seed(&state, &id, &db, "dst", vec![doc! { "_id": 1, "sku": "old" }]).await;
        let task = compare(request("sku", None, &[])).await;
        assert_eq!(counts(&task.id), (1, 0, 1, 0));
        let sync = start_sync_impl(&state, &task.id, all, true).await.unwrap();
        let sync = wait_for_task(&state, &sync.id).await;
        assert_eq!(sync.message, "Inserted 0, updated 0, deleted 0, skipped 1, failed 1. Nothing was deleted, because not every other document was written.");
        assert_eq!(find(1).await, Some(doc! { "_id": 1, "sku": "old" }));

        // The same when the insert is skipped, because its source changed after the comparison.
        let task = compare(request("sku", None, &[])).await;
        coll("src").update_one(doc! { "_id": 1 }, doc! { "$set": { "n": 2 } }).await.unwrap();
        let sync = start_sync_impl(&state, &task.id, all, true).await.unwrap();
        let sync = wait_for_task(&state, &sync.id).await;
        assert_eq!(find(1).await, Some(doc! { "_id": 1, "sku": "old" }), "the only copy left");
        assert_eq!(sync.message, "Inserted 0, updated 0, deleted 0, skipped 2, failed 0. Nothing was deleted, because not every other document was written.");

        // An update a unique index refuses is reported, and the rest goes on.
        coll("src").drop().await.unwrap();
        coll("dst").drop().await.unwrap();
        let unique = mongodb::options::IndexOptions::builder().unique(true).build();
        coll("dst").create_index(mongodb::IndexModel::builder().keys(doc! { "mail": 1 }).options(unique).build()).await.unwrap();
        seed(&state, &id, &db, "src", vec![doc! { "_id": 1, "mail": "b" }, doc! { "_id": 2, "mail": "b" }, doc! { "_id": 3, "mail": "d" }]).await;
        seed(&state, &id, &db, "dst", vec![doc! { "_id": 1, "mail": "a" }, doc! { "_id": 2, "mail": "b" }, doc! { "_id": 3, "mail": "c" }]).await;
        let task = compare(request("_id", None, &[])).await;
        let sync = start_sync_impl(&state, &task.id, all, true).await.unwrap();
        let sync = wait_for_task(&state, &sync.id).await;
        assert_eq!((sync.status.as_str(), sync.message.as_str()), ("completed", "Inserted 0, updated 1, deleted 0, skipped 0, failed 1"));

        // An ignored value the new document has no place for is kept, and the update reported.
        coll("src").drop().await.unwrap();
        coll("dst").drop().await.unwrap();
        // Keys that imitate Extended JSON are plain fields, and are copied as they are.
        let odd = doc! { "_id": 2, "v": { "$numberLong": "7", "other": 1 } };
        seed(&state, &id, &db, "src", vec![doc! { "_id": 1, "meta": "new" }, odd.clone()]).await;
        seed(&state, &id, &db, "dst", vec![doc! { "_id": 1, "meta": { "at": 3 } }]).await;
        let task = compare(request("_id", None, &["meta.at"])).await;
        let sync = start_sync_impl(&state, &task.id, all, true).await.unwrap();
        let sync = wait_for_task(&state, &sync.id).await;
        assert_eq!(sync.message, "Inserted 1, updated 0, deleted 0, skipped 0, failed 1");
        assert!(sync.summary.unwrap().failed[0].error.contains("meta.at"));
        let raw = |key: i32| {
            let coll = coll("dst").clone_with_type::<mongodb::bson::RawDocumentBuf>();
            async move { crate::db::stored(coll.find_one(doc! { "_id": key }).await.unwrap().unwrap()).unwrap() }
        };
        assert_eq!(raw(1).await, doc! { "_id": 1, "meta": { "at": 3 } });
        assert_eq!(raw(2).await, odd);
        // It can be looked at as well, though History will not keep it.
        let read = |as_bson| crate::db::query::read_document_impl(&state, &id, &db, "dst", r#"{"_id":2}"#, as_bson);
        use base64::Engine as _;
        let bytes = base64::engine::general_purpose::STANDARD.decode(read(true).await.unwrap().unwrap()).unwrap();
        assert_eq!(crate::db::stored(mongodb::bson::RawDocumentBuf::from_bytes(bytes).unwrap()).unwrap(), odd);
        assert!(read(false).await.is_err());

        // MongoDB calls 1 and 1.0 equal, and "a" and "A" on a collection that ignores case. Neither is what was read.
        client_of(&state, &id).database(&db).create_collection("ci")
            .collation(mongodb::options::Collation::builder().locale("en").strength(mongodb::options::CollationStrength::Secondary).build())
            .await.unwrap();
        for (read, now) in [(doc! { "_id": 1, "v": 1 }, doc! { "_id": 1, "v": 1.0 }), (doc! { "_id": 1, "v": "a" }, doc! { "_id": 1, "v": "A" })] {
            coll("ci").insert_one(now.clone()).await.unwrap();
            let raw = coll("ci").clone_with_type::<mongodb::bson::RawDocumentBuf>();
            assert_eq!(crate::db::compare::replace_exactly(&raw, &read, &doc! { "_id": 1, "v": 5 }).await.unwrap(), 0);
            assert_eq!(coll("ci").find_one(doc! {}).await.unwrap(), Some(now.clone()));
            assert_eq!(crate::db::compare::delete_exactly(&raw, &read).await.unwrap(), 0);
            assert_eq!(coll("ci").find_one(doc! {}).await.unwrap(), Some(now.clone()));
            assert_eq!(crate::db::compare::delete_exactly(&raw, &now).await.unwrap(), 1);
        }

        // The server fills in an empty timestamp, so what was written cannot be found again to undo it. That is said, not counted as skipped.
        coll("ci").insert_one(doc! { "_id": 1, "v": 1.0 }).await.unwrap();
        let empty = mongodb::bson::Timestamp { time: 0, increment: 0 };
        let lost = crate::db::compare::replace_exactly(&coll("ci").clone_with_type(), &doc! { "_id": 1, "v": 1 }, &doc! { "_id": 1, "at": empty }).await;
        assert!(lost.unwrap_err().to_string().contains("could not be put back"));

        // Two documents outside the filter may share a value; one that a compared document shares it with may not.
        coll("src").drop().await.unwrap();
        coll("dst").drop().await.unwrap();
        seed(&state, &id, &db, "src", vec![doc! { "_id": 1, "sku": "a", "on": true }, doc! { "_id": 2, "sku": "x" }, doc! { "_id": 3, "sku": "x" }]).await;
        seed(&state, &id, &db, "dst", vec![doc! { "_id": 11, "sku": "a", "on": true }]).await;
        let task = compare(request("sku", Some(r#"{"on":true}"#), &[])).await;
        assert_eq!(task.error, None);
        assert_eq!(counts(&task.id), (0, 0, 0, 1));
        coll("src").insert_one(doc! { "_id": 4, "sku": "a" }).await.unwrap();
        assert!(compare(request("sku", Some(r#"{"on":true,"_id":{"$lt":4}}"#), &[])).await.error.unwrap().contains("share the same \"sku\""));

        // A field that does not tell documents apart is refused.
        coll("src").drop().await.unwrap();
        coll("dst").drop().await.unwrap();
        seed(&state, &id, &db, "src", vec![doc! { "_id": 1, "sku": "b" }]).await;
        seed(&state, &id, &db, "dst", vec![doc! { "_id": 12, "sku": "b" }]).await;
        coll("dst").insert_one(doc! { "_id": 13, "sku": "b" }).await.unwrap();
        assert!(compare(request("sku", None, &[])).await.error.unwrap().contains("share the same \"sku\""));
        coll("dst").delete_one(doc! { "_id": 13 }).await.unwrap();
        coll("dst").insert_one(doc! { "_id": 14 }).await.unwrap();
        assert!(compare(request("sku", None, &[])).await.error.unwrap().contains("no single value in \"sku\""));
        cleanup(&state, &id, &db).await;
    }

    /// Wait for a task to stop running.
    ///
    /// A DEADLINE, not a fixed number of polls. These tasks copy and index real
    /// data on a real server, and CI runs them under coverage instrumentation
    /// on a shared runner — the old 200 × 25ms came to five seconds, which a
    /// database copy that also recreates a view can exceed without anything
    /// being wrong. Returning the instant the task finishes means a generous
    /// bound costs nothing in the normal case, and a task that really is stuck
    /// still fails rather than hanging the suite.
    async fn wait_for_task(state: &AppState, task_id: &str) -> crate::TaskInfo {
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(60);
        while std::time::Instant::now() < deadline {
            let info = state.tasks.lock().unwrap().get(task_id).cloned();
            if let Some(info) = info {
                if info.status != "running" {
                    return info;
                }
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        state
            .tasks
            .lock()
            .unwrap()
            .get(task_id)
            .cloned()
            .expect("task should exist")
    }

    #[tokio::test]
    async fn it_connect_ping_and_version() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        // The real version path runs buildInfo against admin.
        let version = get_mongodb_version_impl(&state, &id)
            .await
            .expect("real version");
        assert!(
            version.chars().next().map(|c| c.is_ascii_digit()).unwrap_or(false),
            "version should look like a number, got {version}"
        );
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_query_find_count_explain() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "products",
            vec![
                doc! { "name": "A", "category": "Electronics", "price": 100, "stock": 5 },
                doc! { "name": "B", "category": "Electronics", "price": 200, "stock": 1 },
                doc! { "name": "C", "category": "Books", "price": 20, "stock": 9 },
            ],
        )
        .await;

        // Find with filter + sort + projection + limit + skip (all real builder branches).
        let results = execute_mql_query_impl(
            &state,
            &id,
            &db,
            "products",
            r#"{"category":"Electronics"}"#,
            r#"{"price":-1}"#,
            r#"{"name":1,"_id":0}"#,
            1,
            0,
        )
        .await
        .expect("real find");
        assert_eq!(results.len(), 1);
        let first: serde_json::Value = serde_json::from_str(&results[0]).unwrap();
        assert_eq!(first["name"], "B", "highest price first");

        // Skip path.
        let skipped = execute_mql_query_impl(
            &state, &id, &db, "products", r#"{"category":"Electronics"}"#, r#"{"price":1}"#, "{}",
            10, 1,
        )
        .await
        .expect("real find with skip");
        assert_eq!(skipped.len(), 1);

        // Count: empty filter (estimated_document_count) and a real filter (count_documents).
        let total = count_documents_impl(&state, &id, &db, "products", "{}")
            .await
            .expect("estimated count");
        assert_eq!(total, 3);
        let electronics = count_documents_impl(
            &state,
            &id,
            &db,
            "products",
            r#"{"category":"Electronics"}"#,
        )
        .await
        .expect("filtered count");
        assert_eq!(electronics, 2);

        // Explain runs the real explain command.
        let explain = explain_mql_query_impl(
            &state,
            &id,
            &db,
            "products",
            r#"{"category":"Electronics"}"#,
        )
        .await
        .expect("real explain");
        assert!(
            explain.contains("queryPlanner") || explain.contains("winningPlan"),
            "explain output should include a query plan"
        );

        cleanup(&state, &id, &db).await;
    }

    // Find and aggregate both give the viewer binary as `$binary`, not as a
    // list of byte values, so it can display it and an edit can save it.
    #[tokio::test]
    async fn it_binary_is_read_as_binary_and_survives_a_whole_document_save() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        let blob = Binary {
            subtype: BinarySubtype::Generic,
            bytes: vec![1, 2, 3],
        };
        seed(
            &state,
            &id,
            &db,
            "blobs",
            vec![doc! { "_id": 1, "blob": blob.clone(), "a.b": 1 }],
        )
        .await;
        let want = serde_json::json!({ "$binary": { "base64": "AQID", "subType": "00" } });

        let found = execute_mql_query_impl(&state, &id, &db, "blobs", "{}", "{}", "{}", 1, 0)
            .await
            .expect("real find");
        let shown: serde_json::Value = serde_json::from_str(&found[0]).unwrap();
        assert_eq!(shown["blob"], want, "find");

        let rows = execute_aggregate_impl(&state, &id, &db, "blobs", r#"[{"$match":{}}]"#, false)
            .await
            .expect("real aggregate");
        let row: serde_json::Value = serde_json::from_str(&rows[0]).unwrap();
        assert_eq!(row["blob"], want, "aggregate");

        // A dotted field name cannot be updated in place, so this save replaces
        // the whole document with what the viewer holds.
        let mut edited = shown.clone();
        edited["a.b"] = serde_json::json!(2);
        update_document_impl(
            &state,
            &id,
            &db,
            "blobs",
            r#"{"_id":1}"#,
            &shown.to_string(),
            &edited.to_string(),
            Some("{}"),
        )
        .await
        .expect("whole document save");
        let saved = client_of(&state, &id)
            .database(&db)
            .collection::<Document>("blobs")
            .find_one(doc! { "_id": 1 })
            .await
            .unwrap()
            .unwrap();
        assert_eq!(saved.get("blob"), Some(&Bson::Binary(blob)));

        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_aggregate_execute_and_explain() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "sales",
            vec![
                doc! { "region": "us", "amount": 10 },
                doc! { "region": "us", "amount": 30 },
                doc! { "region": "eu", "amount": 5 },
            ],
        )
        .await;

        let pipeline =
            r#"[{"$group":{"_id":"$region","total":{"$sum":"$amount"}}},{"$sort":{"_id":1}}]"#;
        let rows = execute_aggregate_impl(&state, &id, &db, "sales", pipeline, false)
            .await
            .expect("real aggregate");
        assert_eq!(rows.len(), 2);
        let eu: serde_json::Value = serde_json::from_str(&rows[0]).unwrap();
        assert_eq!(eu["_id"], "eu");
        assert_eq!(eu["total"], 5);

        let explain = explain_aggregate_query_impl(&state, &id, &db, "sales", pipeline)
            .await
            .expect("real aggregate explain");
        assert!(
            explain.contains("stages") || explain.contains("queryPlanner") || explain.contains("ok"),
            "aggregate explain should return a plan document"
        );

        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_metadata_collections_views_and_indexes() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        // create_collection real path.
        create_collection_impl(&state, &id, &db, "customers")
            .await
            .expect("create collection");
        seed(
            &state,
            &id,
            &db,
            "customers",
            vec![doc! { "name": "Ada", "city": "NYC" }],
        )
        .await;

        // create_view real path (view over customers).
        create_view_impl(
            &state,
            &id,
            &db,
            "ny_customers",
            "customers",
            r#"[{"$match":{"city":"NYC"}}]"#,
        )
        .await
        .expect("create view");

        let collections = list_collections_impl(&state, &id, &db)
            .await
            .expect("list collections");
        let view = collections
            .iter()
            .find(|c| c.name == "ny_customers")
            .expect("view should be listed");
        assert_eq!(view.collection_type, "view");
        let coll = collections
            .iter()
            .find(|c| c.name == "customers")
            .expect("collection listed");
        assert_eq!(coll.collection_type, "collection");

        // list_databases should include our test db.
        let dbs = list_databases_impl(&state, &id).await.expect("list dbs");
        assert!(dbs.contains(&db));

        // Index create / list (with real key-pattern + flags) / delete.
        create_index_impl(
            &state,
            &id,
            &db,
            "customers",
            "city_unique",
            r#"{"city":1}"#,
            true,
            true,
            None,
        )
        .await
        .expect("create index");
        let indexes = list_indexes_impl(&state, &id, &db, "customers")
            .await
            .expect("list indexes");
        let created = indexes
            .iter()
            .find(|i| i.name == "city_unique")
            .expect("created index listed");
        assert!(created.unique, "unique flag round-trips from the server");
        assert!(created.sparse, "sparse flag round-trips from the server");
        let keys: serde_json::Value = serde_json::from_str(&created.keys).unwrap();
        assert_eq!(keys["city"], 1);

        delete_index_impl(&state, &id, &db, "customers", "city_unique")
            .await
            .expect("delete index");
        let after = list_indexes_impl(&state, &id, &db, "customers")
            .await
            .expect("list indexes after delete");
        assert!(!after.iter().any(|i| i.name == "city_unique"));

        cleanup(&state, &id, &db).await;
    }

    /// A TTL index as MongoDB keeps it: created with its expiry, listed with
    /// it, changed in place by collMod, and refused where MongoDB would.
    #[tokio::test]
    async fn it_ttl_index_round_trip_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        async fn expiry(state: &AppState, id: &str, db: &str, name: &str) -> Option<i64> {
            list_indexes_impl(state, id, db, "events")
                .await
                .unwrap()
                .into_iter()
                .find(|i| i.name == name)
                .unwrap()
                .expire_after_seconds
        }

        create_index_impl(&state, &id, &db, "events", "createdAt_1", r#"{"createdAt":1}"#, false, false, Some(3600))
            .await
            .expect("create TTL index");
        assert_eq!(expiry(&state, &id, &db, "createdAt_1").await, Some(3600));

        crate::db::metadata::set_index_expiry_impl(&state, &id, &db, "events", "createdAt_1", 86400)
            .await
            .expect("collMod the expiry");
        assert_eq!(expiry(&state, &id, &db, "createdAt_1").await, Some(86400));

        // A plain index still lists without one.
        create_index_impl(&state, &id, &db, "events", "kind_1", r#"{"kind":1}"#, false, false, None)
            .await
            .unwrap();
        assert_eq!(expiry(&state, &id, &db, "kind_1").await, None);

        assert!(create_index_impl(&state, &id, &db, "events", "c", r#"{"a":1,"b":1}"#, false, false, Some(60))
            .await
            .is_err());
        assert!(crate::db::metadata::set_index_expiry_impl(&state, &id, &db, "events", "createdAt_1", -1)
            .await
            .is_err());
        // MongoDB's own refusal comes back as an error: no index of that name.
        let err = crate::db::metadata::set_index_expiry_impl(&state, &id, &db, "events", "missing_1", 60)
            .await
            .unwrap_err();
        assert!(err.starts_with("Failed to change the index expiry"), "{err}");

        cleanup(&state, &id, &db).await;
    }

    // Every kind of index MongoDB 7 and 8 has, created from its document,
    // dropped and created again from its own listing: what a rebuild does.
    #[tokio::test]
    async fn it_index_types_round_trip_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "docs",
            vec![doc! {
                "a": 1, "b": 2, "t": "hello world",
                "loc": { "type": "Point", "coordinates": [1, 1] },
                "xy": [1, 1], "tags": { "x": 1 },
            }],
        )
        .await;

        for spec in [
            r#"{"key":{"b":1,"t":"text","z":"text"},"name":"text","weights":{"t":5},"default_language":"german","language_override":"lang"}"#,
            r#"{"key":{"loc":"2dsphere"},"name":"sphere"}"#,
            r#"{"key":{"xy":"2d"},"name":"flat","bits":20,"min":-10,"max":100}"#,
            r#"{"key":{"a":"hashed"},"name":"hashed"}"#,
            r#"{"key":{"b":1,"a":"hashed"},"name":"compound_hashed"}"#,
            r#"{"key":{"$**":1},"name":"wildcard","wildcardProjection":{"tags":1}}"#,
            r#"{"key":{"tags.$**":1},"name":"path_wildcard"}"#,
            r#"{"key":{"b":1,"$**":1},"name":"compound_wildcard","wildcardProjection":{"b":0}}"#,
            r#"{"key":{"t":1},"name":"collated","collation":{"locale":"de","strength":2}}"#,
            r#"{"key":{"a":1},"name":"partial","partialFilterExpression":{"at":{"$gt":{"$date":"2026-01-01T00:00:00Z"}},"b":{"$in":[1,2]}}}"#,
            r#"{"key":{"b":-1},"name":"engine","storageEngine":{"wiredTiger":{"configString":"block_compressor=zstd"}}}"#,
            r#"{"key":{"at":1},"name":"hidden_ttl","hidden":true,"expireAfterSeconds":3600}"#,
        ] {
            crate::db::metadata::create_index_spec_impl(&state, &id, &db, "docs", spec, None)
                .await
                .unwrap_or_else(|e| panic!("{spec}: {e}"));
        }

        async fn specs(state: &AppState, id: &str, db: &str) -> Vec<(String, String)> {
            let mut specs: Vec<_> = list_indexes_impl(state, id, db, "docs")
                .await
                .unwrap()
                .into_iter()
                .filter(|i| i.name != "_id_")
                .map(|i| (i.name, i.spec.expect("a listing has the whole document")))
                .collect();
            specs.sort();
            specs
        }
        let before = specs(&state, &id, &db).await;
        assert_eq!(before.len(), 12);

        for (name, spec) in &before {
            delete_index_impl(&state, &id, &db, "docs", name).await.unwrap();
            crate::db::metadata::create_index_spec_impl(&state, &id, &db, "docs", spec, None)
                .await
                .unwrap_or_else(|e| panic!("{spec}: {e}"));
        }
        assert_eq!(specs(&state, &id, &db).await, before);

        cleanup(&state, &id, &db).await;
    }

    // On a collection with a default collation, an index with none is simple:
    // a text index cannot be anything else, and must come back the same.
    #[tokio::test]
    async fn it_simple_collation_survives_a_rebuild_real() {
        use crate::db::metadata::create_index_spec_impl;
        let Some((state, id, db)) = connect().await else {
            return;
        };
        client_of(&state, &id)
            .database(&db)
            .run_command(doc! { "create": "docs", "collation": { "locale": "en" } })
            .await
            .unwrap();
        for spec in [
            r#"{"key":{"t":"text"},"name":"text","collation":{"locale":"simple"}}"#,
            r#"{"key":{"a":1},"name":"plain","collation":{"locale":"simple"}}"#,
        ] {
            create_index_spec_impl(&state, &id, &db, "docs", spec, None)
                .await
                .unwrap_or_else(|e| panic!("{spec}: {e}"));
        }
        for name in ["text", "plain"] {
            let listed = |indexes: Vec<crate::IndexInfo>| {
                indexes.into_iter().find(|i| i.name == name).unwrap().spec.unwrap()
            };
            let spec = listed(list_indexes_impl(&state, &id, &db, "docs").await.unwrap());
            assert!(spec.contains(r#""locale":"simple""#), "{spec}");
            delete_index_impl(&state, &id, &db, "docs", name).await.unwrap();
            create_index_spec_impl(&state, &id, &db, "docs", &spec, None)
                .await
                .unwrap_or_else(|e| panic!("{spec}: {e}"));
            assert_eq!(listed(list_indexes_impl(&state, &id, &db, "docs").await.unwrap()), spec);
        }
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_index_options_change_in_place_real() {
        use crate::db::metadata::{create_index_spec_impl, set_index_option_impl, IndexOption};
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(&state, &id, &db, "docs", vec![doc! { "_id": 1, "a": 1 }, doc! { "_id": 2, "a": 1 }]).await;
        create_index_spec_impl(&state, &id, &db, "docs", r#"{"key":{"a":1},"name":"a_1"}"#, None)
            .await
            .unwrap();
        let index = || async {
            list_indexes_impl(&state, &id, &db, "docs")
                .await
                .unwrap()
                .into_iter()
                .find(|i| i.name == "a_1")
                .unwrap()
        };
        let set = |option: IndexOption, value: bool| {
            let (state, id, db) = (&state, &id, &db);
            async move { set_index_option_impl(state, id, db, "docs", "a_1", option, value).await }
        };

        set(IndexOption::Hidden, true).await.unwrap();
        assert!(index().await.hidden);
        set(IndexOption::Hidden, false).await.unwrap();
        assert!(!index().await.hidden);

        // MongoDB's refusals come back as they are: not yet prepared, then
        // documents in the way.
        let err = set(IndexOption::Unique, true).await.unwrap_err();
        assert!(err.contains("prepareUnique"), "{err}");
        set(IndexOption::PrepareUnique, true).await.unwrap();
        assert!(index().await.spec.unwrap().contains("prepareUnique"));
        let err = set(IndexOption::Unique, true).await.unwrap_err();
        assert!(err.contains("Cannot convert the index to unique"), "{err}");

        delete_document_impl(&state, &id, &db, "docs", r#"{"_id":2}"#).await.unwrap();
        set(IndexOption::Unique, true).await.unwrap();
        assert!(index().await.unique);
        let err = set(IndexOption::Unique, false).await.unwrap_err();
        assert!(err.contains("non-unique"), "{err}");

        // A standalone refuses a commit quorum; a replica set takes it.
        let quorum = create_index_spec_impl(
            &state,
            &id,
            &db,
            "docs",
            r#"{"key":{"q":1},"name":"q_1"}"#,
            Some("majority"),
        )
        .await;
        if let Err(err) = quorum {
            assert!(err.contains("commitQuorum"), "{err}");
        }

        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_index_refusals_leave_out_the_raw_response_real() {
        use crate::db::metadata::{
            create_index_spec_impl, set_index_expiry_impl, set_index_option_impl, IndexOption,
        };
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(&state, &id, &db, "docs", vec![doc! { "_id": 1, "a": 1 }, doc! { "_id": 2, "a": 1 }]).await;
        let prepared = r#"{"key":{"a":1},"name":"a_1","prepareUnique":true}"#;
        create_index_spec_impl(&state, &id, &db, "docs", prepared, None).await.unwrap();

        // A refused conversion carries the id of every conflicting document in
        // its response, which the driver would print as hex.
        let duplicate = r#"{"key":{"a":1,"z":1},"name":"dup","unique":true}"#;
        let refusals = [
            (
                set_index_option_impl(&state, &id, &db, "docs", "a_1", IndexOption::Unique, true).await,
                "CannotConvertIndexToUnique",
            ),
            (create_index_spec_impl(&state, &id, &db, "docs", duplicate, None).await, "DuplicateKey"),
            (set_index_expiry_impl(&state, &id, &db, "docs", "missing_1", 60).await, "IndexNotFound"),
            (delete_index_impl(&state, &id, &db, "docs", "_id_").await, "cannot drop _id index"),
        ];
        for (result, expected) in refusals {
            let err = result.unwrap_err();
            assert!(err.contains(expected), "{err}");
            assert!(!err.contains("server response"), "{err}");
        }

        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_document_crud_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };

        // The normalized connection URI is retained for external tools (mongodump/mongorestore).
        assert!(state.conn_uris.lock().unwrap().get(&id).unwrap().starts_with("mongodb"));

        // insert_document_impl returns the inserted id as extended JSON.
        let inserted = insert_document_impl(
            &state,
            &id,
            &db,
            "people",
            r#"{"_id":"u1","name":"Ada","tier":"gold"}"#,
        )
        .await
        .expect("insert");
        assert!(inserted.contains("u1"));

        // A field-level update: the whole document is loaded and edited, so every
        // field is sent and the result is the same as the old replace.
        let modified = update_document_impl(
            &state,
            &id,
            &db,
            "people",
            r#"{"_id":"u1"}"#,
            r#"{"_id":"u1","name":"Ada","tier":"gold"}"#,
            r#"{"_id":"u1","name":"Ada Lovelace","tier":"platinum"}"#,
            Some("{}"),
        )
        .await
        .expect("update");
        assert_eq!(modified, 1);

        // #275: editing a *projected* document must leave the fields the
        // projection hid completely alone. This used to `replaceOne` with the
        // partial view and delete them.
        insert_document_impl(
            &state,
            &id,
            &db,
            "people",
            r#"{"_id":"p275","name":"Grace","tier":"gold","age":34,"roles":["admin","devops"]}"#,
        )
        .await
        .expect("insert p275");

        // What the grid holds after a `{ "age": 1 }` projection.
        let projected = execute_mql_query_impl(
            &state, &id, &db, "people", r#"{"_id":"p275"}"#, "{}", r#"{"age":1}"#, 1, 0,
        )
        .await
        .expect("projected find");
        let loaded: serde_json::Value = serde_json::from_str(&projected[0]).unwrap();
        assert_eq!(loaded["age"], 34);
        assert!(loaded.get("name").is_none(), "projection must hide name");

        update_document_impl(
            &state,
            &id,
            &db,
            "people",
            r#"{"_id":"p275"}"#,
            r#"{"_id":"p275","age":34}"#,
            r#"{"_id":"p275","age":35}"#,
            Some(r#"{"age":1}"#),
        )
        .await
        .expect("update projected");

        let after = execute_mql_query_impl(
            &state, &id, &db, "people", r#"{"_id":"p275"}"#, "{}", "{}", 1, 0,
        )
        .await
        .expect("read back");
        let full: serde_json::Value = serde_json::from_str(&after[0]).unwrap();
        assert_eq!(full["age"], 35, "the edited field must be written");
        assert_eq!(full["name"], "Grace", "an unprojected field must survive");
        assert_eq!(full["tier"], "gold", "an unprojected field must survive");
        assert_eq!(
            full["roles"],
            serde_json::json!(["admin", "devops"]),
            "an unprojected array must survive"
        );

        // #275 follow-up: removing a sub-document that was loaded under a *nested*
        // projection must unset only the leaf that was visible. Unsetting the
        // parent would delete the siblings the projection hid — the same bug one
        // level down.
        insert_document_impl(
            &state,
            &id,
            &db,
            "people",
            r#"{"_id":"p275n","address":{"city":"Pforzheim","street":"Maximilianstrasse 12","zip":"75172"}}"#,
        )
        .await
        .expect("insert p275n");

        update_document_impl(
            &state,
            &id,
            &db,
            "people",
            r#"{"_id":"p275n"}"#,
            // What `{"address.city": 1}` returns.
            r#"{"_id":"p275n","address":{"city":"Pforzheim"}}"#,
            // The user deleted the whole visible `address` object.
            r#"{"_id":"p275n"}"#,
            Some(r#"{"address.city":1}"#),
        )
        .await
        .expect("update nested projection");

        let nested = execute_mql_query_impl(
            &state, &id, &db, "people", r#"{"_id":"p275n"}"#, "{}", "{}", 1, 0,
        )
        .await
        .expect("read back nested");
        let nested: serde_json::Value = serde_json::from_str(&nested[0]).unwrap();
        assert!(
            nested["address"].get("city").is_none(),
            "the visible leaf must be removed: {nested:?}"
        );
        assert_eq!(
            nested["address"]["street"], "Maximilianstrasse 12",
            "a hidden sibling must survive"
        );
        assert_eq!(nested["address"]["zip"], "75172", "a hidden sibling must survive");

        // The whole-document counterpart: with nothing hidden, deleting a
        // sub-document must remove the field itself rather than leave `{}` behind,
        // which would still satisfy `{address: {$exists: true}}`.
        update_document_impl(
            &state,
            &id,
            &db,
            "people",
            r#"{"_id":"p275n"}"#,
            r#"{"_id":"p275n","address":{"street":"Maximilianstrasse 12","zip":"75172"}}"#,
            r#"{"_id":"p275n"}"#,
            Some("{}"),
        )
        .await
        .expect("update whole document");

        let gone = execute_mql_query_impl(
            &state, &id, &db, "people", r#"{"_id":"p275n"}"#, "{}", "{}", 1, 0,
        )
        .await
        .expect("read back after full removal");
        let gone: serde_json::Value = serde_json::from_str(&gone[0]).unwrap();
        assert!(
            gone.get("address").is_none(),
            "the field itself must be removed, not left as an empty object: {gone:?}"
        );

        // A document whose `_id` is a real ObjectId, saved through the same
        // serialization the UI uses. Sending the original as shell text made this
        // fail with "Invalid JSON" before any update was attempted, which the
        // string-`_id` fixtures above could not catch.
        let oid = mongodb::bson::oid::ObjectId::new();
        seed(
            &state,
            &id,
            &db,
            "people",
            vec![doc! { "_id": oid, "name": "Hopper", "tier": "gold" }],
        )
        .await;

        let filter = format!(r#"{{"_id":{{"$oid":"{}"}}}}"#, oid.to_hex());
        let loaded = format!(
            r#"{{"_id":{{"$oid":"{}"}},"name":"Hopper","tier":"gold"}}"#,
            oid.to_hex()
        );
        let saved = format!(
            r#"{{"_id":{{"$oid":"{}"}},"name":"Grace Hopper","tier":"gold"}}"#,
            oid.to_hex()
        );
        let modified = update_document_impl(
            &state, &id, &db, "people", &filter, &loaded, &saved, Some("{}"),
        )
        .await
        .expect("an ObjectId _id must round-trip");
        assert_eq!(modified, 1);

        let back = execute_mql_query_impl(
            &state, &id, &db, "people", &filter, "{}", "{}", 1, 0,
        )
        .await
        .expect("read back objectid doc");
        let back: serde_json::Value = serde_json::from_str(&back[0]).unwrap();
        assert_eq!(back["name"], "Grace Hopper");

        // update_many with an operator.
        seed(
            &state,
            &id,
            &db,
            "people",
            vec![
                doc! { "_id": "u2", "name": "Bob", "tier": "silver" },
                doc! { "_id": "u3", "name": "Cy", "tier": "silver" },
            ],
        )
        .await;
        let upd = update_many_impl(
            &state,
            &id,
            &db,
            "people",
            r#"{"tier":"silver"}"#,
            r#"{"$set":{"tier":"bronze"}}"#,
            true,
        )
        .await
        .expect("update_many");
        assert_eq!(upd, 2);

        // delete_one then delete_many.
        let del_one = delete_document_impl(&state, &id, &db, "people", r#"{"_id":"u1"}"#)
            .await
            .expect("delete_one");
        assert_eq!(del_one, 1);
        let del_many = delete_many_impl(&state, &id, &db, "people", r#"{"tier":"bronze"}"#, true)
            .await
            .expect("delete_many");
        assert_eq!(del_many, 2);

        cleanup(&state, &id, &db).await;
    }

    // Before 7.1, findAndModify on a collection sharded on another field needs
    // the shard key to reach one shard, where updateOne and deleteOne by `_id`
    // do not. Edits and deletes by `_id` keep working there, and keep their
    // History. Runs only when MQLENS_TEST_MONGO_SHARDED_URI is a mongos with
    // two or more shards.
    #[tokio::test]
    async fn it_single_document_writes_by_id_work_on_a_collection_sharded_on_another_field() {
        use crate::db::documents::{delete_document_with_before_impl, update_document_with_before_impl};
        let Some(uri) = std::env::var("MQLENS_TEST_MONGO_SHARDED_URI").ok().filter(|s| !s.trim().is_empty()) else {
            return;
        };
        let state = AppState::new();
        let id = connect_db_impl(&state, &uri, None).await.expect("connect to the sharded cluster");
        let db = format!("mqlens_it_{}", uuid::Uuid::new_v4().simple());
        let client = client_of(&state, &id);
        let admin = client.database("admin");
        let shards = admin.run_command(doc! { "listShards": 1 }).await.unwrap();
        let shards = shards.get_array("shards").unwrap();
        assert!(shards.len() >= 2, "needs two shards");
        let shard = |i: usize| shards[i].as_document().unwrap().get_str("_id").unwrap().to_string();
        let ns = format!("{db}.c");
        admin.run_command(doc! { "enableSharding": &db }).await.unwrap();
        admin.run_command(doc! { "shardCollection": &ns, "key": { "region": 1 } }).await.unwrap();
        admin.run_command(doc! { "split": &ns, "middle": { "region": "m" } }).await.unwrap();
        // One chunk on each of two shards, so `_id` alone reaches both.
        for (region, to) in [("a", shard(0)), ("z", shard(1))] {
            if let Err(e) = admin.run_command(doc! { "moveChunk": &ns, "find": { "region": region }, "to": &to }).await {
                assert!(e.to_string().contains("already"), "{e}");
            }
        }
        seed(&state, &id, &db, "c", vec![doc! { "_id": 1, "region": "eu", "v": 1 }, doc! { "_id": 2, "region": "us", "v": 1 }]).await;

        let edit = update_document_with_before_impl(
            &state, &id, &db, "c", r#"{"_id":1}"#,
            r#"{"_id":1,"region":"eu","v":1}"#, r#"{"_id":1,"region":"eu","v":2}"#, Some("{}"),
        )
        .await
        .expect("edit by _id");
        assert_eq!(edit.count, 1);
        assert!(edit.before.unwrap().contains(r#""v":{"$numberInt":"1"}"#));

        let deleted = delete_document_with_before_impl(&state, &id, &db, "c", r#"{"_id":2}"#)
            .await
            .expect("delete by _id");
        assert_eq!(deleted.count, 1);
        assert!(deleted.before.unwrap().contains(r#""region":"us""#));

        // Another client already wrote the edit's value: still a match, still History.
        let coll = client.database(&db).collection::<Document>("c");
        coll.update_one(doc! { "_id": 1 }, doc! { "$set": { "v": 3 } }).await.unwrap();
        let unchanged = update_document_with_before_impl(
            &state, &id, &db, "c", r#"{"_id":1}"#,
            r#"{"_id":1,"region":"eu","v":2}"#, r#"{"_id":1,"region":"eu","v":3}"#, Some("{}"),
        )
        .await
        .expect("edit to the value already there");
        assert_eq!(unchanged.count, 1);
        assert!(unchanged.before.unwrap().contains(r#""v":{"$numberInt":"3"}"#));

        // History keeps the version the write replaced, even when another
        // client changes the document between the read and the write.
        let raced = std::sync::atomic::AtomicBool::new(false);
        let found = crate::db::documents::find_and_modify_pinned(
            &client.database(&db).collection::<mongodb::bson::RawDocumentBuf>("c"),
            &doc! { "_id": 1 },
            |pinned| {
                let (coll, first) = (coll.clone(), !raced.swap(true, std::sync::atomic::Ordering::SeqCst));
                let raw = client.database(&db).collection::<mongodb::bson::RawDocumentBuf>("c");
                async move {
                    if first {
                        coll.update_one(doc! { "_id": 1 }, doc! { "$set": { "v": 7 } }).await?;
                    }
                    raw.find_one_and_update(pinned, doc! { "$set": { "w": 1 } }).await
                }
            },
        )
        .await
        .expect("pinned write");
        let (count, before) = found.expect("reaches one shard");
        assert_eq!(count, 1);
        assert!(before.unwrap().contains(r#""v":{"$numberInt":"7"}"#));

        // A pinned write that ran but lost its reply is not sent again as a
        // plain write, which could overwrite another client's change. Needs
        // a mongos started with enableTestCommands.
        let fail = |mode: Bson| doc! {
            "configureFailPoint": "failCommand", "mode": mode,
            "data": { "failCommands": ["findAndModify"], "writeConcernError": { "code": 64, "errmsg": "reply lost" } },
        };
        admin.run_command(fail(Bson::String("alwaysOn".into()))).await.unwrap();
        let lost = update_document_with_before_impl(
            &state, &id, &db, "c", r#"{"_id":1}"#,
            r#"{"_id":1,"region":"eu","v":7,"w":1}"#, r#"{"_id":1,"region":"eu","v":8,"w":1}"#, Some("{}"),
        )
        .await;
        admin.run_command(fail(Bson::String("off".into()))).await.unwrap();
        assert!(lost.as_ref().is_err(), "the plain write ran: {:?}", lost.map(|w| w.count));

        // Before 7.1 a time-series collection has deleteOne but not findAndModify.
        client.database(&db).create_collection("ts").timeseries(
            mongodb::options::TimeseriesOptions::builder().time_field("t".to_string()).build(),
        ).await.unwrap();
        client.database(&db).collection::<Document>("ts")
            .insert_one(doc! { "_id": 5, "t": mongodb::bson::DateTime::now(), "v": 9 }).await.unwrap();
        let ts = delete_document_with_before_impl(&state, &id, &db, "ts", r#"{"_id":5}"#)
            .await
            .expect("delete from a time-series collection");
        assert_eq!(ts.count, 1);
        assert!(ts.before.unwrap().contains(r#""v":{"$numberInt":"9"}"#));

        let _ = client.database(&db).drop().await;
        let _ = disconnect_db_impl(&state, &id).await;
    }

    // With retryable writes (a replica set's default) MongoDB 8.0 refuses
    // findAndModify on a time-series collection, where deleteOne works.
    // Runs only when MQLENS_TEST_MONGO_REPLSET_URI is a replica set.
    #[tokio::test]
    async fn it_deletes_from_a_time_series_collection_with_retryable_writes() {
        use crate::db::documents::delete_document_with_before_impl;
        let Some(uri) = std::env::var("MQLENS_TEST_MONGO_REPLSET_URI").ok().filter(|s| !s.trim().is_empty()) else {
            return;
        };
        let state = AppState::new();
        let id = connect_db_impl(&state, &uri, None).await.expect("connect to the replica set");
        let db = format!("mqlens_it_{}", uuid::Uuid::new_v4().simple());
        let client = client_of(&state, &id);
        client.database(&db).create_collection("ts").timeseries(
            mongodb::options::TimeseriesOptions::builder().time_field("t".to_string()).build(),
        ).await.unwrap();
        client.database(&db).collection::<Document>("ts")
            .insert_one(doc! { "_id": 5, "t": mongodb::bson::DateTime::now(), "v": 9 }).await.unwrap();

        let deleted = delete_document_with_before_impl(&state, &id, &db, "ts", r#"{"_id":5}"#).await;

        let _ = client.database(&db).drop().await;
        let _ = disconnect_db_impl(&state, &id).await;
        let deleted = deleted.expect("delete from a time-series collection");
        assert_eq!(deleted.count, 1);
        assert!(deleted.before.unwrap().contains(r#""v":{"$numberInt":"9"}"#));
    }

    // History's before-image comes from the write itself (findAndModify), not
    // a read beside it that another client's write could slip between, and in
    // the form `read_document` gives, which Restore relies on.
    #[tokio::test]
    async fn it_single_document_writes_return_the_document_they_replaced() {
        use crate::db::documents::{delete_document_with_before_impl, update_document_with_before_impl};
        use crate::db::query::read_document_impl;
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(&state, &id, &db, "h", vec![doc! { "_id": "h1", "name": "Ada", "n": 2.0 }]).await;
        let as_read = read_document_impl(&state, &id, &db, "h", r#"{"_id":"h1"}"#, false).await.unwrap();

        let original = r#"{"_id":"h1","name":"Ada","n":{"$numberDouble":"2.0"}}"#;
        let edited = r#"{"_id":"h1","name":"Grace","n":{"$numberDouble":"2.0"}}"#;
        let write = update_document_with_before_impl(&state, &id, &db, "h", r#"{"_id":"h1"}"#, original, edited, Some("{}"))
            .await
            .expect("update");
        assert_eq!(write.count, 1);
        assert_eq!(write.before, as_read);

        // A guard that no longer holds: nothing written, nothing captured.
        let missed = update_document_with_before_impl(
            &state, &id, &db, "h", r#"{"_id":"h1","name":"Ada"}"#, original, edited, Some("{}"),
        )
        .await
        .expect("guarded update");
        assert_eq!((missed.count, missed.before), (0, None));

        let after_edit = read_document_impl(&state, &id, &db, "h", r#"{"_id":"h1"}"#, false).await.unwrap();
        let deleted = delete_document_with_before_impl(&state, &id, &db, "h", r#"{"_id":"h1"}"#)
            .await
            .expect("delete");
        assert_eq!(deleted.count, 1);
        assert_eq!(deleted.before, after_edit);

        cleanup(&state, &id, &db).await;
    }

    // A top-level array runs as an aggregation pipeline, so "$a" reads the
    // document; it is never taken as a replacement.
    #[tokio::test]
    async fn it_update_many_pipeline_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "sums",
            vec![
                doc! { "_id": 1, "a": 1, "b": 2 },
                doc! { "_id": 2, "a": 3, "b": 4 },
            ],
        )
        .await;
        let modified = update_many_impl(
            &state,
            &id,
            &db,
            "sums",
            "{}",
            r#"[{"$set":{"total":{"$add":["$a","$b"]}}}]"#,
            true,
        )
        .await
        .expect("pipeline update_many");
        assert_eq!(modified, 2);
        let back = execute_mql_query_impl(
            &state, &id, &db, "sums", "{}", r#"{"_id":1}"#, "{}", 10, 0,
        )
        .await
        .expect("read back");
        let back: Vec<serde_json::Value> =
            back.iter().map(|d| serde_json::from_str(d).unwrap()).collect();
        assert_eq!(back[0]["a"], 1);
        assert_eq!(back[0]["total"], 3);
        assert_eq!(back[1]["total"], 7);
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_import_documents_all_modes_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        // Pre-existing doc with _id=1 so skip/update/abort all have a conflict to handle.
        seed(&state, &id, &db, "imp", vec![doc! { "_id": 1, "name": "old" }]).await;

        let docs = || {
            vec![
                serde_json::json!({"_id": 1, "name": "new"}),
                serde_json::json!({"_id": 2, "name": "two"}),
                serde_json::json!({"name": "no-id"}),
            ]
        };

        // skip: _id=1 exists → skipped; _id=2 and the id-less doc insert.
        let skip = import_documents_impl(&state, &id, &db, "imp", docs(), "skip")
            .await
            .expect("import skip");
        assert_eq!(skip.inserted, 2);
        assert_eq!(skip.skipped, 1);

        // update: _id=1 (and now _id=2) are replaced; id-less inserts.
        let update = import_documents_impl(&state, &id, &db, "imp", docs(), "update")
            .await
            .expect("import update");
        assert!(update.updated >= 1, "existing _id should be updated");

        // abort: a conflicting _id makes the whole import fail and write nothing.
        let abort = import_documents_impl(&state, &id, &db, "imp", docs(), "abort").await;
        assert!(
            abort
                .err()
                .expect("abort should error on conflict")
                .contains("already exist"),
            "abort should refuse when an _id already exists"
        );

        // abort on a fresh collection succeeds and inserts all.
        let clean = import_documents_impl(
            &state,
            &id,
            &db,
            "imp_fresh",
            vec![serde_json::json!({"name": "x"}), serde_json::json!({"name": "y"})],
            "abort",
        )
        .await
        .expect("import abort clean");
        assert_eq!(clean.inserted, 2);

        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_rename_collection_and_database_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "old_name",
            vec![doc! { "a": 1 }, doc! { "a": 2 }],
        )
        .await;
        create_index_impl(&state, &id, &db, "old_name", "a_1", r#"{"a":1}"#, false, false, None)
            .await
            .expect("index for rename");

        // rename_collection real path (admin renameCollection).
        rename_collection_impl(&state, &id, &db, "old_name", "new_name", true)
            .await
            .expect("rename collection");
        let cols = list_collections_impl(&state, &id, &db).await.unwrap();
        assert!(cols.iter().any(|c| c.name == "new_name"));
        assert!(!cols.iter().any(|c| c.name == "old_name"));

        // rename_database: copy all collections + indexes + docs to a new db, drop source.
        let target = format!("{}_renamed", db);
        let result = rename_database_impl(&state, &id, &db, &target, true, true)
            .await
            .expect("rename database");
        assert_eq!(result.collections, 1);
        assert_eq!(result.documents, 2);

        // Target has the data + recreated index; source is gone.
        let target_count = count_documents_impl(&state, &id, &target, "new_name", "{}")
            .await
            .expect("count in renamed db");
        assert_eq!(target_count, 2);
        let target_indexes = list_indexes_impl(&state, &id, &target, "new_name")
            .await
            .expect("indexes in renamed db");
        assert!(
            target_indexes.iter().any(|i| i.name == "a_1"),
            "non-_id index should be recreated on the target"
        );
        let dbs = list_databases_impl(&state, &id).await.unwrap();
        assert!(!dbs.contains(&db), "source db should be dropped");

        // Error: target already exists.
        let dup_target = format!("{}_dup", db);
        seed(&state, &id, &dup_target, "c", vec![doc! { "z": 1 }]).await;
        let exists_err = rename_database_impl(&state, &id, &target, &dup_target, false, true)
            .await
            .err()
            .expect("rename to existing target should error");
        assert!(exists_err.contains("already exists"));

        // Error: source does not exist.
        let missing_err =
            rename_database_impl(&state, &id, "definitely_missing_db_xyz", "whatever", false, true)
                .await
                .err()
                .expect("rename of missing source should error");
        assert!(missing_err.contains("does not exist"));

        // Cleanup the extra databases this test created.
        let _ = client_of(&state, &id).database(&target).drop().await;
        let _ = client_of(&state, &id).database(&dup_target).drop().await;
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_rename_database_rejects_views() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(&state, &id, &db, "base", vec![doc! { "a": 1 }]).await;
        create_view_impl(&state, &id, &db, "v", "base", "[]")
            .await
            .expect("create view");
        let target = format!("{}_vrenamed", db);
        let err = rename_database_impl(&state, &id, &db, &target, false, true)
            .await
            .err()
            .expect("rename of db with a view should error");
        assert!(err.contains("is a view"), "rename must refuse databases with views");
        let _ = client_of(&state, &id).database(&target).drop().await;
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_drop_collection_and_database_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(&state, &id, &db, "tmp", vec![doc! { "a": 1 }]).await;
        drop_collection_impl(&state, &id, &db, "tmp", true)
            .await
            .expect("drop collection");
        let cols = list_collections_impl(&state, &id, &db).await.unwrap();
        assert!(!cols.iter().any(|c| c.name == "tmp"));

        // drop_database real path.
        seed(&state, &id, &db, "again", vec![doc! { "a": 1 }]).await;
        drop_database_impl(&state, &id, &db, true)
            .await
            .expect("drop database");
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_export_json_and_csv_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "export_me",
            vec![
                doc! { "name": "Alice", "city": "NYC", "note": "has,comma" },
                doc! { "name": "Bob", "city": "LA" },
            ],
        )
        .await;

        for format in ["json", "csv"] {
            let path = std::env::temp_dir().join(format!(
                "mqlens-it-export-{}.{}",
                uuid::Uuid::new_v4().simple(),
                format
            ));
            let path_str = path.to_string_lossy().to_string();
            let task =
                start_collection_export_impl(&state, &id, &db, "export_me", format, &path_str, None)
                    .await
                    .expect("start real export");
            let finished = wait_for_task(&state, &task.id).await;
            assert_eq!(finished.status, "completed", "export ({format}) should finish");
            assert_eq!(finished.processed, 2);
            let body = std::fs::read_to_string(&path).expect("export file written");
            assert!(body.contains("Alice"));
            if format == "csv" {
                // The comma-containing cell must be quote-escaped.
                assert!(body.contains("\"has,comma\""));
            }
            let _ = std::fs::remove_file(&path);
        }

        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_gridfs_list_upload_download_and_delete_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };

        let src = std::env::temp_dir().join(format!("mqlens-it-gridfs-src-{}.txt", uuid::Uuid::new_v4().simple()));
        let payload = b"hello gridfs integration".to_vec();
        std::fs::write(&src, &payload).expect("write temp upload source");
        let src_str = src.to_string_lossy().to_string();

        let uploaded_id = upload_gridfs_file_impl(
            &state,
            &id,
            &db,
            "uploads",
            &src_str,
            Some("greeting.txt"),
            Some(r#"{"source":"integration-test"}"#),
            None,
            None,
        )
        .await
        .expect("upload gridfs");
        assert!(!uploaded_id.is_empty());

        // list_gridfs_files_impl returns JSON of files; find ours.
        let listed = list_gridfs_files_impl(&state, &id, &db, "uploads")
            .await
            .expect("list gridfs");
        let files: serde_json::Value = serde_json::from_str(&listed).unwrap();
        let arr = files.as_array().expect("files array");
        let entry = arr
            .iter()
            .find(|f| f["filename"] == "greeting.txt")
            .expect("uploaded file listed");
        assert_eq!(entry["length"].as_u64().unwrap(), payload.len() as u64);
        assert_eq!(entry["content_type"].as_str(), Some("text/plain"));
        let file_id_json = entry["id"].as_str().expect("gridfs id is a json string").to_string();

        // Download it back to disk and verify the bytes.
        let dest = std::env::temp_dir().join(format!("mqlens-it-gridfs-{}.bin", uuid::Uuid::new_v4().simple()));
        let dest_str = dest.to_string_lossy().to_string();
        let written = download_gridfs_file_impl(
            &state,
            &id,
            &db,
            "uploads",
            &file_id_json,
            &dest_str,
            Some(payload.len() as u64),
            None,
        )
        .await
        .unwrap_or_else(|e| panic!("download gridfs (id={file_id_json}): {e}"));
        assert_eq!(written, payload.len() as u64);
        let got = std::fs::read(&dest).expect("downloaded file");
        assert_eq!(got, payload);
        let _ = std::fs::remove_file(&dest);

        delete_gridfs_file_impl(&state, &id, &db, "uploads", &file_id_json)
            .await
            .expect("delete gridfs");
        let listed_after = list_gridfs_files_impl(&state, &id, &db, "uploads")
            .await
            .expect("list after delete");
        let after: serde_json::Value = serde_json::from_str(&listed_after).unwrap();
        assert!(
            !after
                .as_array()
                .expect("files array")
                .iter()
                .any(|f| f["filename"] == "greeting.txt"),
            "deleted file should no longer be listed"
        );

        let _ = std::fs::remove_file(&src);
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_analyze_schema_real() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "events",
            vec![
                doc! { "type": "click", "meta": { "x": 1 }, "tags": ["a", "b"] },
                doc! { "type": "view", "count": 3_i64 },
                doc! { "type": "click" },
            ],
        )
        .await;

        let json = analyze_schema_impl(&state, &id, &db, "events", 1000)
            .await
            .expect("real schema analyze");
        let report: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(report["sampled"].as_u64().unwrap() >= 1);
        let fields = report["fields"].as_array().unwrap();
        assert!(
            fields.iter().any(|f| f["path"] == "type"),
            "expected a 'type' field in the inferred schema"
        );
        assert!(
            fields.iter().any(|f| f["path"] == "meta.x"),
            "nested fields should be reported with dotted paths"
        );

        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_copy_collection_real_conflict_modes() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "orders",
            vec![
                doc! { "_id": 1, "amount": 10 },
                doc! { "_id": 2, "amount": 20 },
                doc! { "_id": 3, "amount": 30 },
                doc! { "_id": 4, "amount": 40 },
                doc! { "_id": 5, "amount": 50 },
            ],
        )
        .await;
        // A non-default index so copy_indexes has something to recreate.
        create_index_impl(&state, &id, &db, "orders", "amount_1", r#"{"amount":1}"#, false, false, None)
            .await
            .expect("source index");

        // 1) Merge copy into a fresh target collection (same connection, copies docs + index).
        let task = start_collection_copy_impl(
            &state, &id, &db, "orders", &id, &db, "orders_copy", None, true, "merge".into(),
        )
        .await
        .expect("start collection copy");
        let done = wait_for_task(&state, &task.id).await;
        assert_eq!(done.status, "completed");
        let s = done.summary.as_ref().unwrap();
        assert_eq!(s.documents_copied, 5);
        assert!(s.indexes_created >= 1, "non-_id index should be recreated");
        let copied = count_documents_impl(&state, &id, &db, "orders_copy", "{}").await.unwrap();
        assert_eq!(copied, 5);

        // 2) Preflight now sees the existing target with its doc count (real count path).
        let pf = preflight_copy_impl(
            &state, &id, &db, vec!["orders".into()],
            vec![CopyTargetRef { connection_id: id.clone(), db: db.clone(), collection: "orders_copy".into() }],
        )
        .await
        .expect("preflight");
        assert!(pf.conflicts[0].target_exists);
        assert_eq!(pf.conflicts[0].target_doc_count, 5);

        // 3) Skip mode against the existing target leaves it untouched and reports a skip.
        let skip_task = start_collection_copy_impl(
            &state, &id, &db, "orders", &id, &db, "orders_copy", None, false, "skip".into(),
        )
        .await
        .expect("skip copy");
        let skip_done = wait_for_task(&state, &skip_task.id).await;
        let skip_s = skip_done.summary.as_ref().unwrap();
        assert_eq!(skip_s.collections_copied, 0);
        assert!(skip_s.skipped.iter().any(|n| n == "orders_copy"));

        // 4) Merge against a fully-duplicate target exercises the dup-key retry → all skipped.
        let merge_task = start_collection_copy_impl(
            &state, &id, &db, "orders", &id, &db, "orders_copy", None, false, "merge".into(),
        )
        .await
        .expect("merge copy");
        let merge_done = wait_for_task(&state, &merge_task.id).await;
        let merge_s = merge_done.summary.as_ref().unwrap();
        assert_eq!(merge_s.documents_copied, 0);
        assert_eq!(merge_s.documents_skipped, 5, "all five _ids already exist");

        // 5) Overwrite drops and replaces the target.
        let ow_task = start_collection_copy_impl(
            &state, &id, &db, "orders", &id, &db, "orders_copy", None, false, "overwrite".into(),
        )
        .await
        .expect("overwrite copy");
        let ow_done = wait_for_task(&state, &ow_task.id).await;
        assert_eq!(ow_done.summary.as_ref().unwrap().documents_copied, 5);

        // 6) Filtered copy carries only the matching documents.
        let filt_task = start_collection_copy_impl(
            &state, &id, &db, "orders", &id, &db, "orders_big",
            Some(r#"{"amount":{"$gte":30}}"#.into()), false, "merge".into(),
        )
        .await
        .expect("filtered copy");
        let filt_done = wait_for_task(&state, &filt_task.id).await;
        assert_eq!(filt_done.summary.as_ref().unwrap().documents_copied, 3);

        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_copy_database_real_with_view() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "items",
            vec![doc! { "_id": 1, "qty": 2 }, doc! { "_id": 2, "qty": 8 }],
        )
        .await;
        create_index_impl(&state, &id, &db, "items", "qty_1", r#"{"qty":1}"#, false, false, None)
            .await
            .expect("source index");
        create_view_impl(&state, &id, &db, "big_items", "items", r#"[{"$match":{"qty":{"$gte":5}}}]"#)
            .await
            .expect("source view");

        let target = format!("{}_copy", db);
        let task = start_database_copy_impl(
            &state, &id, &db, &id, &target, None, true, true, "merge".into(),
        )
        .await
        .expect("start database copy");
        let done = wait_for_task(&state, &task.id).await;
        assert_eq!(done.status, "completed");
        let s = done.summary.as_ref().unwrap();
        // The base collection plus the recreated view.
        assert_eq!(s.collections_copied, 2);
        assert_eq!(s.documents_copied, 2);

        // The target db has the collection (with data + index) and the view.
        let cols = list_collections_impl(&state, &id, &target).await.unwrap();
        assert!(cols.iter().any(|c| c.name == "items" && c.collection_type == "collection"));
        assert!(cols.iter().any(|c| c.name == "big_items" && c.collection_type == "view"));
        let idxs = list_indexes_impl(&state, &id, &target, "items").await.unwrap();
        assert!(idxs.iter().any(|i| i.name == "qty_1"), "index should be recreated on target");

        let _ = client_of(&state, &id).database(&target).drop().await;
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_run_connection_test_real_success() {
        use crate::connections::{run_connection_test, PhaseUpdate, TestPhase};
        use std::sync::Mutex;
        let Some(uri) = test_mongo_uri() else {
            return;
        };
        let log: Mutex<Vec<PhaseUpdate>> = Mutex::new(Vec::new());
        let res = run_connection_test(&uri, None, &|u| log.lock().unwrap().push(u)).await;
        assert!(res.is_ok(), "connection test against the real server should pass");
        let ok_phases: Vec<TestPhase> = log
            .lock()
            .unwrap()
            .iter()
            .filter(|u| u.status == "ok")
            .map(|u| u.phase.clone())
            .collect();
        // All four phases (parse, resolve, connect, ping) must report ok.
        assert!(ok_phases.contains(&TestPhase::Parse));
        assert!(ok_phases.contains(&TestPhase::Resolve));
        assert!(ok_phases.contains(&TestPhase::Connect));
        assert!(ok_phases.contains(&TestPhase::Ping));
    }

    #[tokio::test]
    async fn it_set_and_get_validator() {
        let Some((state, id, db)) = connect().await else {
            return;
        };

        let coll = "test_validator_coll";
        create_collection_impl(&state, &id, &db, coll)
            .await
            .expect("create collection");

        let validator_json = r#"{"$jsonSchema": {"type": "object", "properties": {"name": {"type": "string"}}}}"#;
        set_validator_impl(
            &state,
            &id,
            &db,
            coll,
            validator_json,
            "moderate",
            "error",
        )
        .await
        .expect("set validator");

        let opts = get_collection_options_impl(&state, &id, &db, coll)
            .await
            .expect("get collection options");

        assert!(!opts.validator.is_empty(), "validator should not be empty");
        assert_eq!(opts.validation_level, "moderate");
        assert_eq!(opts.validation_action, "error");

        // Verify the returned validator contains the $jsonSchema we set
        let validator_val: serde_json::Value = serde_json::from_str(&opts.validator)
            .expect("validator should be valid JSON");
        assert!(
            validator_val.get("$jsonSchema").is_some(),
            "validator should contain $jsonSchema"
        );

        cleanup(&state, &id, &db).await;
    }

    /// Regression guard for the `bson::to_document` human-readable extended-JSON
    /// invariant: `set_validator_impl` converts the validator JSON via
    /// `mongodb::bson::to_document`, a plain serde bridge — not the extended-JSON-aware
    /// `Bson::try_from` used elsewhere in this crate — so wrapper keys like `$date` are
    /// stored (and later re-serialized by `get_collection_options_impl`) as ordinary
    /// nested documents rather than being parsed into real BSON types. This test proves
    /// that behavior is stable across a get -> re-apply-unchanged -> get cycle: the
    /// `$date` literal must survive untouched every time, not just on the first read.
    #[tokio::test]
    async fn it_validator_bson_types_round_trip() {
        let Some((state, id, db)) = connect().await else {
            return;
        };

        let coll = "test_validator_bson_types_coll";
        create_collection_impl(&state, &id, &db, coll)
            .await
            .expect("create collection");

        let validator_json =
            r#"{"created": {"$gte": {"$date": "2026-01-01T00:00:00Z"}}}"#;
        set_validator_impl(&state, &id, &db, coll, validator_json, "moderate", "error")
            .await
            .expect("set validator with extended-JSON $date literal");

        let opts1 = get_collection_options_impl(&state, &id, &db, coll)
            .await
            .expect("get collection options after initial set");
        assert!(
            opts1.validator.contains("$date"),
            "extended JSON $date wrapper should survive the round trip, got: {}",
            opts1.validator
        );

        // Re-apply the exact string we got back, unchanged.
        set_validator_impl(
            &state,
            &id,
            &db,
            coll,
            &opts1.validator,
            &opts1.validation_level,
            &opts1.validation_action,
        )
        .await
        .expect("re-applying the returned validator unchanged should succeed");

        let opts2 = get_collection_options_impl(&state, &id, &db, coll)
            .await
            .expect("get collection options after re-apply");
        assert!(
            opts2.validator.contains("$date"),
            "extended JSON $date wrapper should still be present after a lossless \
             get -> apply-unchanged -> get cycle, got: {}",
            opts2.validator
        );

        cleanup(&state, &id, &db).await;
    }

    /// Stored sub-documents whose keys look like Extended JSON type wrappers:
    /// one with a sibling key, one on its own.
    fn wrapper_shaped() -> Vec<Document> {
        vec![
            doc! { "_id": 1, "money": { "$numberLong": "7", "other": 1 } },
            doc! { "_id": 2, "when": { "$date": "not a date" } },
        ]
    }

    const WRAPPER_SHAPED_JSON: [&str; 2] = [
        r#"{"_id":1,"money":{"$numberLong":"7","other":1}}"#,
        r#"{"_id":2,"when":{"$date":"not a date"}}"#,
    ];

    // Find and aggregate show such documents as stored, not as the types
    // their keys imitate.
    #[tokio::test]
    async fn it_reads_wrapper_shaped_documents_as_stored() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(&state, &id, &db, "odd", wrapper_shaped()).await;

        let found =
            execute_mql_query_impl(&state, &id, &db, "odd", "{}", r#"{"_id":1}"#, "", 10, 0)
                .await
                .unwrap();
        assert_eq!(found, WRAPPER_SHAPED_JSON);
        let aggregated =
            execute_aggregate_impl(&state, &id, &db, "odd", r#"[{"$sort":{"_id":1}}]"#, false)
                .await
                .unwrap();
        assert_eq!(aggregated, WRAPPER_SHAPED_JSON);

        cleanup(&state, &id, &db).await;
    }

    // An export writes such documents as stored, and schema analysis sees
    // the sub-documents they are.
    #[tokio::test]
    async fn it_exports_and_analyzes_wrapper_shaped_documents_as_stored() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(&state, &id, &db, "odd", wrapper_shaped()).await;

        let path = std::env::temp_dir().join(format!(
            "mqlens-it-odd-{}.json",
            uuid::Uuid::new_v4().simple()
        ));
        let task = start_collection_export_impl(
            &state,
            &id,
            &db,
            "odd",
            "json",
            path.to_str().unwrap(),
            None,
        )
        .await
        .unwrap();
        assert_eq!(wait_for_task(&state, &task.id).await.status, "completed");
        let expected = crate::db::export::format_docs_to_string(
            &wrapper_shaped(),
            "json",
            &crate::db::export::options::ExportOptions::default(),
        )
        .unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        let _ = std::fs::remove_file(&path);

        let json = analyze_schema_impl(&state, &id, &db, "odd", 100)
            .await
            .unwrap();
        let report: serde_json::Value = serde_json::from_str(&json).unwrap();
        let money = report["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["path"] == "money")
            .unwrap();
        assert_eq!(money["types"][0]["type"], "object");

        cleanup(&state, &id, &db).await;
    }

    // A copy writes such documents to the target exactly as they are in the
    // source, instead of the types their keys imitate.
    #[tokio::test]
    async fn it_copies_wrapper_shaped_documents_as_stored() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(&state, &id, &db, "odd", wrapper_shaped()).await;

        let task = start_collection_copy_impl(
            &state,
            &id,
            &db,
            "odd",
            &id,
            &db,
            "odd_copy",
            None,
            false,
            "merge".into(),
        )
        .await
        .unwrap();
        assert_eq!(wait_for_task(&state, &task.id).await.status, "completed");

        use futures::stream::TryStreamExt;
        let copied: Vec<mongodb::bson::RawDocumentBuf> = client_of(&state, &id)
            .database(&db)
            .collection::<mongodb::bson::RawDocumentBuf>("odd_copy")
            .find(doc! {})
            .sort(doc! { "_id": 1 })
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();
        let copied: Vec<Document> = copied
            .iter()
            .map(|raw| Document::try_from(raw.as_ref()).unwrap())
            .collect();
        assert_eq!(copied, wrapper_shaped());

        cleanup(&state, &id, &db).await;
    }

    /// Import `wrapper_shaped()` from a BSON file into `coll` and read back
    /// what was stored, raw.
    async fn import_wrapper_shaped_bson(
        state: &AppState,
        id: &str,
        db: &str,
        coll: &str,
        mode: &str,
    ) -> Vec<Document> {
        let path = std::env::temp_dir().join(format!(
            "mqlens_it_import_{}.bson",
            uuid::Uuid::new_v4().simple()
        ));
        let mut bytes = Vec::new();
        for d in wrapper_shaped() {
            bytes.extend(mongodb::bson::to_vec(&d).unwrap());
        }
        std::fs::write(&path, bytes).unwrap();
        let task = crate::db::import::start_import_task_impl(
            state,
            id,
            db,
            coll,
            crate::db::import::ImportSourceArg {
                path: Some(path.to_string_lossy().to_string()),
                text: None,
            },
            "bson",
            None,
            mode,
        )
        .await
        .unwrap();
        let done = wait_for_task(state, &task.id).await;
        let _ = std::fs::remove_file(&path);
        assert_eq!(done.status, "completed", "{:?}", done.error);

        use futures::stream::TryStreamExt;
        let stored: Vec<mongodb::bson::RawDocumentBuf> = client_of(state, id)
            .database(db)
            .collection::<mongodb::bson::RawDocumentBuf>(coll)
            .find(doc! {})
            .sort(doc! { "_id": 1 })
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();
        stored
            .iter()
            .map(|raw| Document::try_from(raw.as_ref()).unwrap())
            .collect()
    }

    // A BSON import writes such documents exactly as they are in the file.
    #[tokio::test]
    async fn it_imports_wrapper_shaped_bson_documents_as_stored() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        let stored = import_wrapper_shaped_bson(&state, &id, &db, "odd", "skip").await;
        assert_eq!(stored, wrapper_shaped());
        cleanup(&state, &id, &db).await;
    }

    // Update mode replaces existing documents with them exactly, too.
    #[tokio::test]
    async fn it_replaces_with_wrapper_shaped_bson_documents_as_stored() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(&state, &id, &db, "odd", vec![doc! { "_id": 1 }, doc! { "_id": 2 }]).await;
        let stored = import_wrapper_shaped_bson(&state, &id, &db, "odd", "update").await;
        assert_eq!(stored, wrapper_shaped());
        cleanup(&state, &id, &db).await;
    }

    // Editing such a document as JSON would write the type its keys imitate,
    // so the edit is refused and the document stays as stored.
    #[tokio::test]
    async fn it_refuses_to_edit_a_wrapper_shaped_document_as_json() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        seed(
            &state,
            &id,
            &db,
            "odd",
            vec![doc! { "_id": 1, "money": { "$numberLong": "7" }, "name": "Ada" }],
        )
        .await;

        let err = update_document_impl(
            &state,
            &id,
            &db,
            "odd",
            r#"{"_id":1}"#,
            r#"{"_id":1,"money":{"$numberLong":"7"},"name":"Ada"}"#,
            r#"{"_id":1,"money":{"$numberLong":"7"},"name":"Bo"}"#,
            Some("{}"),
        )
        .await
        .unwrap_err();
        assert!(err.contains("Extended JSON"), "{err}");
        let found = execute_mql_query_impl(&state, &id, &db, "odd", "{}", "", "", 10, 0)
            .await
            .unwrap();
        assert_eq!(
            found,
            [r#"{"_id":1,"money":{"$numberLong":"7"},"name":"Ada"}"#]
        );

        cleanup(&state, &id, &db).await;
    }

    // A `$`-prefixed key that no Extended JSON type uses reads back as itself,
    // so it does not stand in the way of editing the document.
    #[tokio::test]
    async fn it_edits_a_document_with_a_dollar_key_that_is_no_type_wrapper() {
        let Some((state, id, db)) = connect().await else {
            return;
        };
        let stored = doc! { "_id": 1, "meta": { "$weird": 1 }, "name": "Ada" };
        seed(&state, &id, &db, "odd", vec![stored]).await;

        let modified = update_document_impl(
            &state,
            &id,
            &db,
            "odd",
            r#"{"_id":1}"#,
            r#"{"_id":1,"meta":{"$weird":1},"name":"Ada"}"#,
            r#"{"_id":1,"meta":{"$weird":1},"name":"Bo"}"#,
            Some("{}"),
        )
        .await
        .unwrap();

        assert_eq!(modified, 1);
        cleanup(&state, &id, &db).await;
    }

    // ---- The embedded shell against a real mongosh (#518, PR #522 review) ----
    //
    // A multi-line script on a local session is staged as a file and run by a
    // single REPL line that load()s it. These pin what that means in a real
    // mongosh: each call below is one Run of the editor, on one live session.
    // They also need MQLENS_TEST_MONGOSH, the mongosh binary to run; CI installs
    // the pinned one.

    use crate::{run_mongosh_command_impl, start_mongosh_session_impl, stop_mongosh_session_impl};

    const FIXTURE: &str = "mqlens_522_fixture";

    /// A live mongosh session on a fresh database, or None to skip.
    async fn shell() -> Option<(AppState, String, String, String)> {
        let Some(mongosh) = std::env::var("MQLENS_TEST_MONGOSH").ok().filter(|s| !s.trim().is_empty())
        else {
            eprintln!("skipping: MQLENS_TEST_MONGOSH is not set");
            return None;
        };
        let (state, id, db) = connect().await?;
        let uri = test_mongo_uri()?;
        let session = start_mongosh_session_impl(&state, &id, &uri, &db, &mongosh, "")
            .await
            .expect("start mongosh")
            .session_id;
        Some((state, id, db, session))
    }

    /// One Run: everything the shell printed, stdout then stderr.
    async fn run(state: &AppState, session: &str, script: &str) -> String {
        let out = run_mongosh_command_impl(state, session, script)
            .await
            .unwrap_or_else(|e| panic!("run {script:?}: {e}"));
        [out.stdout, out.stderr].concat().join("\n")
    }

    /// The _ids now in the fixture collection.
    async fn fixture_ids(state: &AppState, id: &str, db: &str) -> Vec<String> {
        use futures::TryStreamExt as _;
        let docs: Vec<Document> = client_of(state, id)
            .database(db)
            .collection::<Document>(FIXTURE)
            .find(doc! {})
            .await
            .unwrap()
            .try_collect()
            .await
            .unwrap();
        docs.iter().map(|d| d.get("_id").map(|v| v.to_string()).unwrap_or_default()).collect()
    }

    /// The session still answers, on the tab's database.
    async fn assert_usable(state: &AppState, session: &str, db: &str) {
        let out = run(state, session, "db.getName()").await;
        assert!(out.contains(db), "the session no longer answers on {db}: {out}");
    }

    #[tokio::test]
    async fn it_shell_runs_comments_chains_and_repeat_runs_as_one_script() {
        let Some((state, id, db, session)) = shell().await else { return };
        seed(&state, &id, &db, FIXTURE, vec![doc! { "_id": "a", "active": true }]).await;

        // Comments and blank lines are ordinary JavaScript.
        let out = run(&state, &session, "// A leading comment\n\nconst filter = {\n  active: true, // inline comment\n  /* Optional filter:\n  region: \"US\",\n  */\n};\nprintjson(db.mqlens_522_fixture.find(filter).limit(1).toArray());\n// End comment").await;
        assert!(out.contains("_id: 'a'"), "{out}");
        run(&state, &session, "// one\n// two").await;
        assert_usable(&state, &session, &db).await;

        // A chain continued on lines that start with "." (a REPL keyword when
        // fed a line at a time), run twice, re-declaring its const.
        let chain = "const docs = db.mqlens_522_fixture.find({\n  active: true\n})\n.limit(2)\n.toArray();\nprintjson(docs);";
        for _ in 0..2 {
            let out = run(&state, &session, chain).await;
            assert!(out.contains("_id: 'a'") && !out.contains("REPL keyword") && !out.contains("Error"), "{out}");
        }

        // Back-to-back runs each get their own output.
        for (tick, other) in [("first", "second"), ("second", "first")] {
            let out = run(&state, &session, &format!("print(db.getName());\nprint(\"{tick}\");")).await;
            assert!(out.contains(&db) && out.contains(tick) && !out.contains(other), "{out}");
        }

        // What a script printed, and nothing of the REPL's around it.
        let out = run(&state, &session, "print(\"one\");\nprint(\"two\");").await;
        assert_eq!(out, "one\ntwo");
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_shell_runs_none_of_a_script_that_does_not_parse() {
        let Some((state, id, db, session)) = shell().await else { return };

        // A '#' line is not a comment, and a syntax error anywhere means no
        // statement runs: not the ones before it, not the ones after.
        for script in [
            "db.mqlens_522_fixture.insertOne({ _id: \"hash-before\" });\n# this is not a JavaScript comment\ndb.mqlens_522_fixture.insertOne({ _id: \"hash-after\" });",
            "db.mqlens_522_fixture.insertOne({ _id: \"syntax-before\" });\nconst bad = ;\ndb.mqlens_522_fixture.insertOne({ _id: \"syntax-after\" });",
            "db.mqlens_522_fixture.insertOne({ _id: \"brace-before\" });\ndb.mqlens_522_fixture.find({",
        ] {
            let out = run(&state, &session, script).await;
            assert!(out.contains("SyntaxError") && !out.contains("Recoverable"), "{out}");
            assert_usable(&state, &session, &db).await;
        }
        assert!(fixture_ids(&state, &id, &db).await.is_empty(), "a script that failed to parse wrote");
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_shell_stops_a_script_at_its_first_throw() {
        let Some((state, id, db, session)) = shell().await else { return };

        let out = run(&state, &session, "print(\"before\");\nthrow new Error(\"mqlens-522-intentional\");\ndb.mqlens_522_fixture.insertOne({ _id: \"after-throw\" });").await;

        assert!(out.contains("before") && out.contains("mqlens-522-intentional"), "{out}");
        assert!(fixture_ids(&state, &id, &db).await.is_empty(), "the statement after the throw ran");
        assert_usable(&state, &session, &db).await;
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_shell_keeps_the_tab_database_whatever_a_script_does_to_db() {
        let Some((state, id, db, session)) = shell().await else { return };

        for script in [
            "use admin\nprint(db.getName());",
            "db = db.getSiblingDB(\"admin\");\nthrow new Error(\"after the move\");",
            // mongosh refuses these itself, and nothing of ours may fail after it.
            "db = null;\nprint(\"script finished\");",
            "db = { getName: () => \"x\" };\nprint(\"script finished\");",
        ] {
            let out = run(&state, &session, script).await;
            assert!(!out.contains("is not a function") && !out.contains("of null"), "{script:?}: {out}");
            assert_usable(&state, &session, &db).await;
        }
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_shell_quit_ends_the_script_and_keeps_the_session() {
        let Some((state, id, db, session)) = shell().await else { return };

        for quit in ["quit()", "quit(3)", "exit()", "(() => quit())()"] {
            let out = run(&state, &session, &format!("print(\"ending\");\n{quit};\ndb.mqlens_522_fixture.insertOne({{ _id: \"after-quit\" }});")).await;
            assert!(out.contains("ending") && !out.contains("Error"), "{quit}: {out}");
            assert_usable(&state, &session, &db).await;
        }
        assert!(fixture_ids(&state, &id, &db).await.is_empty(), "the statement after quit() ran");

        // And `quit` is the shell's own again afterwards.
        let out = run(&state, &session, "typeof quit.help").await;
        assert!(!out.contains("undefined"), "{out}");
        cleanup(&state, &id, &db).await;
    }

    #[tokio::test]
    async fn it_shell_stop_ends_a_running_script_and_removes_its_staged_file() {
        let Some((state, id, db, session)) = shell().await else { return };
        let state = std::sync::Arc::new(state);
        // Marks this test's staged file apart from any other test's.
        let token = uuid::Uuid::new_v4().simple().to_string();
        let staged = || {
            std::fs::read_dir(std::env::temp_dir())
                .unwrap()
                .filter_map(|e| e.ok())
                .filter(|e| e.file_name().to_string_lossy().starts_with("mqlens-shell-"))
                .filter(|e| std::fs::read_to_string(e.path()).is_ok_and(|s| s.contains(&token)))
                .count()
        };
        let script = format!("print(\"started {token}\");\nsleep(30000);\nprint(\"finished\");");

        let running = {
            let (state, session) = (state.clone(), session.clone());
            tokio::spawn(async move { run_mongosh_command_impl(&state, &session, &script).await })
        };
        let deadline = std::time::Instant::now() + std::time::Duration::from_secs(20);
        while staged() == 0 && std::time::Instant::now() < deadline {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
        }
        assert_eq!(staged(), 1, "the script was never staged");
        stop_mongosh_session_impl(&state, &session).await.unwrap();

        let stopped = tokio::time::timeout(std::time::Duration::from_secs(20), running).await;
        assert!(stopped.expect("Stop did not end the run").unwrap().is_err());
        assert_eq!(staged(), 0, "the stopped run left its staged script behind");
        cleanup(&state, &id, &db).await;
    }

    // Grant and revoke keep the rest of a user's roles; a custom role is
    // created, listed with its privileges, replaced by an update, and dropped.
    // A privilege on anyResource only exists on admin, so the role lives
    // there; the user lives on the test database. Both are dropped at the end.
    #[tokio::test]
    async fn it_role_grants_and_custom_roles_real() {
        use crate::db::users::{
            create_role_impl, create_user_impl, drop_role_impl, drop_user_impl, grant_roles_impl,
            list_custom_roles_impl, list_users_impl, revoke_roles_impl, update_role_impl,
            Privilege, RoleSpec,
        };
        let Some((state, id, db)) = connect().await else {
            return;
        };
        let role = format!("{db}_auditor");
        let spec = |role: &str, db: &str| RoleSpec { role: role.into(), db: db.into() };
        let roles_of = |users: Vec<crate::MongoUser>| {
            let mut roles: Vec<String> = users[0].roles.iter().map(|r| format!("{}@{}", r.role, r.db)).collect();
            roles.sort();
            roles
        };

        let privileges = vec![
            Privilege { resource: serde_json::json!({ "db": db, "collection": "orders" }), actions: vec!["find".into()] },
            Privilege { resource: serde_json::json!({ "anyResource": true }), actions: vec!["listCollections".into()] },
        ];
        create_role_impl(&state, &id, "admin", &role, &privileges, &[spec("read", &db)]).await.unwrap();
        let listed = list_custom_roles_impl(&state, &id, "admin").await.unwrap();
        let created = listed.iter().find(|r| r.role == role).expect("the new role is listed");
        assert_eq!(created.privileges, privileges);
        assert_eq!(created.roles, vec![spec("read", &db)]);

        // Generated per run: no password is written into the source.
        let password = uuid::Uuid::new_v4().simple().to_string();
        create_user_impl(&state, &id, &db, "app", &password, &[spec("read", &db)]).await.unwrap();
        grant_roles_impl(&state, &id, &db, "app", &[spec(&role, "admin")]).await.unwrap();
        let users = list_users_impl(&state, &id, Some(&db)).await.unwrap();
        assert_eq!(roles_of(users), vec![format!("{role}@admin"), format!("read@{db}")]);
        revoke_roles_impl(&state, &id, &db, "app", &[spec("read", &db)]).await.unwrap();
        let users = list_users_impl(&state, &id, Some(&db)).await.unwrap();
        assert_eq!(roles_of(users), vec![format!("{role}@admin")]);

        // An update replaces privileges and inherited roles, the anyResource one included.
        update_role_impl(&state, &id, "admin", &role, &privileges[1..], &[]).await.unwrap();
        let listed = list_custom_roles_impl(&state, &id, "admin").await.unwrap();
        let updated = listed.iter().find(|r| r.role == role).unwrap();
        assert_eq!(updated.privileges, privileges[1..].to_vec());
        assert!(updated.roles.is_empty());

        drop_user_impl(&state, &id, &db, "app").await.unwrap();
        drop_role_impl(&state, &id, "admin", &role).await.unwrap();
        assert!(list_custom_roles_impl(&state, &id, "admin").await.unwrap().iter().all(|r| r.role != role));
        cleanup(&state, &id, &db).await;
    }

    // Every read and bulk write over a filter compares strings as the chosen
    // collation does, so the rows, their count and what a Delete Many removes
    // are one set.
    #[tokio::test]
    async fn it_collation_applies_to_every_query_real() {
        use crate::db::{aggregate::*, documents::*, query::*};
        let Some((state, id, db)) = connect().await else {
            return;
        };
        let docs = ["bob", "BOB", "Alice", "x10", "x9"].map(|n| doc! { "n": n });
        seed(&state, &id, &db, "people", docs.to_vec()).await;
        let c = Some(r#"{"locale":"en","strength":2,"numericOrdering":true}"#);
        let bob = r#"{"n":"Bob"}"#;

        let found = execute_mql_query_collated(&state, &id, &db, "people", bob, "{}", "{}", 10, 0, c);
        assert_eq!(found.await.unwrap().len(), 2);
        let plain = execute_mql_query_impl(&state, &id, &db, "people", bob, "{}", "{}", 10, 0);
        assert_eq!(plain.await.unwrap().len(), 0);

        let xs = r#"{"n":{"$regex":"^x"}}"#;
        let sorted = execute_mql_query_collated(
            &state, &id, &db, "people", xs, r#"{"n":1}"#, r#"{"_id":0}"#, 10, 0, c,
        );
        assert_eq!(sorted.await.unwrap(), [r#"{"n":"x9"}"#, r#"{"n":"x10"}"#]);

        assert_eq!(count_documents_collated(&state, &id, &db, "people", bob, c).await.unwrap(), 2);
        let pipeline = r#"[{"$match":{"n":"Bob"}}]"#;
        let rows = execute_aggregate_collated(&state, &id, &db, "people", pipeline, false, c);
        assert_eq!(rows.await.unwrap().len(), 2);

        let plan = explain_mql_query_collated(&state, &id, &db, "people", bob, c).await.unwrap();
        assert!(plan.contains(r#""strength": 2"#), "{plan}");
        let plan = explain_aggregate_query_collated(&state, &id, &db, "people", pipeline, c);
        let plan = plan.await.unwrap();
        assert!(plan.contains(r#""strength": 2"#), "{plan}");

        let sampled = crate::db::export::sample_export_fields_impl(&state, &id, &db, "people", bob, "", c);
        assert!(sampled.await.unwrap().contains(&"n".to_string()));
        let options = crate::db::export::options::ExportOptions {
            collation: c.map(str::to_string),
            ..Default::default()
        };
        let preview = crate::db::export::preview_export_impl(
            &state, &id, &db, "people", "ndjson", bob, "{}", "{}", "", Some(options),
        );
        assert_eq!(preview.await.unwrap().lines().count(), 2);

        let set = r#"{"$set":{"seen":true}}"#;
        let updated = update_many_collated(&state, &id, &db, "people", bob, set, true, c);
        assert_eq!(updated.await.unwrap(), 2);
        let deleted = delete_many_collated(&state, &id, &db, "people", bob, true, c);
        assert_eq!(deleted.await.unwrap(), 2);
        cleanup(&state, &id, &db).await;
    }
}
