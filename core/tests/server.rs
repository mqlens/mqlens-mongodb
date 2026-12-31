//! Signing in to an MQLens Server the way 1.5 does: beside today's app, and
//! without writing to the files both share.
use mongodb::bson::{bson, doc, Bson, Document};
use mqlens_core::collections::Kind;
use mqlens_core::compare::{self, Choice, Counts, Side, Synced};
use mqlens_core::connect::{Connection, Find};
use mqlens_core::copy::{Copied, Copy, There};
use mqlens_core::dump::{look, Dump, Pick, Restore};
use mqlens_core::export::{Export, Format, Source};
use mqlens_core::generate::parse_template;
use mqlens_core::import::{self, Done, Existing, Import, Input};
use mqlens_core::monitor::Cluster;
use mqlens_core::oidc::{BrowserOpener, OidcError};
use mqlens_core::pipeline::Pipeline;
use mqlens_core::profiles::ConnectionMode;
use mqlens_core::schema::Rules;
use mqlens_core::server::fake::{Env, FakeAdmin, FakeGridFs, FakeWrite, EMAIL, KEY, OIDC_EMAIL, PASSWORD};
use mqlens_core::server::pb::mqlens::v1 as pb;
use mqlens_core::server::pb::mqlens::v1::{
    watch_response::Kind as Sent, IndexInfo, InsertRefusal, WatchResponse, WriteResult,
};
use mqlens_core::server::signed_in::{providers, SignedIn};
use mqlens_core::server::{accounts, session::AccountSession};
use mqlens_core::users::RoleName;
use mqlens_core::watch::Step;
use std::sync::{Arc, Mutex};
use std::time::Duration;

#[tokio::test]
async fn a_password_shows_the_shared_connections() {
    let env = Env::new().await;
    // Today's app is signed in to the same account.
    AccountSession::sign_in(&env.account, PASSWORD, env.store()).await.unwrap();
    accounts::update(&env.path, &KEY, |all| {
        all[0].connection_modes.insert("c1".into(), ConnectionMode::ReadOnly);
        Ok(())
    })
    .unwrap();
    let (before, account) = (std::fs::read(&env.path).unwrap(), env.stored_account());

    let wrong = SignedIn::with_password(&account, "guess").await.err().unwrap();
    assert!(!wrong.contains("guess"), "{wrong}");
    let signed_in = SignedIn::with_password(&account, PASSWORD).await.unwrap();
    assert_eq!(signed_in.email(), EMAIL);
    let shared = signed_in.connections().await.unwrap();
    assert_eq!(shared.len(), 1);
    assert_eq!((shared[0].id.as_str(), shared[0].name.as_str()), ("c1", "Orders"));
    assert_eq!((shared[0].kind.as_str(), shared[0].mode), ("Replica set", ConnectionMode::ReadOnly));
    assert_eq!(shared[0].allows, ["read", "write"]);

    // It goes on after the server forgets the access token.
    env.fake.revoke_access_tokens();
    signed_in.connections().await.unwrap();
    assert_eq!(std::fs::read(&env.path).unwrap(), before);
    assert_eq!(env.fake.with(|fake| fake.live_families()), 2);
    // Signing out ends only this one.
    assert!(signed_in.sign_out().await.unwrap());
    assert!(signed_in.connections().await.is_err());
    assert_eq!(env.fake.with(|fake| fake.live_families()), 1);
    assert_eq!(std::fs::read(&env.path).unwrap(), before);
}

#[tokio::test]
async fn the_browser_signs_in_too() {
    let env = Env::oidc().await;
    env.fake.with(|fake| fake.oidc_state = Some("issued".into()));
    assert!(!providers(&env.account).await.unwrap().is_empty());

    let fake = env.fake.clone();
    let browser: BrowserOpener = Arc::new(move |_: &str| {
        let back = fake.with(|fake| fake.oidc_starts.last().unwrap().redirect_uri.clone());
        tokio::spawn(async move { reqwest::get(format!("{back}?code=idp-code&state=issued")).await });
        Ok(())
    });
    let signed_in = SignedIn::with_browser(&env.account, "okta-id", &browser).await.unwrap();
    assert_eq!(signed_in.email(), OIDC_EMAIL);
    assert_eq!(signed_in.connections().await.unwrap().len(), 1);
    assert_eq!(env.stored_token(), None);

    let closed: BrowserOpener = Arc::new(|_: &str| Err(OidcError::BrowserLaunchFailed));
    let error = SignedIn::with_browser(&env.account, "okta-id", &closed).await.err().unwrap();
    assert!(error.contains(' ') && !error.contains("auth.oidc"), "{error}");
}

/// Signed in, with a server that serves every version this app speaks.
async fn shared(env: &Env) -> (SignedIn, Connection) {
    env.fake.with(|fake| fake.max_api_version = 14);
    let signed_in = SignedIn::with_password(&env.account, PASSWORD).await.unwrap();
    let listed = signed_in.connections().await.unwrap();
    let connection = signed_in.open(&listed[0]).await.unwrap();
    (signed_in, connection)
}

