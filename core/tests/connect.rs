use mongodb::bson::{doc, oid::ObjectId, DateTime, Document};
use mqlens_core::connect::{Connection, Find};
use mqlens_core::connection_test::{test_saved, PhaseUpdate, TestPhase};
use mqlens_core::oidc::mock_idp::MockIdp;
use mqlens_core::oidc::test_support::{oidc_mongod, recording_opener, simulating_opener};
use mqlens_core::oidc_login::no_browser_opener;
use mqlens_core::profiles::ConnectionProfile;
use std::sync::{Arc, Mutex};
use std::time::Duration;

fn profile(value: serde_json::Value) -> ConnectionProfile {
    let mut base = serde_json::json!({ "id": "x", "name": "x" });
    base.as_object_mut().unwrap().extend(value.as_object().unwrap().clone());
    serde_json::from_value(base).unwrap()
}

async fn refused(value: serde_json::Value) -> String {
    Connection::open(&profile(value), no_browser_opener()).await.err().expect("the connection is refused")
}

#[tokio::test]
async fn an_unreachable_server_is_an_error_without_the_password() {
    // Bound and released, so nothing listens there.
    let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let uri = format!("mongodb://reader:not-a-secret@127.0.0.1:{port}/?serverSelectionTimeoutMS=300");
    let error = refused(serde_json::json!({ "uri": uri })).await;
    assert!(error.starts_with(&format!("No server answered at 127.0.0.1:{port}.\n")), "{error}");
    assert!(!error.contains("Kind:"), "{error}");
    assert!(!error.contains("not-a-secret"), "{error}");
}

fn company_sign_in(address: &str) -> ConnectionProfile {
    profile(serde_json::json!({ "uri": format!("mongodb://{address}/?authMechanism=MONGODB-OIDC") }))
}

#[tokio::test]
async fn a_company_sign_in_goes_through_the_browser() {
    let idp = MockIdp::start();
    let server = company_sign_in(&oidc_mongod(&idp.issuer(), false));
    let (browser, opened) = simulating_opener();
    let connection = Connection::open(&server, browser).await.unwrap();
    assert_eq!(connection.databases().await.unwrap(), ["shop"]);
    assert_eq!(opened.lock().unwrap().len(), 1);
}

#[tokio::test]
async fn a_failed_sign_in_says_why_in_words() {
    let idp = MockIdp::start();
    let server = company_sign_in(&oidc_mongod(&idp.issuer(), true));
    let error = Connection::open(&server, simulating_opener().0).await.err().unwrap();
    assert_eq!(error, "MongoDB rejected the login token. Confirm your account has access to this deployment.");

    let error = Connection::open(&server, no_browser_opener()).await.err().unwrap();
    assert_eq!(error, "MQLens could not open your system browser. Set a default browser, then try again.");
}

/// Otherwise the next sign-in finds the one registered port taken.
#[tokio::test]
async fn giving_up_on_a_sign_in_stops_waiting_for_the_browser() {
    let idp = MockIdp::start();
    let server = company_sign_in(&oidc_mongod(&idp.issuer(), false));
    let (browser, opened) = recording_opener();
    let opening = tokio::spawn(async move { Connection::open(&server, browser).await.is_ok() });
    stops_waiting_when_dropped(opening, &opened).await;
}

async fn stops_waiting_when_dropped(work: tokio::task::JoinHandle<bool>, opened: &Mutex<Vec<String>>) {
    let url = loop {
        if let Some(url) = opened.lock().unwrap().first() {
            break url.clone();
        }
        assert!(!work.is_finished(), "the browser never opened");
        tokio::time::sleep(Duration::from_millis(10)).await;
    };
    let port = url.split("localhost%3A").nth(1).unwrap().split('%').next().unwrap();
    let listening = || std::net::TcpStream::connect(format!("127.0.0.1:{port}")).is_ok();
    assert!(listening());

    work.abort();
    for _ in 0..20 {
        tokio::time::sleep(Duration::from_millis(100)).await;
        if !listening() {
            return;
        }
    }
    panic!("still waiting for the browser two seconds after giving up");
}

