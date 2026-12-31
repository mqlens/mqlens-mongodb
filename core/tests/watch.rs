use mongodb::bson::{doc, Document};
use mqlens_core::connect::Connection;
use mqlens_core::oidc_login::no_browser_opener;
use mqlens_core::watch::{Change, Step, Watch};
use std::time::Duration;

async fn open(uri: &str) -> Connection {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": "read_only" });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

async fn next(watch: &mut Watch) -> Option<Change> {
    let found = async {
        loop {
            match watch.next().await.unwrap() {
                Step::Change(change) => return Some(change),
                Step::Nothing => {}
                Step::Over => return None,
            }
        }
    };
    tokio::time::timeout(Duration::from_secs(10), found).await.expect("a change")
}

#[tokio::test]
async fn changes_are_followed() {
    // A replica set of one, with directConnection=true.
    let Ok(uri) = std::env::var("MQLENS_TEST_REPLICA_URI") else {
        return;
    };
    let name = format!("mqlens_core_watch_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let orders = db.collection::<Document>("orders");
    let connection = open(&uri).await;
    db.create_collection("orders").await.unwrap();

    let mut watch = connection.watch(Some(&name), None, &[], None).await.unwrap();
    let odd = doc! { "$numberLong": "7" };
    orders.insert_one(doc! { "_id": "ORD-1", "status": "paid", "note": "x", "odd": odd }).await.unwrap();
    let change = next(&mut watch).await.unwrap();
    assert_eq!((change.kind.as_str(), change.label.as_str()), ("insert", "Insert"));
    assert_eq!((change.database.as_str(), change.collection.as_str()), (name.as_str(), "orders"));
    assert_eq!((change.document.as_str(), change.wrote.as_str()), ("ORD-1", "Whole document"));
    assert!(change.at.ends_with(" UTC"), "{}", change.at);
    assert!(change.text.contains("status: \"paid\"") && !change.text.contains("ns"), "{}", change.text);

    let edit = doc! { "$set": { "status": "shipped", "city": "Tokyo" }, "$unset": { "note": "" } };
    orders.update_one(doc! { "_id": "ORD-1" }, edit).await.unwrap();
    let update = next(&mut watch).await.unwrap();
    assert_eq!((update.label.as_str(), update.wrote.as_str()), ("Update", "3 fields"));
    for part in ["status: \"shipped\"", "city: \"Tokyo\"", "removedFields: [\"note\"]"] {
        assert!(update.text.contains(part), "{}", update.text);
    }
    assert!(!update.text.contains("truncatedArrays"), "{}", update.text);
    let now = connection.changed_document(&update).await.unwrap().unwrap();
    assert!(now.contains("city: \"Tokyo\"") && !now.contains("note"), "{now}");

    // What happens after a position is told from there, once.
    let position = watch.position();
    drop(watch);
    orders.replace_one(doc! { "_id": "ORD-1" }, doc! { "a": 1 }).await.unwrap();
    orders.update_one(doc! { "_id": "ORD-1" }, doc! { "$set": { "a": 2 } }).await.unwrap();
    orders.delete_one(doc! { "_id": "ORD-1" }).await.unwrap();
    let kinds = ["replace", "delete"];
    let mut watch = connection.watch(Some(&name), None, &kinds, position).await.unwrap();
    let change = next(&mut watch).await.unwrap();
    assert_eq!((change.label.as_str(), change.wrote.as_str()), ("Replace", "Whole document"));
    let change = next(&mut watch).await.unwrap();
    assert_eq!((change.label.as_str(), change.wrote.as_str()), ("Delete", ""));
    assert_eq!(connection.changed_document(&change).await.unwrap(), None);
    drop(watch);

    // Of one collection, until it is dropped. It can go on after that.
    let mut watch = connection.watch(Some(&name), Some("orders"), &[], None).await.unwrap();
    db.collection("other").insert_one(doc! { "_id": 1 }).await.unwrap();
    orders.insert_one(doc! { "_id": 2 }).await.unwrap();
    assert_eq!(next(&mut watch).await.unwrap().document, "2");
    orders.drop().await.unwrap();
    let change = next(&mut watch).await.unwrap();
    assert_eq!((change.label.as_str(), change.document.as_str()), ("Drop", ""));
    while next(&mut watch).await.is_some() {}
    let position = watch.position();
    orders.insert_one(doc! { "_id": 3 }).await.unwrap();
    let mut watch = connection.watch(Some(&name), Some("orders"), &["insert"], position).await.unwrap();
    assert_eq!(next(&mut watch).await.unwrap().document, "3");

    // Of the whole server.
    let mut watch = connection.watch(None, None, &["dropDatabase"], None).await.unwrap();
    db.drop().await.unwrap();
    let change = next(&mut watch).await.unwrap();
    assert_eq!((change.label.as_str(), change.database.as_str()), ("Drop database", name.as_str()));
}

#[tokio::test]
async fn a_server_that_stands_alone_cannot_be_watched() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let watch = open(&uri).await.watch(None, None, &[], None).await;
    assert_eq!(
        watch.err().unwrap(),
        "Changes can only be watched on a replica set or a sharded cluster. This server stands alone."
    );
}