#[tokio::test]
async fn a_shared_connection_is_browsed_and_read() {
    let env = Env::new().await;
    // Extended JSON would take the second for a number.
    let documents =
        vec![doc! { "_id": 1, "n": 2_i64 }, doc! { "_id": 2, "n": { "$numberLong": "7" } }, doc! { "_id": 3 }];
    env.fake.with(|fake| {
        fake.documents = documents.clone();
        fake.batch_size = 1;
        fake.count_result = 3;
    });
    let (_signed_in, connection) = shared(&env).await;
    assert_eq!(connection.databases().await.unwrap(), ["admin", "orders"]);
    let collections = connection.collections("orders").await.unwrap();
    let collections: Vec<_> = collections.iter().map(|c| (c.name.as_str(), c.collection_type.as_str())).collect();
    assert_eq!(
        collections,
        [("customers", "collection"), ("recent", "view"), ("metrics", "timeseries"), ("legacy", "unknown")]
    );

    let query = Find::read("{ n: { $gt: NumberLong(1) } }", "{ n: -1 }", "{ n: 1 }").unwrap();
    let page = connection.find("orders", "customers", &query, 4, 2).await.unwrap();
    assert_eq!((page.documents.as_slice(), page.more), (&documents[..2], true));
    let sent = env.fake.with(|fake| fake.last_find.clone()).unwrap();
    assert_eq!(
        (sent.connection_id.as_str(), sent.database.as_str(), sent.collection.as_str()),
        ("c1", "orders", "customers")
    );
    assert_eq!((sent.skip, sent.limit, sent.raw_bson), (4, 3, true));
    assert_eq!(sent.filter_json, r#"{"n":{"$gt":{"$numberLong":"1"}}}"#);
    assert_eq!(sent.sort_json, r#"{"n":{"$numberInt":"-1"}}"#);
    assert_eq!(sent.projection_json, r#"{"n":{"$numberInt":"1"}}"#);

    let all = Find::read("", "", "").unwrap();
    for (query, estimate) in [(&query, false), (&all, true)] {
        assert_eq!(connection.count("orders", "customers", query).await.unwrap(), 3);
        assert_eq!(env.fake.with(|fake| fake.last_count.clone()).unwrap().estimate_if_unfiltered, estimate);
    }
    assert_eq!(connection.count_exactly("orders", "customers", &all).await.unwrap(), 3);
    assert!(!env.fake.with(|fake| fake.last_count.clone()).unwrap().estimate_if_unfiltered);

    let opened = connection.open_document("orders", "customers", &all, &documents[0]).await.unwrap();
    assert!(opened.text.contains("NumberLong"), "{}", opened.text);
    assert_eq!(env.fake.with(|fake| fake.last_find.clone()).unwrap().limit, 1);
}

/// The server refuses to find in the order of two fields, but takes a pipeline
/// that does.
#[tokio::test]
async fn documents_are_sorted_by_several_fields() {
    let env = Env::new().await;
    env.fake.with(|fake| fake.documents = vec![doc! { "_id": 1 }, doc! { "_id": 2 }, doc! { "_id": 3 }]);
    let (_signed_in, connection) = shared(&env).await;
    let sent = || {
        let sent = env.fake.with(|fake| fake.last_aggregate.take()).expect("a pipeline").pipeline_json;
        Bson::try_from(serde_json::from_str::<serde_json::Value>(&sent).unwrap()).unwrap()
    };

    let query = Find::read("{ n: 7 }", "{ n: -1, _id: 1 }", "{ n: 1 }").unwrap();
    let page = connection.find("orders", "customers", &query, 4, 2).await.unwrap();
    assert_eq!((page.documents.len(), page.more), (2, true));
    let sort = doc! { "$sort": { "n": -1, "_id": 1 } };
    let stages = bson!([
        { "$match": { "n": 7 } },
        sort.clone(),
        { "$skip": 4_i64 },
        { "$limit": 3_i64 },
        { "$project": { "n": 1 } },
    ]);
    assert_eq!(sent(), stages);

    // An empty $project is refused, as is a $limit of nothing.
    let query = Find::read("", "{ n: -1, _id: 1 }", "").unwrap();
    connection.find("orders", "customers", &query, 0, 2).await.unwrap();
    assert_eq!(sent(), bson!([{ "$match": {} }, sort, { "$skip": 0_i64 }, { "$limit": 3_i64 }]));
}

/// The server reads what it is sent as Extended JSON, and would look for the
/// number 7.
#[tokio::test]
async fn a_document_that_would_change_on_the_way_is_not_sent() {
    let env = Env::new().await;
    let (_signed_in, connection) = shared(&env).await;
    let row = doc! { "_id": { "$numberLong": "7" } };
    let all = Find::read("", "", "").unwrap();
    let error = connection.open_document("orders", "customers", &all, &row).await.unwrap_err();
    assert!(error.contains("$numberLong"), "{error}");
    assert_eq!(env.fake.with(|fake| fake.data_calls), 0);
}

#[tokio::test]
async fn a_shared_connection_tells_about_its_collections() {
    let env = Env::new().await;
    env.fake.with(|fake| fake.documents = vec![doc! { "_id": 1, "plan": "Free" }]);
    let (_signed_in, connection) = shared(&env).await;
    let schema = connection.schema("orders", "customers", 50, true).await.unwrap();
    assert_eq!(schema.sampled, 1);
    let sent = env.fake.with(|fake| fake.last_aggregate.clone()).unwrap();
    assert_eq!((sent.pipeline_json.as_str(), sent.raw_bson), (r#"[{"$limit":{"$numberLong":"50"}}]"#, true));

    let indexes = connection.indexes("orders", "customers").await.unwrap();
    let names: Vec<_> = indexes.iter().map(|index| (index.name.as_str(), index.keys.as_str())).collect();
    assert_eq!(names[..2], [("_id_", "_id ↑"), ("z_1_a_-1", "z ↑, a ↓")]);
    let used = connection.index_use("orders", "customers").await.unwrap();
    let kept = env.fake.with(|fake| fake.index_stats.clone());
    assert_eq!(used[&kept[0].name].size, kept[0].size_bytes as u64);

    // As stored, and not as the text beside it says.
    let stored = doc! { "validator": { "n": { "$gt": 1_i64 } }, "validationAction": "warn" };
    env.fake.with(|fake| {
        fake.collection_options.options_bson = mongodb::bson::to_vec(&stored).unwrap().into();
    });
    let rules = connection.rules("orders", "customers").await.unwrap();
    assert!(rules.text.contains(r#"NumberLong("1")"#), "{}", rules.text);
    assert_eq!((rules.level.as_str(), rules.action.as_str()), ("strict", "warn"));
}

#[tokio::test]
async fn pipelines_and_exports_go_through_the_server() {
    let env = Env::new().await;
    env.fake.with(|fake| fake.documents = vec![doc! { "_id": 1 }, doc! { "_id": 2 }]);
    let (_signed_in, connection) = shared(&env).await;
    let pipeline = Pipeline::read("[{ $match: { n: 1 } }]").unwrap();
    let page = connection.aggregate("orders", "customers", &pipeline, false).await.unwrap();
    assert_eq!((page.documents.len(), page.more), (2, false));
    let sent = env.fake.with(|fake| fake.last_aggregate.clone()).unwrap();
    assert_eq!(sent.pipeline_json, r#"[{"$match":{"n":{"$numberInt":"1"}}},{"$limit":{"$numberLong":"1001"}}]"#);

    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("orders.json");
    let source = Source::Find { query: Find::read("", "", "").unwrap(), skip: 0, most: None };
    let export = Export {
        database: "orders".into(),
        collection: "customers".into(),
        source,
        format: Format::Json,
        options: Default::default(),
    };
    assert_eq!(connection.export(&export, &file, &|_| ()).await.unwrap(), 2);
    assert!(std::fs::read_to_string(&file).unwrap().contains("2"));
    // A server that goes away leaves the file as it was.
    env.fake.with(|fake| (fake.find_killed, fake.batch_size) = (true, 1));
    std::fs::write(&file, "before").unwrap();
    connection.export(&export, &file, &|_| ()).await.unwrap_err();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "before");
}

/// Tools that connect themselves take this computer when they get no address.
#[tokio::test]
async fn what_a_server_does_not_do_yet_is_refused() {
    let env = Env::new().await;
    let (_signed_in, connection) = shared(&env).await;
    let connection = Arc::new(connection);
    let refused = |what: &str, done: Result<(), String>| {
        let error = done.expect_err(what);
        assert!(error.contains("through an MQLens Server"), "{what}: {error}");
    };
    let role = RoleName { name: "auditor".into(), database: "admin".into() };
    refused("roles", connection.create_role(&role, "{}").await);
    assert_eq!(env.fake.with(|fake| (fake.data_calls, fake.writes.len())), (0, 0));
}

/// As the server reads what it was sent.
fn read(json: &str) -> Bson {
    Bson::try_from(serde_json::from_str::<serde_json::Value>(json).unwrap()).unwrap()
}

/// The server reads a document to insert or replace into a map, which loses
/// the order of its fields.
#[tokio::test]
async fn documents_are_written_through_the_server() {
    let env = Env::new().await;
    let stored = doc! { "_id": 1, "z": 1, "a": { "y": 1, "b": 2 }, "gone": true, "m": 5_i64 };
    env.fake.with(|fake| fake.documents = vec![stored.clone()]);
    let (_signed_in, connection) = shared(&env).await;
    assert!(!connection.is_read_only());
    let next = || env.fake.with(|fake| fake.writes.pop()).expect("a write");

    connection.insert_document("orders", "customers", "{ z: 1, a: 2 }").await.unwrap();
    let FakeWrite::InsertMany(sent) = next() else { panic!("the way that keeps the order") };
    assert_eq!((sent.database.as_str(), sent.collection.as_str()), ("orders", "customers"));
    let sent = Document::from_reader(&sent.documents_bson[0][..]).unwrap();
    assert_eq!(sent.keys().collect::<Vec<_>>(), ["_id", "z", "a"]);
    let refused = InsertRefusal { index: 0, code: 11000, message: "E11000 duplicate key".into() };
    env.fake.with(|fake| fake.insert_refusals = vec![refused]);
    let error = connection.insert_document("orders", "customers", "{ _id: 1 }").await.unwrap_err();
    assert_eq!(error, "The server refused this: E11000 duplicate key");
    next();

    // Only what differs is sent, for the rest to stay where it is.
    let all = Find::read("", "", "").unwrap();
    let opened = connection.open_document("orders", "customers", &all, &stored).await.unwrap();
    let edited = "{ _id: 1, z: 1, a: { b: 2, y: 1 }, m: 5, n: null }";
    connection.save_document("orders", "customers", &opened, edited).await.unwrap();
    let FakeWrite::Update(sent) = next() else { panic!("an update") };
    let unchanged = doc! { "_id": { "$eq": 1 }, "$expr": { "$eq": ["$$ROOT", { "$literal": stored.clone() }] } };
    assert_eq!(read(&sent.filter_json), Bson::Document(unchanged));
    let changes = doc! { "$set": { "a": { "b": 2, "y": 1 }, "m": 5, "n": null }, "$unset": { "gone": "" } };
    assert_eq!(read(&sent.update_json), Bson::Document(changes));
    // Nothing to save.
    connection.save_document("orders", "customers", &opened, &opened.text).await.unwrap();
    for (edited, why) in [
        ("{ _id: 1, a: { y: 1, b: 2 }, z: 1 }", "order"),
        ("{ _id: 1, z: 1, 'a.b': 1 }", "a.b"),
        ("{ _id: 1, z: 1, $a: 1 }", "$a"),
    ] {
        let error = connection.save_document("orders", "customers", &opened, edited).await.unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    assert!(env.fake.with(|fake| fake.writes.is_empty()));
    env.fake.with(|fake| fake.write_result = Default::default());
    let error = connection.save_document("orders", "customers", &opened, "{ _id: 1 }").await.unwrap_err();
    assert!(error.contains("changed by someone else"), "{error}");
    env.fake.with(|fake| fake.documents.clear());
    let error = connection.save_document("orders", "customers", &opened, "{ _id: 1 }").await.unwrap_err();
    assert!(error.contains("was deleted"), "{error}");
    let error = connection.delete_document("orders", "customers", &opened).await.unwrap_err();
    assert!(error.contains("already deleted"), "{error}");
    let FakeWrite::Delete(sent) = next() else { panic!("a delete") };
    assert_eq!(read(&sent.filter_json), Bson::Document(doc! { "_id": { "$eq": 1 } }));

    env.fake.with(|fake| {
        fake.writes.clear();
        fake.write_result = WriteResult { matched_count: 9, modified_count: 4, deleted_count: 3, ..Default::default() }
    });
    let query = Find::read("{ n: 7 }", "", "").unwrap();
    let update = "{ $set: { a: 1 } }";
    assert_eq!(connection.update_many("orders", "customers", &query, update, false).await.unwrap(), 4);
    let FakeWrite::UpdateMany(sent) = next() else { panic!("an update of many") };
    assert_eq!(read(&sent.filter_json), Bson::Document(doc! { "n": 7 }));
    assert_eq!(read(&sent.update_json), Bson::Document(doc! { "$set": { "a": 1 } }));
    let stages = connection.update_many("orders", "customers", &query, "[{ $set: { a: 1 } }]", false).await;
    assert!(stages.unwrap_err().contains("list of stages"));
    assert_eq!(connection.delete_many("orders", "customers", &query, false).await.unwrap(), 3);
    let FakeWrite::DeleteMany(sent) = next() else { panic!("a delete of many") };
    assert_eq!(read(&sent.filter_json), Bson::Document(doc! { "n": 7 }));

    let writes = Pipeline::read(r#"[{ $out: "copy" }]"#).unwrap();
    let page = connection.aggregate("orders", "customers", &writes, false).await.unwrap();
    assert!(page.documents.is_empty());
    let sent = env.fake.with(|fake| fake.last_aggregate.take()).unwrap();
    assert_eq!(read(&sent.pipeline_json), bson!([{ "$out": "copy" }]));
}

#[tokio::test]
async fn structure_is_changed_through_the_server() {
    let env = Env::new().await;
    env.fake.with(|fake| fake.connections[0].op_classes.push("ddl".into()));
    let (_signed_in, connection) = shared(&env).await;
    assert!(connection.may_shape());
    let next = || env.fake.with(|fake| fake.writes.pop()).expect("a write");

    connection.create_collection("orders", "new", &Kind::Standard, "").await.unwrap();
    let FakeWrite::CreateCollection(sent) = next() else { panic!("a collection") };
    assert_eq!((sent.database.as_str(), sent.collection.as_str()), ("orders", "new"));
    let capped = Kind::Capped { bytes: 1, documents: None };
    for (kind, order) in [(&capped, ""), (&Kind::Standard, "{ locale: 'en' }")] {
        let error = connection.create_collection("orders", "new", kind, order).await.unwrap_err();
        assert!(error.contains("standard collections"), "{error}");
    }
    let error = connection.create_collection("orders", "customers", &Kind::Standard, "").await.unwrap_err();
    assert!(error.contains("already has"), "{error}");

    connection.create_view("orders", "big", "customers", "[{ $match: { n: 1 } }]").await.unwrap();
    let FakeWrite::CreateView(sent) = next() else { panic!("a view") };
    assert_eq!((sent.view.as_str(), sent.view_on.as_str()), ("big", "customers"));
    assert_eq!(read(&sent.pipeline_json), bson!([{ "$match": { "n": 1 } }]));

    connection.rename_collection("orders", "customers", "people", false).await.unwrap();
    let FakeWrite::RenameCollection(sent) = next() else { panic!("another name") };
    assert_eq!((sent.collection.as_str(), sent.new_name.as_str()), ("customers", "people"));
    connection.drop_collection("orders", "customers", false).await.unwrap();
    let FakeWrite::DropCollection(sent) = next() else { panic!("a drop") };
    assert_eq!(sent.collection, "customers");
    connection.drop_database("orders", false).await.unwrap();
    let FakeWrite::DropDatabase(sent) = next() else { panic!("a drop") };
    assert_eq!(sent.database, "orders");
    let error = connection.rename_database("orders", "sales", false).await.unwrap_err();
    assert!(error.contains("recent"), "{error}");
    env.fake.with(|fake| fake.collections.retain(|held| held.name == "customers"));
    connection.rename_database("orders", "sales", false).await.unwrap();
    let FakeWrite::RenameDatabase(sent) = next() else { panic!("another name") };
    assert_eq!((sent.database.as_str(), sent.new_name.as_str(), sent.drop_source), ("orders", "sales", true));

    env.fake.with(|fake| {
        (fake.coll_stats.count, fake.coll_stats.nindexes) = (1, 2);
        (fake.db_stats.collections, fake.db_stats.objects) = (3, 1);
    });
    assert_eq!(connection.held("orders", Some("customers")).await.unwrap(), "1 document and 2 indexes");
    assert_eq!(connection.held("orders", None).await.unwrap(), "3 collections with 1 document");

    let name = connection.create_index("orders", "customers", "{ key: { w: 1, b: -1 }, hidden: true }").await.unwrap();
    assert_eq!(name, "w_1_b_-1");
    let FakeWrite::CreateIndex(sent) = next() else { panic!("an index") };
    let spec = doc! { "key": { "w": 1, "b": -1 }, "hidden": true, "name": &name };
    assert_eq!(Document::from_reader(&sent.spec_bson[..]).unwrap(), spec);
    env.fake.with(|fake| {
        fake.indexes = vec![IndexInfo { name: "z_1".into(), keys_json: r#"{"z":1}"#.into(), ..Default::default() }]
    });
    let error = connection.create_index("orders", "customers", "{ key: { z: 1 } }").await.unwrap_err();
    assert_eq!(error, "This index already exists.");
    env.fake.with(|fake| fake.writes.clear());
    connection.drop_index("orders", "customers", "z_1").await.unwrap();
    let FakeWrite::DropIndex(sent) = next() else { panic!("a drop") };
    assert_eq!(sent.name, "z_1");
    assert!(connection.hide_index("orders", "customers", "z_1", true).await.is_err());

    let rules = Rules { text: "{ n: { $gt: 1 } }".into(), level: "moderate".into(), action: "warn".into() };
    connection.set_rules("orders", "customers", &rules).await.unwrap();
    let FakeWrite::SetValidator(sent) = next() else { panic!("rules") };
    assert_eq!(read(&sent.validator), Bson::Document(doc! { "n": { "$gt": 1 } }));
    assert_eq!((sent.validation_level.as_str(), sent.validation_action.as_str()), ("moderate", "warn"));
    assert!(env.fake.with(|fake| fake.writes.is_empty()));
}

/// The role comes from the server, and the mode from this computer.
#[tokio::test]
async fn a_role_or_mode_keeps_writes_away() {
    for (role, mode, writes) in [
        (&["read"][..], ConnectionMode::Normal, false),
        (&["read", "write"], ConnectionMode::Normal, true),
        (&["read", "write", "ddl"], ConnectionMode::ReadOnly, false),
    ] {
        let env = Env::new().await;
        env.fake.with(|fake| fake.connections[0].op_classes = role.iter().map(|class| class.to_string()).collect());
        env.fake.with(|fake| fake.max_api_version = 14);
        let signed_in = SignedIn::with_password(&env.account, PASSWORD).await.unwrap();
        let mut listed = signed_in.connections().await.unwrap();
        listed[0].mode = mode;
        let connection = signed_in.open(&listed[0]).await.unwrap();
        assert_eq!((connection.is_read_only(), connection.may_shape()), (!writes, false), "{role:?}");
        let inserted = connection.insert_document("orders", "customers", "{ a: 1 }").await;
        assert_eq!(inserted.is_ok(), writes, "{inserted:?}");
        let dropped = connection.drop_collection("orders", "customers", true).await.unwrap_err();
        let why = if mode == ConnectionMode::ReadOnly { "read-only" } else { "role" };
        assert!(dropped.contains(why), "{dropped}");
        assert_eq!(env.fake.with(|fake| fake.writes.len()), usize::from(writes));
    }
}

#[tokio::test]
async fn a_connection_that_is_no_longer_shared_does_not_open() {
    let env = Env::new().await;
    let signed_in = SignedIn::with_password(&env.account, PASSWORD).await.unwrap();
    let listed = signed_in.connections().await.unwrap();
    env.fake.with(|fake| fake.min_api_version = 99);
    let newer = signed_in.open(&listed[0]).await.err().unwrap();
    assert!(newer.contains("Update this app"), "{newer}");
    env.fake.with(|fake| fake.connections.clear());
    let gone = signed_in.open(&listed[0]).await.err().unwrap();
    assert!(gone.contains("no longer shared"), "{gone}");
}

/// The connection with this in its name, on a server at `MQLENS_TEST_SERVER`.
async fn real(name: &str) -> Option<(SignedIn, Connection)> {
    let Ok(url) = std::env::var("MQLENS_TEST_SERVER") else { return None };
    let account = accounts::ServerAccountInput {
        name: "Real".into(),
        url,
        tenant: "acme".into(),
        email: "owner@acme.test".into(),
        allow_insecure_http: true,
        ..Default::default()
    };
    let signed_in = SignedIn::with_password(&account.into_account().unwrap(), "fixture-password").await.unwrap();
    let listed = signed_in.connections().await.unwrap();
    let listed = listed.iter().find(|shared| shared.name.contains(name)).unwrap();
    let connection = signed_in.open(listed).await.unwrap();
    Some((signed_in, connection))
}

#[tokio::test]
async fn a_real_server_runs_the_shell() {
    let Some((_signed_in, connection)) = real("production").await else { return };
    let shell = connection.shell("", "shop").await.unwrap();
    let said = Mutex::new(Vec::new());
    let say = |line| said.lock().unwrap().push(line);
    let script = "print(db.getName())\ndb.orders.find().limit(2)";
    let ran = shell.run(script, None, &say).await.unwrap();
    assert_eq!((ran.page.unwrap().documents.len(), ran.database), (2, "shop".into()));
    assert_eq!(said.lock().unwrap()[1..], ["shop"]);
    // One that went on would be one of the 16 a server allows.
    for _ in 0..18 {
        let shell = connection.shell("", "shop").await.unwrap();
        let (ran, _) = tokio::join!(shell.run("while (true) sleep(50)", None, &|_| {}), async {
            tokio::time::sleep(Duration::from_millis(100)).await;
            shell.stop();
        });
        assert_eq!(ran.unwrap_err(), "The shell was stopped.");
        tokio::time::sleep(Duration::from_millis(100)).await;
    }
}

/// What the stand-in cannot tell. Needs a server at `MQLENS_TEST_SERVER` with
/// the tenant `acme`, and `owner@acme.test`, who may do everything.
#[tokio::test]
async fn a_real_server_does_what_this_app_asks() {
    let Some((_signed_in, connection)) = real("production").await else { return };
    let database = format!("mqlens_core_server_{}", std::process::id());
    let (database, people) = (database.as_str(), "people");
    connection.create_collection(database, people, &Kind::Standard, "").await.unwrap();

    // The fields keep their order, whoever sends them.
    for id in 1..=9 {
        let text = format!("{{ _id: {id}, z: 1, b: {{ y: 1, a: 2 }}, m: NumberLong(5), gone: 1, a: [2, 1] }}");
        connection.insert_document(database, people, &text).await.unwrap();
    }
    let error = connection.insert_document(database, people, "{ _id: 1 }").await.unwrap_err();
    assert!(error.contains("duplicate key"), "{error}");
    let sorted = Find::read("{ _id: { $lt: 9 } }", "{ z: 1, _id: -1 }", "").unwrap();
    let page = connection.find(database, people, &sorted, 1, 3).await.unwrap();
    let ids: Vec<_> = page.documents.iter().map(|found| found.get_i32("_id").unwrap()).collect();
    assert_eq!((ids.as_slice(), page.more), (&[7, 6, 5][..], true));
    for document in &page.documents {
        assert_eq!(document.keys().collect::<Vec<_>>(), ["_id", "z", "b", "m", "gone", "a"]);
        let opened = connection.open_document(database, people, &sorted, document).await.unwrap();
        let edited = opened.text.replace("  gone: 1,\n", "").replace("z: 1", "z: \"new\"").replace("y: 1", "y: 3");
        connection.save_document(database, people, &opened, &edited).await.unwrap();
        let saved = connection.open_document(database, people, &sorted, document).await.unwrap();
        assert_eq!(saved.text, edited);
        let late = format!("{{ _id: {} }}", document.get_i32("_id").unwrap());
        let late = connection.save_document(database, people, &opened, &late);
        assert!(late.await.unwrap_err().contains("changed by someone else"));
    }

    let some = Find::read("{ _id: { $lte: 3 } }", "", "").unwrap();
    assert_eq!(connection.update_many(database, people, &some, "{ $set: { z: 9 } }", false).await.unwrap(), 3);
    assert_eq!(connection.delete_many(database, people, &some, false).await.unwrap(), 3);
    let all = Find::read("", "", "").unwrap();
    let nine = connection.open_document(database, people, &all, &doc! { "_id": 9 }).await.unwrap();
    connection.delete_document(database, people, &nine).await.unwrap();
    assert!(connection.delete_document(database, people, &nine).await.is_err());
    assert_eq!(connection.count_exactly(database, people, &all).await.unwrap(), 5);
    let writes = Pipeline::read(r#"[{ $match: { _id: 4 } }, { $out: "copy" }]"#).unwrap();
    connection.aggregate(database, people, &writes, false).await.unwrap();
    assert_eq!(connection.count_exactly(database, "copy", &all).await.unwrap(), 1);

    let index = "{ key: { z: 1, a: -1 }, partialFilterExpression: { z: { $gt: 1 } }, unique: true }";
    assert_eq!(connection.create_index(database, "copy", index).await.unwrap(), "z_1_a_-1");
    assert!(connection.create_index(database, "copy", index).await.unwrap_err().contains("already exists"));
    let indexes = connection.indexes(database, "copy").await.unwrap();
    assert_eq!((indexes[1].keys.as_str(), indexes[1].properties.len()), ("z ↑, a ↓", 2));
    connection.drop_index(database, "copy", "z_1_a_-1").await.unwrap();
    assert_eq!(connection.indexes(database, "copy").await.unwrap().len(), 1);
    let rules = Rules { text: "{ z: { $gt: 5 } }".into(), level: "moderate".into(), action: "error".into() };
    connection.set_rules(database, "copy", &rules).await.unwrap();
    let kept = connection.rules(database, "copy").await.unwrap();
    assert_eq!((kept.level.as_str(), kept.action.as_str()), ("moderate", "error"));
    assert!(kept.text.contains("$gt"), "{}", kept.text);
    assert!(connection.insert_document(database, "copy", "{ z: 1 }").await.unwrap_err().contains("validation"));

    assert_eq!(connection.held(database, Some(people)).await.unwrap(), "5 documents and 1 index");
    connection.rename_collection(database, "copy", "other", false).await.unwrap();
    let other = format!("{database}_b");
    connection.rename_database(database, &other, false).await.unwrap();
    connection.create_view(&other, "view", people, "[{ $sort: { z: 1, _id: -1 } }, { $limit: 1 }]").await.unwrap();
    assert_eq!(connection.count_exactly(&other, "view", &all).await.unwrap(), 1);
    let mut held: Vec<_> = connection.collections(&other).await.unwrap().into_iter().map(|held| held.name).collect();
    held.retain(|name| name != "system.views");
    held.sort();
    assert_eq!(held, ["other", people, "view"]);
    connection.drop_collection(&other, "view", false).await.unwrap();
    connection.drop_database(&other, false).await.unwrap();
    let left = connection.databases().await.unwrap();
    assert!(!left.iter().any(|name| name.starts_with(database)), "{left:?}");
}

#[tokio::test]
async fn files_go_through_the_server() {
    let env = Env::new().await;
    let file = |id: i32, name: &str| doc! { "_id": id, "filename": name, "length": 3_i64 };
    env.fake.with(|fake| {
        fake.gridfs_files = vec![file(1, "b.pdf"), file(2, "A.pdf"), file(3, "a.txt")];
        fake.gridfs_content = b"hello, files".to_vec();
        fake.write_result = WriteResult { matched_count: 1, modified_count: 1, ..Default::default() };
    });
    let (_signed_in, connection) = shared(&env).await;
    let (files, more) = connection.files("orders", "fs", ".PDF").await.unwrap();
    let names: Vec<_> = files.iter().map(|file| file.name.as_str()).collect();
    assert_eq!((names, more), (vec!["A.pdf", "b.pdf"], false));

    let folder = tempfile::tempdir().unwrap();
    let (from, to) = (folder.path().join("report.pdf"), folder.path().join("to"));
    let bytes: Vec<u8> = (0..700_000_u32).map(|number| number as u8).collect();
    std::fs::write(&from, &bytes).unwrap();
    let seen = std::sync::Mutex::new(Vec::new());
    let progress = |size| seen.lock().unwrap().push(size);
    connection.upload("orders", "fs", &from, "report.pdf", "{ of: 2026 }", &progress).await.unwrap();
    let (first, sent) = env.fake.with(|fake| fake.uploads.pop()).unwrap();
    assert_eq!((first.filename.as_str(), first.content_type.as_str()), ("report.pdf", "application/pdf"));
    assert_eq!(read(&first.metadata_json), bson!({ "of": 2026 }));
    assert!(sent == bytes);
    assert_eq!(seen.lock().unwrap().last(), Some(&700_000));
    // One that never answers is given up.
    env.fake.with(|fake| fake.upload_delay = std::time::Duration::from_secs(60));
    let error = connection.upload("orders", "fs", &from, "report.pdf", "", &|_| ()).await.unwrap_err();
    assert!(error.contains("stopped answering"), "{error}");

    connection.download("orders", "fs", &files[0], &to, &|_| ()).await.unwrap();
    assert_eq!(std::fs::read(&to).unwrap(), b"hello, files");
    connection.delete_file("orders", "fs", &files[0]).await.unwrap();
    let asked = env.fake.with(|fake| fake.gridfs_requests.clone());
    let [FakeGridFs::Download(one), FakeGridFs::Delete(other)] = asked.as_slice() else { panic!("{asked:?}") };
    assert_eq!(one.file_id_ejson, other.file_id_ejson);
    assert_eq!(read(&one.file_id_ejson), bson!({ "_id": 2 }));
    connection.rename_file("orders", "fs", &files[0], "c.pdf").await.unwrap();
    let written = env.fake.with(|fake| fake.writes.pop());
    let Some(FakeWrite::Update(renamed)) = written else { panic!("{written:?}") };
    assert_eq!(renamed.collection, "fs.files");
    assert_eq!(read(&renamed.update_json), bson!({ "$set": { "filename": "c.pdf" } }));
}

#[tokio::test]
async fn changes_are_followed_through_the_server() {
    let env = Env::new().await;
    let event = |kind: &str, token: &str| {
        let event = doc! {
            "_id": { "_data": token }, "operationType": kind,
            "ns": { "db": "orders", "coll": "customers" }, "documentKey": { "_id": 7 },
            // As someone stored it.
            "fullDocument": { "_id": 7, "n": { "$numberLong": "7" } },
        };
        WatchResponse { kind: Some(Sent::Event(bytes(event).into())) }
    };
    env.fake.with(|fake| {
        fake.watch_opening = bytes(doc! { "_data": "t0" });
        let moved = WatchResponse { kind: Some(Sent::ResumeToken(bytes(doc! { "_data": "t2" }).into())) };
        fake.watch_messages = vec![event("insert", "t1"), moved, event("delete", "t3")];
        fake.documents = vec![doc! { "_id": 7, "n": 8 }];
    });
    let (_signed_in, connection) = shared(&env).await;
    let mut watch = connection.watch(Some("orders"), None, &["insert"], None).await.unwrap();
    assert!(watch.position().is_some());
    let Step::Change(change) = watch.next().await.unwrap() else { panic!() };
    assert_eq!((change.label.as_str(), change.collection.as_str()), ("Insert", "customers"));
    assert!(change.text.contains(r#"$numberLong"#), "{}", change.text);
    assert_eq!(connection.changed_document(&change).await.unwrap().unwrap(), "{\n  _id: 7,\n  n: 8\n}");
    assert!(matches!(watch.next().await.unwrap(), Step::Nothing));
    let from = watch.position();

    // The place to go on from may be a change of another kind, which a server
    // that leaves those out would not find.
    let mut watch = connection.watch(Some("orders"), None, &["delete"], from).await.unwrap();
    assert!(matches!(watch.next().await.unwrap(), Step::Nothing));
    assert!(matches!(watch.next().await.unwrap(), Step::Nothing));
    let Step::Change(change) = watch.next().await.unwrap() else { panic!() };
    assert_eq!(change.kind, "delete");
    let asked = env.fake.with(|fake| fake.watches.clone());
    assert_eq!(
        (asked[0].database.as_str(), asked[0].operation_types.as_slice()),
        ("orders", &["insert".to_string()][..])
    );
    assert!(asked[0].resume_after.is_empty() && asked[1].operation_types.is_empty());
    assert_eq!(asked[1].resume_after, bytes(doc! { "_data": "t2" }));

    // It may not know the place yet.
    env.fake.with(|fake| fake.watch_opening = Vec::new());
    let mut watch = connection.watch(None, None, &[], None).await.unwrap();
    assert!(watch.position().is_none());
    assert!(matches!(watch.next().await.unwrap(), Step::Change(_)));
    assert!(watch.position().is_some());
}

#[tokio::test]
async fn the_monitor_reads_through_the_server() {
    let env = Env::new().await;
    env.fake.with(|fake| {
        fake.connections[0].op_classes = ["read", "write", "ddl", "admin"].map(String::from).to_vec();
        fake.server_status = pb::ServerStatusResponse {
            version: "8.0.4".into(),
            uptime_seconds: 125.,
            connections: Some(pb::ServerConnections { current: 5, available: 95, total_created: 9 }),
            opcounters: Some(pb::OpCounters { insert: 3, ..Default::default() }),
            cache: Some(pb::CacheStats { bytes_in_cache: 10, max_bytes: 20, dirty_bytes: 0 }),
            repl_set: Some("rs0".into()),
            ..Default::default()
        };
        let member = |name: &str, state: &str, health| pb::ReplSetMember {
            name: name.into(),
            state_str: state.into(),
            health,
            optime_date_ms: 9000,
            ..Default::default()
        };
        let mut second = member("b", "SECONDARY", 1);
        (second.optime_date_ms, second.ping_ms) = (4000, Some(3));
        fake.repl_set_status = pb::ReplSetStatusResponse {
            is_replica_set: true,
            cluster_type: "replicaSet".into(),
            set: "rs0".into(),
            members: vec![member("a", "PRIMARY", 1), second, member("c", "", 0)],
            ..Default::default()
        };
        let operation = |opid: &str, command: &str| pb::CurrentOp {
            opid: opid.into(),
            op: "command".into(),
            ns: "orders.customers".into(),
            secs_running: 4,
            client: "10.0.0.7:50000".into(),
            command: command.into(),
            ..Default::default()
        };
        fake.current_ops = vec![
            operation("shard:7", r#"{"find":"customers","filter":{"n":1},"lsid":{}}"#),
            // The server cuts it.
            operation("8", r#"{"find":"customers","filt"#),
            operation("9", r#"{"currentOp":1,"active":true}"#),
            operation("10", r#"{"hello":1,"maxAwaitTimeMS":10000}"#),
        ];
        let kept = |millis, ns: &str, command: &str| pb::ProfileEntry {
            op: "query".into(),
            ns: ns.into(),
            millis,
            ts_ms: 1000,
            plan_summary: "COLLSCAN".into(),
            command: command.into(),
        };
        fake.profile = vec![
            kept(20, "orders.customers", r#"{"find":"customers","filter":{"n":1}}"#),
            kept(30, "orders.customers", r#"{"find":"customers","filter":{"n":2}}"#),
            kept(99, "orders.system.profile", r#"{"find":"system.profile"}"#),
        ];
        fake.profiling_status = pb::ProfilingStatus { level: 1, slow_ms: 100 };
    });
    let (_signed_in, connection) = shared(&env).await;
    let status = connection.status().await.unwrap();
    assert_eq!(
        (status.version.as_str(), status.set.as_deref(), status.up.as_str()),
        ("8.0.4", Some("rs0"), "2 min 5 s")
    );
    // It does not tell how many are active.
    assert_eq!((status.open, status.most, status.active, status.cache), (5, 100, None, Some((10, 20))));
    env.fake.with(|fake| fake.server_status.opcounters.as_mut().unwrap().insert = 5);
    tokio::time::sleep(std::time::Duration::from_millis(20)).await;
    assert!(connection.status().await.unwrap().since(&status).unwrap().insert > 0.);

    let Cluster::Set { name, members } = connection.cluster().await.unwrap() else { panic!() };
    assert_eq!((name.as_str(), members.len()), ("rs0", 3));
    assert_eq!((members[1].behind, members[1].ping, members[2].reachable), (Some(5.), Some(3), false));
    env.fake.with(|fake| {
        fake.repl_set_status = pb::ReplSetStatusResponse { cluster_type: "sharded".into(), ..Default::default() }
    });
    assert_eq!(connection.cluster().await.unwrap(), Cluster::Sharded);

    let (operations, all) = connection.operations().await.unwrap();
    assert_eq!((operations.len(), all), (2, true));
    let first = &operations[0];
    assert_eq!((first.id.as_str(), first.kind.as_str(), first.running.as_str()), ("shard:7", "Find", "4.0 s"));
    assert!(first.text.contains("n: 1") && !first.text.contains("lsid"), "{}", first.text);
    assert!(operations[1].text.contains(r#""filt"#), "{}", operations[1].text);
    assert_eq!(operations[1].kind, "Find");
    connection.stop_operation(first).await.unwrap();

    assert_eq!(connection.profiling("orders").await.unwrap().slow, 100);
    connection.set_profiling("orders", 2, 50).await.unwrap();
    let shapes = connection.profiled("orders").await.unwrap();
    assert_eq!(shapes.len(), 1);
    assert_eq!((shapes[0].count, shapes[0].total, shapes[0].shape.as_str()), (2, 50, "{ n: ? }"));
    let asked = env.fake.with(|fake| std::mem::take(&mut fake.admin_calls));
    let [FakeAdmin::KillOp(stop), FakeAdmin::SetProfilingLevel(set), FakeAdmin::ReadProfile(_)] = asked.as_slice()
    else {
        panic!("{asked:?}")
    };
    assert_eq!((stop.opid.as_str(), set.level, set.slow_ms), ("shard:7", 2, 50));
}

#[tokio::test]
async fn users_are_managed_through_the_server() {
    let env = Env::new().await;
    env.fake.with(|fake| {
        fake.connections[0].op_classes = ["read", "write", "ddl", "admin"].map(String::from).to_vec();
        let role = |role: &str, db: &str| pb::RoleSpec { role: role.into(), db: db.into() };
        fake.users = vec![pb::DeploymentUser {
            user: "ada".into(),
            db: "admin".into(),
            roles: vec![role("read", "orders")],
            mechanisms: vec!["SCRAM-SHA-256".into()],
        }];
        let role = |role: &str, is_builtin| pb::DeploymentRole { role: role.into(), db: "admin".into(), is_builtin };
        fake.roles = vec![role("root", true), role("__system", true), role("auditor", false)];
        fake.databases = vec!["admin".into()];
    });
    let (_signed_in, connection) = shared(&env).await;
    assert!(connection.may_manage() && connection.may_look_into());
    let access = connection.access().await.unwrap();
    assert_eq!((access.users[0].name.as_str(), access.users[0].methods.len(), &access.unread), ("ada", 1, &None));
    assert_eq!(access.users[0].roles[0].to_string(), "read on orders");
    assert!(access.roles.iter().all(|role| role.name.name == "auditor"), "{:?}", access.roles);
    assert_eq!(access.roles_of("admin").last().unwrap(), "root");

    let ada = &access.users[0];
    connection.create_user("orders", "bo", "fixture-word", &ada.roles).await.unwrap();
    connection.change_user(ada, "", &[]).await.unwrap();
    connection.change_user(ada, "fixture-other", &ada.roles).await.unwrap();
    connection.drop_user(ada).await.unwrap();
    let error = connection.create_user("$external", "bo", "", &[]).await.unwrap_err();
    assert!(error.contains("signs in elsewhere"), "{error}");
    let asked = env.fake.with(|fake| std::mem::take(&mut fake.admin_calls));
    let [FakeAdmin::CreateUser(new), FakeAdmin::UpdateUser(roles), FakeAdmin::UpdateUser(word), FakeAdmin::DropUser(gone)] =
        asked.as_slice()
    else {
        panic!("{}", asked.len())
    };
    assert_eq!((new.database.as_str(), new.password.as_str(), new.roles.len()), ("orders", "fixture-word", 1));
    assert_eq!((roles.replace_roles, roles.roles.len(), &roles.password), (true, 0, &None));
    assert_eq!((word.replace_roles, word.password.as_deref()), (false, Some("fixture-other")));
    assert_eq!(gone.username, "ada");

    // With another role nothing is sent.
    env.fake.with(|fake| fake.connections[0].op_classes = vec!["read".into(), "write".into()]);
    let (_signed_in, connection) = shared(&env).await;
    assert!(!connection.may_manage() && !connection.may_look_into());
    let error = connection.drop_user(ada).await.unwrap_err();
    assert!(error.contains("role"), "{error}");
    connection.set_profiling("orders", 0, 100).await.unwrap_err();
    assert!(env.fake.with(|fake| fake.admin_calls.is_empty()));
}

/// Needs a replica set too.
#[tokio::test]
async fn a_real_server_keeps_files_and_tells_what_goes_on() {
    let Some((_signed_in, connection)) = real("replica set").await else { return };
    let database = format!("mqlens_core_server_more_{}", std::process::id());
    let database = database.as_str();
    connection.create_collection(database, "people", &Kind::Standard, "").await.unwrap();

    let folder = tempfile::tempdir().unwrap();
    let (from, to) = (folder.path().join("from"), folder.path().join("to"));
    let bytes: Vec<u8> = (0..3_000_000_u32).map(|number| (number % 251) as u8).collect();
    std::fs::write(&from, &bytes).unwrap();
    connection.upload(database, "fs", &from, "report.pdf", "{ z: 1, a: 2 }", &|_| ()).await.unwrap();
    // One that is broken off leaves nothing.
    {
        let (tell, begun) = (tokio::sync::Notify::new(), std::sync::atomic::AtomicU64::new(0));
        let progress = |sent| {
            begun.store(sent, std::sync::atomic::Ordering::SeqCst);
            if sent > 1_000_000 {
                tell.notify_one();
            }
        };
        let upload = connection.upload(database, "fs", &from, "broken", "", &progress);
        tokio::select! { biased; _ = tell.notified() => {}, _ = upload => panic!("too fast") }
    }
    let (files, _) = connection.files(database, "fs", "").await.unwrap();
    assert_eq!(files.len(), 1);
    assert_eq!((files[0].size, files[0].kind.as_str()), (3_000_000, "application/pdf"));
    assert!(files[0].text.contains("z: 1, a: 2"), "{}", files[0].text);
    let all = Find::read("", "", "").unwrap();
    let mut left = 0;
    for _ in 0..50 {
        left = connection.count_exactly(database, "fs.chunks", &all).await.unwrap();
        if left == 12 {
            break;
        }
        tokio::time::sleep(std::time::Duration::from_millis(100)).await;
    }
    assert_eq!(left, 12);
    connection.rename_file(database, "fs", &files[0], "other").await.unwrap();
    connection.download(database, "fs", &files[0], &to, &|_| ()).await.unwrap();
    assert!(std::fs::read(&to).unwrap() == bytes);
    assert_eq!(connection.files(database, "fs", "OTH").await.unwrap().0.len(), 1);
    connection.delete_file(database, "fs", &files[0]).await.unwrap();
    connection.download(database, "fs", &files[0], &to, &|_| ()).await.unwrap_err();
    assert!(std::fs::read(&to).unwrap() == bytes);

    async fn change(watch: &mut mqlens_core::watch::Watch) -> String {
        loop {
            match watch.next().await.unwrap() {
                Step::Change(change) => return format!("{} {}", change.label, change.document),
                Step::Nothing => {}
                Step::Over => return "Over".into(),
            }
        }
    }
    let mut watch = connection.watch(Some(database), Some("people"), &["insert"], None).await.unwrap();
    connection.insert_document(database, "people", "{ _id: 1 }").await.unwrap();
    assert_eq!(change(&mut watch).await, "Insert 1");
    let from = watch.position();
    drop(watch);
    connection.insert_document(database, "people", "{ _id: 2 }").await.unwrap();
    let two = connection.open_document(database, "people", &all, &doc! { "_id": 2 }).await.unwrap();
    connection.delete_document(database, "people", &two).await.unwrap();
    let mut watch = connection.watch(Some(database), Some("people"), &["delete"], from).await.unwrap();
    assert_eq!(change(&mut watch).await, "Delete 2");
    let mut watch = connection.watch(Some(database), Some("people"), &[], None).await.unwrap();
    connection.drop_collection(database, "people", false).await.unwrap();
    assert_eq!(change(&mut watch).await, "Drop ");
    assert_eq!(change(&mut watch).await, "Invalidate ");
    assert_eq!(change(&mut watch).await, "Over");

    let status = connection.status().await.unwrap();
    assert!(status.open > 0 && status.set.is_some() && status.cache.is_some());
    let Cluster::Set { members, .. } = connection.cluster().await.unwrap() else { panic!() };
    assert_eq!(members[0].state, "Primary");
    let (operations, _) = connection.operations().await.unwrap();
    assert!(operations.iter().all(|operation| !operation.text.contains("currentOp")), "{operations:?}");
    connection.create_collection(database, "slow", &Kind::Standard, "").await.unwrap();
    let before = connection.profiling(database).await.unwrap();
    connection.set_profiling(database, 2, before.slow).await.unwrap();
    let query = Find::read("{ n: 7 }", "", "").unwrap();
    connection.find(database, "slow", &query, 0, 5).await.unwrap();
    let shapes = connection.profiled(database).await.unwrap();
    connection.set_profiling(database, 0, before.slow).await.unwrap();
    assert!(shapes.iter().any(|shape| shape.shape == "{ n: ? }" && shape.collection == "slow"), "{shapes:?}");

    let read = [RoleName { name: "read".into(), database: database.into() }];
    connection.create_user(database, "bo", "fixture-word", &read).await.unwrap();
    let access = connection.access().await.unwrap();
    let bo = access.users.iter().find(|user| user.name == "bo" && user.database == database).unwrap();
    assert_eq!(bo.roles, read);
    assert!(access.roles_of(database).contains(&"readWrite".to_string()));
    connection.change_user(bo, "", &[]).await.unwrap();
    connection.drop_user(bo).await.unwrap();
    connection.drop_database(database, false).await.unwrap();
}

fn import(text: &str) -> Import {
    Import { input: Input::Text(text.into()), format: import::Format::Json, columns: Default::default() }
}

fn bytes(document: Document) -> Vec<u8> {
    mongodb::bson::to_vec(&document).unwrap()
}

/// What was sent to be stored, by the collection it is for.
fn sent(env: &Env) -> Vec<(String, Vec<Document>)> {
    let writes = env.fake.with(|fake| std::mem::take(&mut fake.writes));
    let batch = |write| match write {
        FakeWrite::InsertMany(batch) => {
            let read = |bytes: &prost::bytes::Bytes| mongodb::bson::from_slice(bytes).unwrap();
            Some((batch.collection, batch.documents_bson.iter().map(read).collect()))
        }
        _ => None,
    };
    writes.into_iter().filter_map(batch).collect()
}

#[tokio::test]
async fn documents_are_imported_and_generated_through_the_server() {
    let env = Env::new().await;
    env.fake.with(|fake| fake.max_api_version = 14);
    let (_signed_in, connection) = shared(&env).await;
    let three = import(r#"[{"_id": 1, "z": 1, "a": 2}, {"_id": 2, "z": 1, "a": 2}, {"_id": 3}]"#);
    let run = |import: Import, existing| {
        let connection = &connection;
        async move { connection.import("orders", "customers", &import, existing, true, &|_| ()).await }
    };
    let done = run(three.clone(), Existing::Stop).await.unwrap();
    assert_eq!(done, Done { added: 3, ..Default::default() });
    let all = vec![doc! { "_id": 1, "z": 1, "a": 2 }, doc! { "_id": 2, "z": 1, "a": 2 }, doc! { "_id": 3 }];
    assert_eq!(sent(&env), [("customers".into(), all)]);

    // The second is there already.
    let message = "E11000 duplicate key error collection: orders.customers index: _id_ dup key: { _id: 2 }".to_string();
    env.fake.with(|fake| {
        fake.insert_refusals = vec![InsertRefusal { index: 1, code: 11000, message }];
        fake.documents = vec![doc! { "_id": 2, "z": 5, "gone": 1 }];
        fake.write_result = WriteResult { matched_count: 1, modified_count: 1, ..Default::default() };
    });
    let done = run(three.clone(), Existing::Skip).await.unwrap();
    assert_eq!(done, Done { added: 2, skipped: 1, ..Default::default() });
    let error = run(three.clone(), Existing::Stop).await.unwrap_err();
    assert_eq!(error, "A document with the _id 2 is there already. 2 documents were imported before that.");
    let done = run(three.clone(), Existing::Replace).await.unwrap();
    assert_eq!(done, Done { added: 2, replaced: 1, ..Default::default() });
    let last = env.fake.with(|fake| std::mem::take(&mut fake.writes).pop());
    let Some(FakeWrite::Update(update)) = last else { panic!("{last:?}") };
    assert_eq!(read(&update.update_json), bson!({ "$set": { "z": 1, "a": 2 }, "$unset": { "gone": "" } }));
    // Gone or changed in the meantime.
    env.fake.with(|fake| fake.write_result = WriteResult::default());
    let error = run(three.clone(), Existing::Replace).await.unwrap_err();
    assert!(error.contains("changed by someone else"), "{error}");
    env.fake.with(|fake| {
        fake.insert_refusals = vec![InsertRefusal { index: 0, code: 121, message: "Document failed validation".into() }]
    });
    let error = run(three.clone(), Existing::Skip).await.unwrap_err();
    assert!(error.starts_with("The server refused this: Document failed validation. 2 documents"), "{error}");

    // Large ones do not go all at once, and each refusal is of the right one.
    let large = "x".repeat(3_000_000);
    let text = format!(r#"{{"_id": 1, "v": "{large}"}}{{"_id": 2, "v": "{large}"}}{{"_id": 3}}"#);
    env.fake.with(|fake| {
        fake.writes.clear();
        let message = "index: _id_ dup key".into();
        fake.insert_refusals = vec![InsertRefusal { index: 1, code: 11000, message }];
    });
    let done = run(import(&text), Existing::Skip).await.unwrap();
    assert_eq!(done, Done { added: 2, skipped: 1, ..Default::default() });
    let kept = env.fake.with(|fake| fake.writes.clone());
    let error = run(import(&text), Existing::Stop).await.unwrap_err();
    assert!(error.starts_with("A document with the _id 3 is there already."), "{error}");
    env.fake.with(|fake| fake.writes = kept);
    let ids = |batch: &(String, Vec<Document>)| batch.1.iter().map(|one| one.get_i32("_id").unwrap()).collect();
    let batches: Vec<Vec<i32>> = sent(&env).iter().map(ids).collect();
    assert_eq!(batches, [vec![1], vec![2, 3]]);

    env.fake.with(|fake| fake.insert_refusals.clear());
    let template = parse_template(r#"{ "n": { "$int": { "min": 1, "max": 5 } } }"#).unwrap();
    assert_eq!(connection.generate("orders", "customers", &template, 700, 1, &|_| ()).await.unwrap(), 700);
    let sizes: Vec<_> = sent(&env).iter().map(|batch| batch.1.len()).collect();
    assert_eq!(sizes, [500, 200]);

    env.fake.with(|fake| fake.connections[0].op_classes = vec!["read".into()]);
    let (_signed_in, connection) = shared(&env).await;
    let error = connection.import("orders", "customers", &three, Existing::Skip, true, &|_| ()).await.unwrap_err();
    assert!(error.contains("Your role"), "{error}");
    let error = connection.generate("orders", "customers", &template, 1, 1, &|_| ()).await.unwrap_err();
    assert!(error.contains("Your role"), "{error}");
    assert!(env.fake.with(|fake| fake.writes.is_empty()));
}

fn copies(names: &[(&str, &str)], there: There) -> Copy {
    let names = names.iter().map(|(from, to)| (from.to_string(), to.to_string())).collect();
    Copy { names, there, indexes: true, filter: Document::new() }
}

/// What the stand-in was asked to change, in words.
fn acts(env: &Env) -> Vec<String> {
    let writes = env.fake.with(|fake| std::mem::take(&mut fake.writes));
    let word = |write| match write {
        FakeWrite::CreateCollection(one) => format!("create {}", one.collection),
        FakeWrite::InsertMany(one) => format!("add {} to {}", one.documents_bson.len(), one.collection),
        FakeWrite::CreateIndex(one) => format!("index {}", one.collection),
        FakeWrite::SetValidator(one) => format!("rules of {} {}", one.collection, one.validation_level),
        FakeWrite::RenameCollection(one) => format!("rename {} to {}", one.collection, one.new_name),
        FakeWrite::DropCollection(one) => format!("drop {}", one.collection),
        FakeWrite::CreateView(one) => format!("view {} of {}", one.view, one.view_on),
        other => format!("{other:?}"),
    };
    // A name made up on the way has a new end each time.
    let tidy = |text: String| {
        let words = text.split(' ').map(|word| match word.strip_prefix("tmp_mqlens_") {
            Some(rest) => rest.split('_').next().unwrap_or_default(),
            None => word,
        });
        words.collect::<Vec<_>>().join(" ")
    };
    writes.into_iter().map(word).map(tidy).collect()
}

#[tokio::test]
async fn collections_are_copied_through_the_server() {
    let (env, other) = (Env::new().await, Env::new().await);
    let all = || vec!["read".to_string(), "write".into(), "ddl".into()];
    other.fake.with(|fake| {
        fake.max_api_version = 14;
        fake.connections[0].op_classes = all();
    });
    env.fake.with(|fake| {
        fake.max_api_version = 14;
        fake.documents = vec![doc! { "_id": 1, "z": 1, "a": 2 }, doc! { "_id": 2 }];
        let options = doc! { "validator": { "z": 1 }, "validationLevel": "moderate", "validationAction": "warn" };
        fake.collection_options.options_bson = bytes(options).into();
        let index = |name: &str, keys: Document| IndexInfo {
            name: name.into(),
            spec_bson: bytes(doc! { "v": 2, "key": keys, "name": name }).into(),
            ..Default::default()
        };
        fake.indexes = vec![index("_id_", doc! { "_id": 1 }), index("z_1", doc! { "z": 1 })];
    });
    let (_signed_in, connection) = shared(&env).await;
    let (_there, target) = shared(&other).await;
    let run = |copy: Copy| {
        let (connection, target) = (&connection, &target);
        async move { connection.copy("orders", target, "sales", &copy, true, &|_| ()).await.unwrap() }
    };
    let done = run(copies(&[("customers", "new")], There::Keep)).await;
    assert_eq!(done, Copied { collections: 1, added: 2, indexes: 1, ..Default::default() });
    // Documents may be older than the rules, so these come last.
    assert_eq!(acts(&other), ["create new", "add 2 to new", "index new", "rules of new moderate"]);

    // What is replaced is there until all of the new one is.
    let done = run(copies(&[("customers", "customers")], There::Replace)).await;
    assert_eq!((done.collections, done.failed), (1, vec![]));
    assert_eq!(
        acts(&other),
        [
            "create copy",
            "add 2 to copy",
            "index copy",
            "rules of copy moderate",
            "rename customers to old",
            "rename copy to customers",
            "drop old",
        ]
    );
    other
        .fake
        .with(|fake| fake.insert_refusals = vec![InsertRefusal { index: 0, code: 121, message: "too large".into() }]);
    let done = run(copies(&[("customers", "customers")], There::Replace)).await;
    assert!(done.failed[0].1.contains("too large"), "{done:?}");
    assert_eq!(acts(&other), ["create copy", "add 2 to copy", "drop copy"]);
    other.fake.with(|fake| fake.insert_refusals.clear());

    // What a server cannot make is not made as something else.
    let options = |options: Document| {
        env.fake.with(|fake| fake.collection_options.options_bson = bytes(options).into());
    };
    options(doc! { "capped": true, "size": 4096 });
    let done = run(copies(&[("customers", "new")], There::Keep)).await;
    assert!(done.failed[0].1.contains("capped"), "{done:?}");
    options(doc! { "viewOn": "customers", "pipeline": [], "collation": { "locale": "sv" } });
    let view = env.fake.with(|fake| {
        let is_view = |one: &&pb::CollectionInfo| one.r#type == "view";
        fake.collections.iter().find(is_view).unwrap().name.clone()
    });
    let done = run(copies(&[(&view, "new")], There::Keep)).await;
    assert!(done.failed[0].1.contains("collation"), "{done:?}");
    assert!(acts(&other).is_empty());
    options(doc! { "viewOn": "customers", "pipeline": [{ "$limit": 1 }] });
    let done = run(copies(&[(&view, "new")], There::Keep)).await;
    assert_eq!((done.collections, acts(&other)), (1, vec!["view new of customers".to_string()]));

    // Writing documents is not enough to make a collection.
    other.fake.with(|fake| fake.connections[0].op_classes = vec!["read".into(), "write".into()]);
    let (_there, target) = shared(&other).await;
    let copy = copies(&[("customers", "new")], There::Keep);
    let done = connection.copy("orders", &target, "sales", &copy, true, &|_| ()).await.unwrap();
    assert!(done.failed[0].1.contains("Your role"), "{done:?}");
    // Nor an index, and that is not needed to add documents.
    let copy = copies(&[("customers", "customers")], There::Keep);
    let done = connection.copy("orders", &target, "sales", &copy, true, &|_| ()).await.unwrap();
    assert!(done.failed[0].1.contains("Copy it without its indexes"), "{done:?}");
    let copy = Copy { indexes: false, ..copy };
    let done = connection.copy("orders", &target, "sales", &copy, true, &|_| ()).await.unwrap();
    assert_eq!((done.added, acts(&other)), (2, vec!["add 2 to customers".to_string()]));
}

/// Between a server and a deployment reached without one, which is at
/// `MQLENS_TEST_MONGO_URI`, both ways.
#[tokio::test]
async fn a_real_server_imports_and_copies() {
    let Some((_signed_in, there)) = real("production").await else { return };
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else { return };
    let profile = serde_json::json!({ "id": "p", "name": "Here", "uri": uri, "tag": null, "color": null });
    let here = Connection::open(&serde_json::from_value(profile).unwrap(), Arc::new(|_| Ok(()))).await.unwrap();
    // They may be the same deployment.
    let [from, to, back] = ["a", "b", "c"].map(|end| format!("mqlens_core_copy_{end}_{}", std::process::id()));
    let (from, to, back) = (from.as_str(), to.as_str(), back.as_str());
    let run = |import: Import, existing| {
        let there = &there;
        async move { there.import(from, "people", &import, existing, true, &|_| ()).await }
    };
    let lines: String =
        (0..1200).map(|id| format!(r#"{{"_id": {id}, "z": 1, "b": {{"y": 1, "a": 2}}, "a": 2}}"#)).collect();
    assert_eq!(run(import(&lines), Existing::Stop).await.unwrap().added, 1200);
    let some = import(r#"{"_id": 1199, "z": 2, "a": 3} {"_id": 1200, "z": 1}"#);
    let done = run(some.clone(), Existing::Skip).await.unwrap();
    assert_eq!((done.added, done.skipped), (1, 1));
    let done = run(some.clone(), Existing::Replace).await.unwrap();
    assert_eq!((done.added, done.replaced), (0, 2));
    assert!(run(some, Existing::Stop).await.unwrap_err().contains("is there already"));
    let whole = Find::read("{ _id: 1199 }", "", "").unwrap();
    let page = there.find(from, "people", &whole, 0, 1).await.unwrap();
    assert_eq!(page.documents, [doc! { "_id": 1199, "z": 2, "a": 3 }]);
    assert_eq!(page.documents[0].keys().collect::<Vec<_>>(), ["_id", "z", "a"]);

    there.create_index(from, "people", "{ key: { z: 1 }, sparse: true }").await.unwrap();
    there.create_index(from, "people", "{ key: { a: 1 }, name: \"mine\" }").await.unwrap();
    let rules = Rules { text: "{ z: { $gt: 1 } }".into(), level: "strict".into(), action: "error".into() };
    there.set_rules(from, "people", &rules).await.unwrap();
    there.create_view(from, "view", "people", "[{ $match: { z: 2 } }]").await.unwrap();
    let all = Find::read("", "{ _id: 1 }", "").unwrap();
    let both = [("people", "people"), ("view", "view")];
    let same = async |connection: &Connection, database: &str, name: &str| {
        for (name, copied) in [("people", name), ("view", "view")] {
            let one = there.find(from, name, &all, 0, 2000).await.unwrap().documents;
            assert_eq!(connection.find(database, copied, &all, 0, 2000).await.unwrap().documents, one);
        }
        let mut found: Vec<_> =
            connection.indexes(database, name).await.unwrap().into_iter().map(|one| one.name).collect();
        found.sort();
        assert_eq!(found, ["_id_", "mine", "z_1"]);
        assert_eq!(
            connection.rules(database, name).await.unwrap().text,
            there.rules(from, "people").await.unwrap().text
        );
    };
    // To here, back to there beside the first, and over what is there.
    let done = there.copy(from, &here, to, &copies(&both, There::Keep), true, &|_| ()).await.unwrap();
    assert_eq!(done, Copied { collections: 2, added: 1201, indexes: 2, ..Default::default() });
    same(&here, to, "people").await;
    let done = here.copy(to, &there, back, &copies(&both, There::Keep), true, &|_| ()).await.unwrap();
    assert_eq!(done, Copied { collections: 2, added: 1201, indexes: 2, ..Default::default() });
    same(&there, back, "people").await;
    // Its own indexes stay, and what is alike is no failure.
    there.drop_index(back, "people", "mine").await.unwrap();
    there.create_index(back, "people", "{ key: { a: 1 }, name: \"other\" }").await.unwrap();
    // MongoDB asks these before it sees that a document is there.
    there.set_rules(back, "people", &Rules { text: "{}".into(), ..rules.clone() }).await.unwrap();
    let people = [("people", "people")];
    let done = here.copy(to, &there, back, &copies(&people, There::Keep), true, &|_| ()).await.unwrap();
    assert_eq!(done, Copied { collections: 1, kept: 1201, ..Default::default() });
    let done = here.copy(to, &there, back, &copies(&people, There::Replace), true, &|_| ()).await.unwrap();
    assert_eq!(done, Copied { collections: 1, added: 1201, indexes: 2, ..Default::default() });
    same(&there, back, "people").await;
    let mut held: Vec<_> = there.collections(back).await.unwrap().into_iter().map(|held| held.name).collect();
    held.retain(|name| name != "system.views");
    held.sort();
    assert_eq!(held, ["people", "view"]);
    for (connection, database) in [(&there, from), (&there, back), (&here, to)] {
        connection.drop_database(database, true).await.unwrap();
    }
}

fn side(connection: &Arc<Connection>, database: &str, collection: &str) -> Side {
    Side { connection: connection.clone(), database: database.into(), collection: collection.into() }
}

fn by_id(source: Side, target: Side) -> compare::Request {
    compare::Request { source, target, key: "_id".into(), filter: Document::new(), ignore: Vec::new() }
}

fn everything() -> Choice {
    Choice { insert: true, update: true, delete: true, ..Default::default() }
}

#[tokio::test]
async fn collections_are_compared_through_the_server() {
    let (env, other) = (Env::new().await, Env::new().await);
    let old = doc! { "_id": 2, "z": 1, "gone": 1, "a": { "x": 1, "y": 2 } };
    env.fake.with(|fake| {
        fake.max_api_version = 14;
        // It gives all it has, whatever is asked for.
        fake.documents = vec![doc! { "_id": 2, "new": 1, "a": { "y": 3, "x": 1 }, "z": 1 }];
    });
    other.fake.with(|fake| {
        fake.max_api_version = 14;
        fake.documents = vec![old.clone()];
        fake.write_result =
            WriteResult { matched_count: 1, before_bson: bytes(old.clone()).into(), ..Default::default() };
    });
    let ((_here, source), (_there, target)) = (shared(&env).await, shared(&other).await);
    let (source, target) = (Arc::new(source), Arc::new(target));
    let compared = async |target: &Arc<Connection>| {
        let request = by_id(side(&source, "orders", "customers"), side(target, "sales", "customers"));
        Arc::new(compare::compare(request, &|_| ()).await.unwrap())
    };
    let found = compared(&target).await;
    assert_eq!((found.counts.same, found.counts.changed, found.differences.len()), (0, 1, 1));
    assert_eq!(found.differences[0].fields(), ["new", "a.y", "gone"]);

    let done = found.clone().sync(&everything(), true, &|_| ()).await.unwrap();
    assert_eq!(done, Synced { updated: 1, ..Default::default() });
    let next = || other.fake.with(|fake| fake.writes.pop());
    let Some(FakeWrite::Update(sent)) = next() else { panic!("an update") };
    let exact = doc! { "_id": { "$eq": 2 }, "$expr": { "$eq": ["$$ROOT", { "$literal": old.clone() }] } };
    assert_eq!(read(&sent.filter_json), Bson::Document(exact));
    // The order of fields is no difference, so they stay where they are.
    let update = doc! { "$set": { "a": { "x": 1, "y": 3 }, "new": 1 }, "$unset": { "gone": "" } };
    assert_eq!(read(&sent.update_json), Bson::Document(update));

    // MongoDB also finds 1.0 for 1. That is another version, and is put back.
    let newer = doc! { "_id": 2, "z": 1.0, "gone": 1, "a": { "x": 1, "y": 2 } };
    other.fake.with(|fake| fake.write_result.before_bson = bytes(newer).into());
    let done = found.clone().sync(&everything(), true, &|_| ()).await.unwrap();
    assert_eq!(done, Synced { skipped: 1, ..Default::default() });
    let Some(FakeWrite::Update(sent)) = next() else { panic!("an update back") };
    let back = doc! { "$set": { "z": 1.0, "gone": 1, "a": { "x": 1, "y": 2 } }, "$unset": { "new": "" } };
    assert_eq!(read(&sent.update_json), Bson::Document(back));
    next();
    // Changed since.
    other.fake.with(|fake| fake.write_result = WriteResult::default());
    let done = found.clone().sync(&everything(), true, &|_| ()).await.unwrap();
    assert_eq!(done, Synced { skipped: 1, ..Default::default() });
    next();

    // An older server does not say which version it wrote over.
    other.fake.with(|fake| fake.max_api_version = 13);
    let signed_in = SignedIn::with_password(&other.account, PASSWORD).await.unwrap();
    let older = signed_in.open(&signed_in.connections().await.unwrap()[0]).await.unwrap();
    let error = compared(&Arc::new(older)).await.sync(&everything(), true, &|_| ()).await.unwrap_err();
    assert!(error.contains("too old"), "{error}");
    other.fake.with(|fake| fake.connections[0].op_classes = vec!["read".into()]);
    let (_there, reads) = shared(&other).await;
    let error = compared(&Arc::new(reads)).await.sync(&everything(), true, &|_| ()).await.unwrap_err();
    assert!(error.contains("Your role"), "{error}");
    assert!(next().is_none());
}

#[tokio::test]
async fn a_real_server_compares() {
    let Some((_signed_in, there)) = real("production").await else { return };
    let there = Arc::new(there);
    let database = format!("mqlens_core_server_compare_{}", std::process::id());
    let database = database.as_str();
    let fill = async |name: &str, text: String| {
        there.import(database, name, &import(&text), Existing::Stop, true, &|_| ()).await.unwrap();
    };
    // 0 to 99 are to be added, 300 to 399 to go, and of the others some differ.
    let one = |id: i32, v: i32| format!(r#"{{"_id": {id}, "z": {v}, "b": {{"y": 1, "a": 2}}, "a": 2}}"#);
    fill("source", (0..300).map(|id| one(id, 1)).collect()).await;
    let other = |id: i32| match id % 10 {
        0 => format!(r#"{{"_id": {id}, "z": 2, "gone": 1, "a": 2}}"#),
        // The order alone is no difference.
        1 => format!(r#"{{"_id": {id}, "a": 2, "z": 1, "b": {{"a": 2, "y": 1}}}}"#),
        _ => one(id, 1),
    };
    fill("target", (100..400).map(other).collect()).await;
    let run = async || {
        let request = by_id(side(&there, database, "source"), side(&there, database, "target"));
        Arc::new(compare::compare(request, &|_| ()).await.unwrap())
    };
    let found = run().await;
    let counts = Counts { added: 100, changed: 20, removed: 100, same: 180, cut: false };
    assert_eq!(found.counts, counts);
    // One was changed in the meantime, and is left alone.
    let some = Find::read("{ _id: 110 }", "", "").unwrap();
    there.update_many(database, "target", &some, "{ $set: { z: 7 } }", true).await.unwrap();
    let done = found.sync(&everything(), true, &|_| ()).await.unwrap();
    assert_eq!(done, Synced { inserted: 100, updated: 19, deleted: 100, skipped: 1, ..Default::default() });
    let found = run().await;
    assert_eq!(found.counts, Counts { changed: 1, same: 299, ..Default::default() });

    // What MongoDB refuses is told, and nothing is deleted then.
    let rules = Rules { text: "{ z: { $gt: 5 } }".into(), level: "strict".into(), action: "error".into() };
    there.set_rules(database, "target", &rules).await.unwrap();
    fill("source", one(500, 1)).await;
    let some = Find::read("{ _id: 5 }", "", "").unwrap();
    there.delete_many(database, "source", &some, true).await.unwrap();
    let done = run().await.sync(&everything(), true, &|_| ()).await.unwrap();
    assert_eq!((done.failed, done.skipped, done.deleted, done.held), (2, 1, 0, true), "{done:?}");
    let by_key = compare::Request {
        key: "a".into(),
        ..by_id(side(&there, database, "source"), side(&there, database, "target"))
    };
    let error = compare::compare(by_key, &|_| ()).await.err().unwrap();
    assert!(error.contains("share the same"), "{error}");
    there.drop_database(database, true).await.unwrap();
}

fn task(state: &str, error: &str) -> pb::Task {
    pb::Task { state: state.into(), error: error.into(), ..Default::default() }
}

fn part(path: &str, data: &[u8]) -> pb::ArtifactChunk {
    pb::ArtifactChunk { path: path.into(), data: data.to_vec().into() }
}

/// Waits until the server was told to do `calls`, which may go on by itself.
async fn told(env: &Env, calls: &[&str]) {
    for _ in 0..200 {
        if env.fake.with(|fake| fake.task_calls == calls) {
            return;
        }
        tokio::time::sleep(std::time::Duration::from_millis(10)).await;
    }
    panic!("{:?}", env.fake.with(|fake| fake.task_calls.clone()));
}

#[tokio::test]
async fn a_dump_is_made_by_the_server_and_fetched() {
    let env = Env::new().await;
    env.fake.with(|fake| {
        fake.task_updates = vec![task("running", ""), task("completed", "")];
        fake.artifact = vec![part("dump.archive", b"one "), part("dump.archive", b"two")];
    });
    let (_signed_in, connection) = shared(&env).await;
    let folder = tempfile::tempdir().unwrap();
    let left = || {
        let left = std::fs::read_dir(folder.path()).unwrap().map(|file| file.unwrap().file_name());
        let mut left: Vec<_> = left.map(|name| name.into_string().unwrap()).collect();
        left.sort();
        left
    };
    let file = folder.path().join("a.archive");
    std::fs::write(&file, "before").unwrap();
    let what = Dump {
        database: "shop".into(),
        collection: "orders".into(),
        query: " {\"_id\": 1} ".into(),
        to: file.clone(),
        archive: true,
        gzip: true,
        ..Dump::default()
    };
    // The server does not tell how many documents.
    assert_eq!(connection.dump("", &what, &|_| ()).await, Ok(None));
    assert_eq!(std::fs::read(&file).unwrap(), b"one two");
    let asked = pb::StartDumpRequest {
        connection_id: "c1".into(),
        database: "shop".into(),
        collection: "orders".into(),
        archive: true,
        gzip: true,
        query: "{\"_id\": 1}".into(),
        ..Default::default()
    };
    assert_eq!(env.fake.with(|fake| fake.dumps.pop()), Some(asked));
    told(&env, &["download:server-dump", "delete:server-dump"]).await;

    // What does not arrive leaves the file as it was, and nothing on the server.
    for updates in [vec![task("failed", "2026-12-31T06:01:15.586+0000\tFailed: no space left")], vec![]] {
        let failed = !updates.is_empty();
        env.fake.with(|fake| (fake.task_updates, fake.task_calls) = (updates, Vec::new()));
        std::fs::write(&file, "before").unwrap();
        let (told_so, calls): (_, &[&str]) = if failed {
            (connection.dump("", &what, &|_| ()).await, &["delete:server-dump"])
        } else {
            // Stopped while it runs.
            let dump = connection.dump("", &what, &|_| ());
            let stopped = tokio::time::timeout(std::time::Duration::from_millis(300), dump).await;
            assert!(stopped.is_err());
            (Err("no space left".into()), &["cancel:server-dump", "delete:server-dump"])
        };
        assert_eq!(told_so, Err("no space left".into()));
        told(&env, calls).await;
        assert_eq!(std::fs::read(&file).unwrap(), b"before");
        assert_eq!(left(), ["a.archive"]);
    }
    env.fake.with(|fake| (fake.task_updates, fake.artifact) = (vec![task("completed", "")], Vec::new()));
    assert!(connection.dump("", &what, &|_| ()).await.unwrap_err().contains("sent no file"));
    assert_eq!(std::fs::read(&file).unwrap(), b"before");

    let to = folder.path().join("all");
    let users = Dump { to: to.clone(), database: "shop".into(), users: true, scan: true, ..Dump::default() };
    let files = [("shop/orders.bson", "ab"), ("shop/empty.bson", ""), ("prelude.json", "{}")];
    env.fake.with(|fake| {
        fake.artifact = vec![part("shop/orders.bson", b"a"), part("shop/orders.bson", b"b")];
        fake.artifact.extend(files[1..].iter().map(|(path, data)| part(path, data.as_bytes())));
    });
    assert_eq!(connection.dump("", &users, &|_| ()).await, Ok(None));
    for (path, data) in files {
        assert_eq!(std::fs::read_to_string(to.join(path)).unwrap(), data, "{path}");
    }
    let asked = env.fake.with(|fake| fake.dumps.pop()).unwrap();
    assert!(asked.dump_users_and_roles && asked.force_table_scan && !asked.archive && !asked.gzip);
    let again = connection.dump("", &users, &|_| ()).await.unwrap_err();
    assert!(again.contains("files in this folder already"), "{again}");

    // Two names that are one here would lose the first.
    let twice = Dump { to: folder.path().join("twice"), ..users.clone() };
    let files = ["shop/a.bson", "shop/b.bson", "shop/a.bson"].map(|path| part(path, b"a"));
    env.fake.with(|fake| fake.artifact = files.to_vec());
    let error = connection.dump("", &twice, &|_| ()).await.unwrap_err();
    assert!(error.contains("a.bson") && !twice.to.exists(), "{error}");

    // A server says where a file goes, but not outside of the folder.
    let outside = Dump { to: folder.path().join("inner").join("new"), ..users };
    std::fs::create_dir(folder.path().join("inner")).unwrap();
    let absolute = folder.path().join("gone.bson").to_string_lossy().into_owned();
    for path in ["../../gone.bson", "shop/../../gone.bson", "/gone.bson", "", absolute.as_str()] {
        env.fake.with(|fake| fake.artifact = vec![part("shop/a.bson", b"a"), part(path, b"b")]);
        let error = connection.dump("", &outside, &|_| ()).await.unwrap_err();
        assert!(error.contains("outside of the dump"), "{path}: {error}");
        assert_eq!(left(), ["a.archive", "all", "inner"]);
        assert_eq!(std::fs::read_dir(folder.path().join("inner")).unwrap().count(), 0);
    }
}

/// An archive's list of what is in it, as each database, collection and type.
fn archive(items: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut bytes = 0x8199e26d_u32.to_le_bytes().to_vec();
    bytes.extend(crate::bytes(doc! { "version": "0.1" }));
    for (database, collection, kind) in items {
        bytes.extend(crate::bytes(doc! { "db": database, "collection": collection, "type": kind }));
    }
    bytes.extend([0xff; 4]);
    bytes
}

fn picks(names: &[(&str, &str, &str, &str)]) -> Vec<Pick> {
    let own = |(from, name, to, new): &(&str, &str, &str, &str)| Pick {
        from: (from.to_string(), name.to_string()),
        to: (to.to_string(), new.to_string()),
    };
    names.iter().map(own).collect()
}

fn roles(env: &Env, roles: &[&str]) {
    let roles = roles.iter().map(|role| role.to_string()).collect();
    env.fake.with(|fake| fake.connections[0].op_classes = roles);
}

#[tokio::test]
async fn a_folder_is_sent_to_the_server_and_restored() {
    let env = Env::new().await;
    env.fake.with(|fake| fake.task_updates = vec![task("running", ""), task("completed", "")]);
    roles(&env, &["read", "write", "ddl"]);
    let (signed_in, connection) = shared(&env).await;
    let folder = tempfile::tempdir().unwrap();
    let large = vec![7; (2 << 20) + 5];
    let files: [(&str, &[u8]); 11] = [
        ("prelude.json", b"{}"),
        ("shop/a%2Fb.bson", &large),
        ("shop/a%2Fb.metadata.json", b"rules"),
        ("shop/a.bson", b""),
        ("shop/a.old.bson", b"old"),
        ("shop/system.buckets.ts.bson", b"buckets"),
        ("shop/ts.metadata.json", b"series"),
        ("shop/%24admin.system.users.bson", b"ada"),
        ("shop/notes.txt", b"mine"),
        ("other/a.bson", b"other"),
        ("notes.txt", b"mine"),
    ];
    for (path, data) in files {
        let path = folder.path().join(path);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, data).unwrap();
    }
    let found = look(folder.path()).unwrap();
    let quiet = |_| ();
    let some = Restore {
        picks: picks(&[("shop", "a/b", "shop", "a/b"), ("shop", "a", "new", "b.c"), ("shop", "ts", "shop", "ts")]),
        in_order: true,
        skip_rules: true,
        ..Restore::default()
    };
    // The server does not tell how many, nor whether some were refused.
    assert_eq!(connection.restore("", &found, &some, true, &quiet).await, Ok(None));
    let (options, mut sent) = env.fake.with(|fake| fake.restores.pop()).unwrap();
    let selection = |db: &str, coll: &str, to: &str| pb::RestoreNamespace {
        db: db.into(),
        coll: coll.into(),
        rename_to: to.into(),
    };
    let expected = pb::RestoreOptions {
        connection_id: "c1".into(),
        selections: vec![selection("shop", "a/b", ""), selection("shop", "a", "new.b.c"), selection("shop", "ts", "")],
        no_index_restore: true,
        maintain_insertion_order: true,
        bypass_document_validation: true,
        ..Default::default()
    };
    assert_eq!(options, expected);
    sent.sort();
    let mut expected: Vec<_> = [0, 1, 2, 3, 5, 6].map(|at| (files[at].0.to_string(), files[at].1.to_vec())).into();
    expected.sort();
    assert_eq!(sent, expected);
    told(&env, &["delete:server-restore"]).await;

    let refused = async |connection: &Connection, options: &Restore, why: &str| {
        let error = connection.restore("", &found, options, true, &|_| ()).await.unwrap_err();
        assert!(error.contains(why), "{error}");
        assert_eq!(env.fake.with(|fake| fake.restores.len()), 0, "{why}");
    };
    // A time series would go to where it came from.
    let series = Restore { picks: picks(&[("shop", "ts", "shop", "ts2")]), ..Restore::default() };
    refused(&connection, &series, "time series").await;
    let dollar = Restore { picks: picks(&[("shop", "a", "shop", "a$b")]), ..Restore::default() };
    refused(&connection, &dollar, "$").await;
    let system = Restore { picks: picks(&[("shop", "a", "config", "a")]), ..Restore::default() };
    refused(&connection, &system, "does not allow").await;
    refused(&connection, &Restore::default(), "Choose what").await;
    let all = [("shop", "a", "shop", "a"), ("shop", "a.old", "shop", "a.old"), ("shop", "a/b", "shop", "a/b")];
    let all = [&all[..], &[("shop", "ts", "shop", "ts")]].concat();
    let users = Restore { picks: picks(&all), users: true, indexes: true, drop: true, ..Restore::default() };
    refused(&connection, &users, "does not allow").await;
    roles(&env, &["read", "write"]);
    let writer = signed_in.open(&signed_in.connections().await.unwrap()[0]).await.unwrap();
    refused(&writer, &some, "does not allow").await;

    // Users and roles take all of their database along.
    roles(&env, &["read", "write", "ddl", "admin"]);
    let admin = signed_in.open(&signed_in.connections().await.unwrap()[0]).await.unwrap();
    assert_eq!(admin.restore("", &found, &users, true, &quiet).await, Ok(None));
    let (options, sent) = env.fake.with(|fake| fake.restores.pop()).unwrap();
    assert!(options.restore_db_users_and_roles && options.drop && !options.no_index_restore);
    assert_eq!(options.selections.len(), 4);
    let sent: Vec<_> = sent.iter().map(|(path, _)| path.as_str()).collect();
    assert!(sent.contains(&"shop/%24admin.system.users.bson") && !sent.contains(&"other/a.bson"), "{sent:?}");

    told(&env, &["delete:server-restore"; 2]).await;

    // What the server's tool says is told, and one that is stopped stops there.
    let failed = task("failed", "2026-12-31T06:01:15.586+0000\tFailed: mongodb://a:fixture-password@db is gone");
    env.fake.with(|fake| (fake.task_updates, fake.task_calls) = (vec![failed], Vec::new()));
    let error = connection.restore("", &found, &some, true, &quiet).await.unwrap_err();
    assert_eq!(error, "mongodb://a:***@db is gone");
    told(&env, &["delete:server-restore"]).await;
    env.fake.with(|fake| (fake.task_updates, fake.task_calls) = (Vec::new(), Vec::new()));
    let restore = connection.restore("", &found, &some, true, &quiet);
    assert!(tokio::time::timeout(std::time::Duration::from_millis(500), restore).await.is_err());
    told(&env, &["cancel:server-restore", "delete:server-restore"]).await;

    // Those of the whole server only come out of an archive.
    let other = tempfile::tempdir().unwrap();
    for file in ["admin/system.users.bson", "shop/c%24d.bson"] {
        let path = other.path().join(file);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, "one").unwrap();
    }
    let all = look(other.path()).unwrap();
    env.fake.with(|fake| fake.restores.clear());
    for (to, users, why) in [("c$d", true, "only from an archive"), ("cd", false, "has a $")] {
        let picks = picks(&[("shop", "c$d", "shop", to)]);
        let options = Restore { picks, users, ..Restore::default() };
        let error = admin.restore("", &all, &options, true, &quiet).await.unwrap_err();
        assert!(error.contains(why), "{error}");
    }

    // A dump that cannot be read whole is not restored in part.
    env.fake.with(|fake| fake.restores.clear());
    std::fs::remove_file(folder.path().join("shop/a.bson")).unwrap();
    std::fs::create_dir(folder.path().join("shop/a.bson")).unwrap();
    let error = connection.restore("", &found, &some, true, &quiet).await.unwrap_err();
    assert!(error.contains("a.bson"), "{error}");
    assert_eq!(env.fake.with(|fake| fake.restores.len()), 0);
}

#[tokio::test]
async fn an_archive_is_restored_as_far_as_the_server_can() {
    let env = Env::new().await;
    env.fake.with(|fake| fake.task_updates = vec![task("completed", "")]);
    roles(&env, &["read", "write", "ddl", "admin"]);
    let (signed_in, admin) = shared(&env).await;
    roles(&env, &["read", "write", "ddl"]);
    let other = signed_in.open(&signed_in.connections().await.unwrap()[0]).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.archive");
    let dumped =
        async |connection: &Connection, items: &[(&str, &str, &str)], picked: &[(&str, &str, &str, &str)], users| {
            std::fs::write(&path, archive(items)).unwrap();
            let options = Restore { picks: picks(picked), users, indexes: true, ..Restore::default() };
            let done = connection.restore("", &look(&path).unwrap(), &options, true, &|_| ()).await;
            let sent = env.fake.with(|fake| fake.restores.pop());
            assert_eq!(done.is_ok(), sent.is_some());
            done.map(|_| {
                let (options, files) = sent.unwrap();
                assert!(options.archive && options.selections.is_empty());
                assert_eq!(files, [("dump.archive".to_string(), archive(items))]);
                (options.filter_db, options.filter_coll, options.restore_db_users_and_roles)
            })
        };
    let (a, b, c) = (("shop", "a", "collection"), ("shop", "b", "collection"), ("other", "c", "collection"));
    let (pa, pb, pc) = (("shop", "a", "shop", "a"), ("shop", "b", "shop", "b"), ("other", "c", "other", "c"));
    let took = |database: &str, collection: &str, users| Ok((database.to_string(), collection.to_string(), users));
    assert_eq!(dumped(&other, &[a, b, c], &[pa, pb, pc], false).await, took("", "", false));
    assert_eq!(dumped(&other, &[a, b, c], &[pa, pb], false).await, took("shop", "", false));
    assert_eq!(dumped(&other, &[a, b, c], &[pb], false).await, took("shop", "b", false));
    // Anything else would restore more than was picked, or elsewhere.
    for picked in [&[pa, pc][..], &[("shop", "a", "shop", "z")], &[pa, pb, ("other", "c", "new", "c")]] {
        let error = dumped(&other, &[a, b, c], picked, false).await.unwrap_err();
        assert!(error.contains("Dump to a folder"), "{error}");
    }

    let own = ("shop", "$admin.system.users", "collection");
    assert_eq!(dumped(&admin, &[a, b, c, own], &[pa, pb], true).await, took("shop", "", true));
    // The accounts of the whole server come with everything, for one who may.
    let all = ("admin", "system.users", "collection");
    assert_eq!(dumped(&admin, &[a, b, c, all], &[pa, pb, pc], true).await, took("", "", false));
    let error = dumped(&admin, &[a, b, c, all], &[pa, pb, pc], false).await.unwrap_err();
    assert!(error.contains("users and roles"), "{error}");
    assert_eq!(dumped(&admin, &[a, b, c, all], &[pa, pb], false).await, took("shop", "", false));
    let error = dumped(&admin, &[a, b, c, all], &[pa, pb], true).await.unwrap_err();
    assert!(error.contains("users and roles"), "{error}");
    // Anyone else's restore leaves them alone.
    assert_eq!(dumped(&other, &[a, b, c, all], &[pa, pb, pc], false).await, took("", "", false));
    assert!(dumped(&other, &[a, b, c, all], &[pa, pb, pc], true).await.unwrap_err().contains("does not allow"));
}

#[tokio::test]
async fn a_real_server_dumps_and_restores() {
    let Some((_signed_in, connection)) = real("production").await else { return };
    let name = format!("mqlens_core_dumps_{}", std::process::id());
    let (name, copy) = (name.as_str(), format!("mqlens_core_dumps_{}_b", std::process::id()));
    let all = Find::read("", "", "").unwrap();
    let count =
        async |database: &str, collection: &str| connection.count_exactly(database, collection, &all).await.unwrap();
    for collection in ["people", "a/b*c"] {
        connection.create_collection(name, collection, &Kind::Standard, "").await.unwrap();
        for id in 1..=3 {
            connection.insert_document(name, collection, &format!("{{ _id: {id} }}")).await.unwrap();
        }
    }
    let series = format!(
        r#"[{{ $limit: 1 }}, {{ $set: {{ t: {{ $toDate: "2026-12-31" }} }} }}, {{ $out: {{ db: "{name}", coll: "ts", timeseries: {{ timeField: "t" }} }} }}]"#
    );
    connection.aggregate(name, "people", &Pipeline::read(&series).unwrap(), false).await.unwrap();
    connection.create_index(name, "people", "{ key: { z: 1 } }").await.unwrap();
    let access = async || {
        let users = connection.access().await.unwrap().users;
        users.into_iter().filter(|user| user.name == "mqlens_dumped").collect::<Vec<_>>()
    };
    connection.create_user(name, "mqlens_dumped", "fixture-password", &[]).await.unwrap();
    let folder = tempfile::tempdir().unwrap();
    let quiet = |_| ();
    let mut what =
        Dump { database: name.into(), gzip: true, users: true, to: folder.path().join("all"), ..Dump::default() };
    assert_eq!(connection.dump("", &what, &quiet).await, Ok(None));
    (what.archive, what.to) = (true, folder.path().join("all.archive.gz"));
    assert_eq!(connection.dump("", &what, &quiet).await, Ok(None));
    let one =
        Dump { collection: "people".into(), query: "{\"_id\": {\"$gt\": 1}}".into(), users: false, ..what.clone() };
    let one = Dump { to: folder.path().join("one.archive.gz"), ..one };
    connection.dump("", &one, &quiet).await.unwrap();
    let missing = Dump { query: "{".into(), to: folder.path().join("none"), ..one.clone() };
    let error = connection.dump("", &missing, &quiet).await.unwrap_err();
    assert!(!error.is_empty() && !missing.to.exists(), "{error}");

    let found = look(&folder.path().join("all")).unwrap();
    assert_eq!(found.databases[0].items.len(), 3, "{found:?}");
    let elsewhere = [(name, "people", copy.as_str(), "folk"), (name, "a/b*c", copy.as_str(), "a/b*c")];
    let elsewhere = Restore { picks: picks(&elsewhere), indexes: true, ..Restore::default() };
    assert_eq!(connection.restore("", &found, &elsewhere, true, &quiet).await, Ok(None));
    assert_eq!((count(&copy, "folk").await, count(&copy, "a/b*c").await), (3, 3));
    assert_eq!(connection.indexes(&copy, "folk").await.unwrap().len(), 2);

    let whole = [(name, "people", name, "people"), (name, "a/b*c", name, "a/b*c"), (name, "ts", name, "ts")];
    let mut whole = Restore { picks: picks(&whole), indexes: true, drop: true, ..Restore::default() };
    for found in [found, look(&what.to).unwrap()] {
        connection.drop_user(&access().await[0]).await.unwrap();
        // Accounts only come back when they are asked for.
        for users in [false, true] {
            whole.users = users;
            connection.drop_database(name, false).await.unwrap();
            assert_eq!(connection.restore("", &found, &whole, true, &quiet).await, Ok(None));
            assert_eq!((count(name, "people").await, count(name, "a/b*c").await, count(name, "ts").await), (3, 3, 1));
            assert_eq!(access().await.len(), usize::from(users));
        }
    }
    let found = look(&one.to).unwrap();
    let people = Restore { picks: picks(&[(name, "people", name, "people")]), users: false, ..whole };
    connection.restore("", &found, &people, true, &quiet).await.unwrap();
    assert_eq!((count(name, "people").await, count(name, "a/b*c").await), (2, 3));
    connection.drop_user(&access().await[0]).await.unwrap();
    connection.drop_database(name, false).await.unwrap();
    connection.drop_database(&copy, false).await.unwrap();
}