#[tokio::test]
async fn giving_up_on_a_test_stops_waiting_for_the_browser() {
    let idp = MockIdp::start();
    let server = company_sign_in(&oidc_mongod(&idp.issuer(), false));
    let (browser, opened) = recording_opener();
    let testing = tokio::spawn(async move { test_saved(&server, browser, &|_| {}).await.is_ok() });
    stops_waiting_when_dropped(testing, &opened).await;
}

/// Tests a connection and returns the steps that ended, with what they said.
async fn steps(server: &ConnectionProfile) -> Vec<(TestPhase, String, Option<String>)> {
    let seen = Arc::new(Mutex::new(Vec::new()));
    let ended = |update: PhaseUpdate| {
        if update.status != "start" {
            seen.lock().unwrap().push((update.phase, update.status, update.message));
        }
    };
    let result = test_saved(server, simulating_opener().0, &ended).await;
    let seen = seen.lock().unwrap().clone();
    assert_eq!(result.err(), seen.last().and_then(|(_, _, message)| message.clone()));
    seen
}

#[tokio::test]
async fn a_test_says_how_far_it_got() {
    use TestPhase::*;
    let idp = MockIdp::start();
    let ok = |phase| (phase, "ok".to_string(), None);
    assert_eq!(
        steps(&company_sign_in(&oidc_mongod(&idp.issuer(), false))).await,
        [ok(Parse), ok(Resolve), ok(Connect), ok(Authenticate), ok(Ping)]
    );
    let refused = "MongoDB rejected the login token. Confirm your account has access to this deployment.";
    assert_eq!(
        steps(&company_sign_in(&oidc_mongod(&idp.issuer(), true))).await.last().unwrap(),
        &(Authenticate, "fail".to_string(), Some(refused.to_string()))
    );
}

#[tokio::test]
async fn a_test_does_not_quote_an_unescaped_password_as_a_host() {
    let server = profile(serde_json::json!({ "uri": "mongodb://reader:4242?appName=1@127.0.0.1:1/" }));
    let steps = steps(&server).await;
    assert_eq!(steps.len(), 1);
    let message = steps[0].2.as_ref().unwrap();
    assert!(message.contains("percent-encoded") && !message.contains("4242"), "{message}");
}

/// A tunnel hides the real host from the driver, whose own check would pass.
#[tokio::test]
async fn a_company_sign_in_checks_the_host_before_tunnelling() {
    let error = refused(serde_json::json!({
        "uri": "mongodb://db.internal:27017/?authMechanism=MONGODB-OIDC",
        "ssh": { "enabled": true, "host": "127.0.0.1", "port": 1, "user": "ops", "auth": { "type": "agent" } }
    }))
    .await;
    assert!(error.starts_with("This MongoDB host is not in the allowed hosts for OIDC."), "{error}");
}

#[tokio::test]
async fn a_company_sign_in_through_a_proxy_needs_tls() {
    let error = refused(serde_json::json!({
        "uri": "mongodb://127.0.0.1:1/?authMechanism=MONGODB-OIDC&proxyHost=127.0.0.1"
    }))
    .await;
    assert!(error.starts_with("An OIDC login through a SOCKS5 proxy needs TLS"), "{error}");
}

#[tokio::test]
async fn a_tunnel_refuses_what_it_cannot_carry() {
    let error = refused(serde_json::json!({
        "uri": "mongodb+srv://prod.example.net/",
        "ssh": { "enabled": true, "host": "127.0.0.1", "port": 1, "user": "ops", "auth": { "type": "agent" } }
    }))
    .await;
    assert!(error.starts_with("mongodb+srv:// cannot be used"), "{error}");
}

