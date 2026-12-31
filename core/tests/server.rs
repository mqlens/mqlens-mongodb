//! Signing in to an MQLens Server the way 1.5 does: beside today's app, and
//! without writing to the files both share.
use mongodb::bson::{bson, doc, Bson, Document};
use mqlens_core::collections::Kind;
use mqlens_core::connect::{Connection, Find};
use mqlens_core::dump::Dump;
use mqlens_core::export::{Export, Format, Source};
use mqlens_core::oidc::{BrowserOpener, OidcError};
use mqlens_core::pipeline::Pipeline;
use mqlens_core::profiles::ConnectionMode;
use mqlens_core::schema::Rules;
use mqlens_core::server::fake::{Env, FakeWrite, EMAIL, KEY, OIDC_EMAIL, PASSWORD};
use mqlens_core::server::pb::mqlens::v1::{IndexInfo, InsertRefusal, WriteResult};
use mqlens_core::server::signed_in::{providers, SignedIn};
use mqlens_core::server::{accounts, session::AccountSession};
use std::sync::Arc;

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
    let folder = tempfile::tempdir().unwrap();
    let to = folder.path().join("dump");
    let dump = Dump { to: to.clone(), archive: true, ..Dump::default() };
    refused("dump", connection.dump("mongodump", &dump, &|_| ()).await.map(drop));
    assert!(!to.exists());
    refused("shell", connection.shell("mongosh", "orders").await.map(drop));
    refused("users", connection.access().await.map(drop));
    refused("operations", connection.operations().await.map(drop));
    refused("changes", connection.watch(None, None, &[], None).await.map(drop));
    refused("files", connection.files("orders", "fs", "").await.map(drop));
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

/// What the stand-in cannot tell. Needs a server at `MQLENS_TEST_SERVER` with
/// the tenant `acme`, and `owner@acme.test`, who may do everything.
#[tokio::test]
async fn a_real_server_does_what_this_app_asks() {
    let Ok(url) = std::env::var("MQLENS_TEST_SERVER") else { return };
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
    let connection = signed_in.open(&listed[0]).await.unwrap();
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
