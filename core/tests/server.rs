//! Signing in to an MQLens Server the way 1.5 does: beside today's app, and
//! without writing to the files both share.
use mongodb::bson::{bson, doc, Bson};
use mqlens_core::connect::{Connection, Find};
use mqlens_core::dump::Dump;
use mqlens_core::export::{Export, Format, Source};
use mqlens_core::oidc::{BrowserOpener, OidcError};
use mqlens_core::pipeline::Pipeline;
use mqlens_core::profiles::ConnectionMode;
use mqlens_core::server::fake::{Env, EMAIL, KEY, OIDC_EMAIL, PASSWORD};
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
    refused("insert", connection.insert_document("orders", "customers", "{ a: 1 }").await);
    let writes = Pipeline::read(r#"[{ $out: "copy" }]"#).unwrap();
    refused("$out", connection.aggregate("orders", "customers", &writes, true).await.map(drop));
    refused("drop", connection.drop_database("orders", true).await);
    refused("users", connection.access().await.map(drop));
    refused("operations", connection.operations().await.map(drop));
    refused("changes", connection.watch(None, None, &[], None).await.map(drop));
    refused("files", connection.files("orders", "fs", "").await.map(drop));
    assert_eq!(env.fake.with(|fake| (fake.data_calls, fake.writes.len())), (0, 0));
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