/// Needs a real server, named the way the shipping app's integration tests do.
#[tokio::test]
async fn a_real_server_can_be_browsed() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else { return };
    let name = format!("mqlens_core_{}", uuid::Uuid::new_v4().simple());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let id = ObjectId::parse_str("64b7f0c2a1b2c3d4e5f60718").unwrap();
    let orders = db.collection("orders");
    orders
        .insert_many([
            doc! { "_id": id, "total": 12.5, "customer": "Ada", "items": [1, 2, 3] },
            doc! { "_id": 2, "paid": true, "at": DateTime::from_millis(0), "ship": { "city": "Oslo" }, "note": null },
        ])
        .await
        .unwrap();
    db.collection("many").insert_many((0..55).map(|n| doc! { "_id": n })).await.unwrap();
    db.run_command(doc! { "create": "paid_orders", "viewOn": "orders", "pipeline": [] }).await.unwrap();

    let connection = Connection::open(&profile(serde_json::json!({ "uri": uri })), no_browser_opener()).await.unwrap();
    let databases = connection.databases().await.unwrap();
    let collections = connection.collections(&name).await.unwrap();
    let page = connection.find(&name, "orders", &Find::default(), 0, 50).await.unwrap();
    let many = connection.find(&name, "many", &Find::default(), 0, 50).await.unwrap();
    db.drop().await.unwrap();

    assert!(databases.contains(&name));
    let mut found: Vec<_> = collections.iter().map(|c| (c.name.as_str(), c.collection_type.as_str())).collect();
    found.sort();
    assert_eq!(
        found,
        [("many", "collection"), ("orders", "collection"), ("paid_orders", "view"), ("system.views", "collection")]
    );
    // Columns in the order first seen; a field a document lacks stays blank.
    assert_eq!(page.columns, ["_id", "total", "customer", "items", "paid", "at", "ship", "note"]);
    assert_eq!(page.rows[0], ["64b7f0c2a1b2c3d4e5f60718", "12.5", "Ada", "[ 3 items ]", "", "", "", ""]);
    assert_eq!(page.rows[1], ["2", "", "", "", "true", "1970-01-01T00:00:00Z", "{ 1 field }", "null"]);
    assert_eq!(many.rows.len(), 50);
    assert!(many.more && !page.more);
}

#[tokio::test]
async fn documents_are_found_by_filter_sort_and_fields() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else { return };
    let name = format!("mqlens_core_{}", uuid::Uuid::new_v4().simple());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    db.collection("many")
        .insert_many((0..130).map(|n| doc! { "_id": n, "even": n % 2 == 0, "name": format!("n{n}") }))
        .await
        .unwrap();
    // A stored sub-document that only looks like a typed value.
    let odd = doc! { "_id": 1, "price": { "$numberLong": "7", "currency": "EUR" } };
    let raw = mongodb::bson::RawDocumentBuf::from_document(&odd).unwrap();
    db.collection::<mongodb::bson::RawDocumentBuf>("odd").insert_one(raw).await.unwrap();

    let connection = Connection::open(&profile(serde_json::json!({ "uri": uri })), no_browser_opener()).await.unwrap();
    let query = Find::read("even: true", "_id: -1", "{ name: 1 }").unwrap();
    let first = connection.find(&name, "many", &query, 0, 50).await;
    let last = connection.find(&name, "many", &query, 50, 50).await;
    let small = connection.find(&name, "many", &query, 60, 3).await.unwrap();
    let count = connection.count(&name, "many", &query).await;
    let all = connection.count(&name, "many", &Find::default()).await;
    let odd_page = connection.find(&name, "odd", &Find::default(), 0, 50).await;
    let refused = connection.find(&name, "many", &Find::read("$nope: 1", "", "").unwrap(), 0, 50).await;
    db.drop().await.unwrap();

    let (first, last) = (first.unwrap(), last.unwrap());
    assert_eq!(first.columns, ["_id", "name"]);
    assert_eq!(first.documents[0], doc! { "_id": 128, "name": "n128" });
    assert_eq!((first.rows.len(), first.more), (50, true));
    assert_eq!((last.rows.len(), last.more), (15, false));
    assert_eq!((small.rows.len(), small.more), (3, true));
    assert_eq!((count, all), (Ok(65), Ok(130)));
    assert_eq!(odd_page.unwrap().documents, [odd]);
    let refused = refused.unwrap_err();
    assert!(refused.starts_with("The server refused this: unknown top level operator: $nope."), "{refused}");
    assert!(!refused.contains("RawDocumentBuf"), "{refused}");
}

#[test]
fn a_query_names_the_part_that_cannot_be_read() {
    let error = |filter, sort, fields| Find::read(filter, sort, fields).unwrap_err();
    assert_eq!(error("{ a: }", "", ""), "Filter. Line 1, column 6: a value is missing here.");
    assert_eq!(error("", "{ a: }", ""), "Sort. Line 1, column 6: a value is missing here.");
    assert_eq!(error("", "", "{ a: }"), "Fields. Line 1, column 6: a value is missing here.");
}

