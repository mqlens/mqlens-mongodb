use futures::TryStreamExt;
use mongodb::bson::{doc, Document};
use mqlens_core::connect::Connection;
use mqlens_core::oidc_login::no_browser_opener;
use mqlens_core::pipeline::Pipeline;

fn read(text: &str) -> Pipeline {
    Pipeline::read(text).unwrap()
}

#[test]
fn a_pipeline_is_read_from_text() {
    let pipeline = read("[ { $match: { a: 1 } }, { $sort: { a: -1 } } ]");
    assert_eq!(pipeline.stages(), ["$match", "$sort"]);
    assert!(read("[]").stages().is_empty());
    for (text, why) in [
        ("[ 5 ]", "Stage 1 must be an object, as in { $match: { field: 1 } }."),
        ("[ { $match: {} }, {} ]", "Stage 2 must have one operator, as in { $match: { field: 1 } }."),
        ("[ { $match: {}, $sort: {} } ]", "Stage 1 must have one operator, as in { $match: { field: 1 } }."),
        ("{ $match: {} }", "Line 1, column 1: a list in [ ] belongs here."),
    ] {
        assert_eq!(Pipeline::read(text).unwrap_err(), why, "{text}");
    }
}

#[test]
fn a_pipeline_says_where_it_writes() {
    let target = |text: &str| read(text).writes().map(|to| (to.database, to.collection));
    let to = |database: Option<&str>, name: &str| Some((database.map(str::to_string), Some(name.to_string())));
    assert_eq!(target("[ { $lookup: { from: 'b', pipeline: [], as: '$merge' } } ]"), None);
    assert_eq!(target("[ { $out: 'x' } ]"), to(None, "x"));
    assert_eq!(target("[ { $out: { db: 'd', coll: 'x' } } ]"), to(Some("d"), "x"));
    assert_eq!(target("[ { $merge: 'x' } ]"), to(None, "x"));
    assert_eq!(target("[ { $merge: { into: 'x' } } ]"), to(None, "x"));
    assert_eq!(target("[ { $merge: { into: { db: 'd', coll: 'x' } } } ]"), to(Some("d"), "x"));
    // It writes, wherever that is.
    assert_eq!(target("[ { $out: { s3: {} } } ]"), Some((None, None)));
}

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

#[tokio::test]
async fn pipelines_run_and_write_only_where_they_may() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_pipeline_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let people = (0..1005).map(|i| doc! { "_id": i, "a": i % 2 });
    db.collection("people").insert_many(people).await.unwrap();
    db.create_collection("odd").view_on("people".to_string()).pipeline([doc! { "$match": { "a": 1 } }]).await.unwrap();
    let [normal, read_only, careful] =
        [open(&uri, "normal").await, open(&uri, "read_only").await, open(&uri, "confirm_destructive").await];
    let made = || async {
        let names = db.list_collection_names().await.unwrap();
        names.into_iter().filter(|name| name.starts_with("made")).collect::<Vec<_>>()
    };

    let grouped = read("[ { $group: { _id: '$a', n: { $sum: 1 } } }, { $sort: { _id: 1 } } ]");
    let page = read_only.aggregate(&name, "people", &grouped, false).await.unwrap();
    assert_eq!(page.documents, [doc! { "_id": 0, "n": 503 }, doc! { "_id": 1, "n": 502 }]);
    assert_eq!((page.columns.join(" "), page.more), ("_id n".into(), false));
    // No more than fits, and it says so.
    let all = normal.aggregate(&name, "people", &read("[]"), false).await.unwrap();
    assert_eq!((all.documents.len(), all.more), (1000, true));
    assert_eq!(read_only.aggregate(&name, "odd", &read("[]"), false).await.unwrap().documents.len(), 502);
    let wrong = normal.aggregate(&name, "people", &read("[ { $nope: 1 } ]"), false).await.unwrap_err();
    assert!(wrong.starts_with("The server refused this: Unrecognized pipeline stage name"), "{wrong}");

    // A look at a stage stops before it, or after it.
    let look = |count| normal.preview(&name, "people", &grouped, count);
    assert_eq!(look(0).await.unwrap().documents.len(), 20);
    assert_eq!(look(1).await.unwrap().documents.len(), 2);

    for text in ["[ { $match: { a: 1 } }, { $out: 'made' } ]", "[ { $match: { a: 1 } }, { $merge: 'made' } ]"] {
        let writes = read(text);
        assert_eq!(normal.preview(&name, "people", &writes, 1).await.unwrap().documents.len(), 20);
        let why = normal.preview(&name, "people", &writes, 2).await.unwrap_err();
        assert_eq!(why, "This stage writes, so it has no preview.");
        let refused = read_only.aggregate(&name, "people", &writes, true).await.unwrap_err();
        assert!(refused.contains("read-only"), "{refused}");
        assert!(careful.aggregate(&name, "people", &writes, false).await.is_err());
        assert!(made().await.is_empty(), "{text}");

        let page = careful.aggregate(&name, "people", &writes, true).await.unwrap();
        assert!(page.documents.is_empty());
        let written: Vec<Document> = db.collection("made").find(doc! {}).await.unwrap().try_collect().await.unwrap();
        assert_eq!(written.len(), 502);
        db.collection::<Document>("made").drop().await.unwrap();
    }
    db.drop().await.unwrap();
}