/// A window lets go of a connection on its own thread, outside tokio.
#[test]
fn a_connection_can_be_dropped_outside_the_runtime() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else { return };
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let connection =
        runtime.block_on(Connection::open(&profile(serde_json::json!({ "uri": uri })), no_browser_opener())).unwrap();
    drop(connection);
}

#[tokio::test]
async fn a_refused_password_says_so() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else { return };
    let uri = uri.replacen("mongodb://", "mongodb://nobody:not-a-secret@", 1);
    let error = refused(serde_json::json!({ "uri": uri })).await;
    assert!(error.starts_with("The server refused the sign-in.\n"), "{error}");
    assert!(!error.contains("not-a-secret"), "{error}");
}

/// The driver reads this as a server called "reader" at port 4242.
#[tokio::test]
async fn an_unescaped_password_is_not_quoted_as_a_port() {
    let uri = "mongodb://reader:4242?appName=1@db.example.net/&serverSelectionTimeoutMS=300";
    let error = refused(serde_json::json!({ "uri": uri })).await;
    assert!(!error.contains("4242"), "{error}");
}

#[tokio::test]
async fn an_untrusted_certificate_is_not_called_a_missing_server() {
    let server = MockIdp::start_tls("localhost", 0);
    let address = server.tls_addr().unwrap();
    let uri = format!("mongodb://{address}/?tls=true&serverSelectionTimeoutMS=500");
    let error = refused(serde_json::json!({ "uri": &uri })).await;
    let untrusted = format!("The certificate of {address} is not trusted.\n");
    assert!(error.starts_with(&untrusted), "{error}");

    let steps = steps(&profile(serde_json::json!({ "uri": uri }))).await;
    let (phase, _, message) = steps.last().unwrap();
    assert_eq!(phase, &TestPhase::Ping);
    assert!(message.as_ref().unwrap().starts_with(&untrusted), "{message:?}");
}

#[tokio::test]
async fn one_document_can_be_changed_added_and_deleted() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else { return };
    let name = format!("mqlens_core_{}", uuid::Uuid::new_v4().simple());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let raw = |document: &Document| mongodb::bson::RawDocumentBuf::from_document(document).unwrap();
    let items = db.collection::<Document>("items");
    let stored = |id: i32| {
        let items = items.clone();
        async move { items.find_one(doc! { "_id": id }).await.unwrap() }
    };
    let ada = doc! { "_id": 1, "name": "Ada", "a.b": f64::NAN, "price": { "amount": 5.0, "currency": "EUR" } };
    items.insert_many([&ada, &doc! { "_id": 2, "name": "Bo" }, &doc! { "_id": 3 }]).await.unwrap();
    let odd = doc! { "_id": 4, "price": { "$numberLong": "7" } };
    db.collection::<mongodb::bson::RawDocumentBuf>("items").insert_one(raw(&odd)).await.unwrap();

    let everything = Find::default();
    let open = |mode: &str| {
        let profile = profile(serde_json::json!({ "uri": uri, "connection_mode": mode }));
        async move { Connection::open(&profile, no_browser_opener()).await.unwrap() }
    };
    // One document at a time needs no typed confirmation, as in the shipping app.
    let connection = open("confirm_destructive").await;
    assert!(!connection.is_read_only());

    // The whole document is opened, though the row shows only part of it.
    let opened = connection.open_document(&name, "items", &everything, &doc! { "_id": 1 }).await.unwrap();
    assert_eq!(opened.cannot_edit, None);
    assert_eq!(opened.id_text(), "_id: 1");
    assert!(opened.text.contains(r#""a.b": NaN"#), "{}", opened.text);
    connection.save_document(&name, "items", &opened, &opened.text.replace("Ada", "Ada Lund")).await.unwrap();
    let mut changed = ada.clone();
    changed.insert("name", "Ada Lund");
    assert_eq!(raw(&stored(1).await.unwrap()), raw(&changed));

    // Someone else's change since then is not written over.
    let refused = connection.save_document(&name, "items", &opened, "{ _id: 1 }").await.unwrap_err();
    assert!(refused.starts_with("Not saved. This document was changed"), "{refused}");
    assert_eq!(raw(&stored(1).await.unwrap()), raw(&changed));
    let bo = connection.open_document(&name, "items", &everything, &doc! { "_id": 2 }).await.unwrap();
    items.delete_one(doc! { "_id": 2 }).await.unwrap();
    let refused = connection.save_document(&name, "items", &bo, "{ _id: 2, a: 1 }").await.unwrap_err();
    assert!(refused.starts_with("Not saved. This document was deleted"), "{refused}");
    assert_eq!(stored(2).await, None);
    assert!(connection.delete_document(&name, "items", &bo).await.unwrap_err().contains("already deleted"));

    // A document keeps its _id.
    let three = connection.open_document(&name, "items", &everything, &doc! { "_id": 3 }).await.unwrap();
    for text in ["{ _id: 30 }", "{ a: 1 }"] {
        let refused = connection.save_document(&name, "items", &three, text).await.unwrap_err();
        assert!(refused.contains("_id cannot be changed"), "{refused}");
    }
    let refused = connection.save_document(&name, "items", &three, "{ _id: 3, }}").await.unwrap_err();
    assert!(refused.starts_with("Line 1, column 12"), "{refused}");

    // Text would turn this one's price into a number.
    let opened = connection.open_document(&name, "items", &everything, &doc! { "_id": 4 }).await.unwrap();
    assert!(opened.cannot_edit.is_some());
    assert!(connection.save_document(&name, "items", &opened, "{ _id: 4 }").await.is_err());
    let found: mongodb::bson::RawDocumentBuf =
        db.collection("items").find_one(doc! { "_id": 4 }).await.unwrap().unwrap();
    assert_eq!(found, raw(&odd));

    // A row that does not carry the stored _id does not say which document it is.
    for fields in ["{ _id: '$name' }", "{ '_id.a': 1 }"] {
        let part = Find::read("", "", fields).unwrap();
        assert!(connection.open_document(&name, "items", &part, &doc! { "_id": 3 }).await.is_err(), "{fields}");
    }
    assert!(connection.open_document(&name, "items", &everything, &doc! { "a": 3 }).await.is_err());

    connection.insert_document(&name, "items", "{ _id: 5, at: ISODate('2026-12-30') }").await.unwrap();
    assert!(stored(5).await.unwrap().get_datetime("at").is_ok());
    connection.insert_document(&name, "items", "{ _id: { a: 1 } }").await.unwrap();
    connection.insert_document(&name, "items", "{ named: 'by the driver' }").await.unwrap();
    assert!(items.find_one(doc! { "named": "by the driver" }).await.unwrap().unwrap().get_object_id("_id").is_ok());

    // Saving sends the old document along with the new, which has to fit.
    for (id, size, fits) in [(7, 7_900_000, true), (8, 8_100_000, false)] {
        items.insert_one(doc! { "_id": id, "a": "x".repeat(size) }).await.unwrap();
        let large = connection.open_document(&name, "items", &everything, &doc! { "_id": id }).await.unwrap();
        assert_eq!(large.cannot_edit.is_none(), fits, "{size}");
        let edited = large.text.replacen("xxx", "yyy", 1);
        assert_eq!(connection.save_document(&name, "items", &large, &edited).await.is_ok(), fits);
        assert_eq!(stored(id).await.unwrap().get_str("a").unwrap().starts_with("yyyx"), fits);
    }
    let nested = connection.open_document(&name, "items", &everything, &doc! { "_id": { "a": 1 } }).await.unwrap();
    assert_eq!(nested.id_text(), "_id: { a: 1 }");
    let twice = connection.insert_document(&name, "items", "{ _id: 5 }").await.unwrap_err();
    assert!(twice.starts_with("The server refused this: E11000 duplicate key"), "{twice}");
    connection.delete_document(&name, "items", &three).await.unwrap();
    assert_eq!(stored(3).await, None);

    // Nothing is written through a read-only connection.
    let reader = open("read_only").await;
    assert!(reader.is_read_only());
    let one = reader.open_document(&name, "items", &everything, &doc! { "_id": 1 }).await.unwrap();
    for refused in [
        reader.save_document(&name, "items", &one, "{ _id: 1 }").await,
        reader.delete_document(&name, "items", &one).await,
        reader.insert_document(&name, "items", "{ _id: 6 }").await,
    ] {
        assert!(refused.unwrap_err().starts_with("This connection is read-only"));
    }
    assert_eq!(raw(&stored(1).await.unwrap()), raw(&changed));
    assert_eq!(stored(6).await, None);
    db.drop().await.unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn many_documents_can_be_changed_and_deleted() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_many_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let many = db.collection::<mongodb::bson::Document>("many");
    many.insert_many((0..10).map(|n| doc! { "_id": n, "even": n % 2 == 0, "n": n })).await.unwrap();
    let open = |mode: &str| {
        let profile = profile(serde_json::json!({ "uri": uri, "connection_mode": mode }));
        async move { Connection::open(&profile, no_browser_opener()).await.unwrap() }
    };
    let connection = open("normal").await;
    let even = Find::read("even: true", "", "").unwrap();
    let all = Find::default();

    assert_eq!(all.filter_text(), None);
    let lines = Find::read("a: 'x\\n  y', b: { c: [1, 2] }", "", "").unwrap();
    assert_eq!(lines.filter_text().unwrap(), r#"{ a: "x\n  y", b: { c: [1, 2] } }"#);

    // Not an estimate, so a filter that is empty is counted too.
    assert_eq!(connection.count_exactly(&name, "many", &all).await, Ok(10));
    assert_eq!(connection.count_exactly(&name, "many", &even).await, Ok(5));

    // What is not an update would replace whole documents.
    for not_one in [
        "",
        "{}",
        "{ n: 1 }",
        "{ $set: { n: 1 }, n: 1 }",
        "[]",
        "[{ n: 1 }]",
        "[{ $set: { n: 1 }, $unset: 'n' }]",
        "[1]",
    ] {
        let refused = connection.update_many(&name, "many", &even, not_one, false).await.unwrap_err();
        assert!(refused.starts_with("An update needs operators"), "{not_one}: {refused}");
    }
    let typo = connection.update_many(&name, "many", &even, "{ $set: { n: } }", false).await;
    assert_eq!(typo, Err("Line 1, column 14: a value is missing here.".into()));

    let changed = connection.update_many(&name, "many", &even, "$set: { n: 4 }", false).await;
    // One had it already.
    assert_eq!(changed, Ok(4));
    let staged =
        connection.update_many(&name, "many", &even, "[{ $set: { n: { $add: ['$n', '$_id'] } } }]", false).await;
    assert_eq!(staged, Ok(4));
    assert_eq!(many.find_one(doc! { "_id": 8 }).await.unwrap(), Some(doc! { "_id": 8, "even": true, "n": 12 }));
    assert_eq!(many.find_one(doc! { "_id": 9 }).await.unwrap(), Some(doc! { "_id": 9, "even": false, "n": 9 }));

    // The third kind of connection wants to be asked twice, and a reader never writes.
    let careful = open("confirm_destructive").await;
    let reader = open("read_only").await;
    assert_eq!([&connection, &careful, &reader].map(|c| c.asks_for_name()), [false, true, false]);
    let safeguard =
        "This operation modifies production data on a safeguarded connection. Confirm by typing the collection name.";
    assert_eq!(careful.update_many(&name, "many", &even, "$set: { n: 0 }", false).await, Err(safeguard.into()));
    assert_eq!(careful.delete_many(&name, "many", &even, false).await, Err(safeguard.into()));
    for confirmed in [false, true] {
        let refused = reader.update_many(&name, "many", &even, "$set: { n: 0 }", confirmed).await.unwrap_err();
        assert!(refused.starts_with("This connection is read-only"), "{refused}");
        let refused = reader.delete_many(&name, "many", &even, confirmed).await.unwrap_err();
        assert!(refused.starts_with("This connection is read-only"), "{refused}");
    }
    assert_eq!(many.count_documents(doc! { "n": 0 }).await.unwrap(), 0);
    assert_eq!(careful.update_many(&name, "many", &even, "$set: { n: 0 }", true).await, Ok(5));

    assert_eq!(connection.delete_many(&name, "many", &even, false).await, Ok(5));
    assert_eq!(many.count_documents(doc! {}).await.unwrap(), 5);
    assert_eq!(careful.delete_many(&name, "many", &all, true).await, Ok(5));
    db.drop().await.unwrap();
}
