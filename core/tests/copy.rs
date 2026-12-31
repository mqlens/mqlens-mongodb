use mongodb::bson::{doc, Bson, Document};
use mongodb::{Client, Database};
use mqlens_core::connect::Connection;
use mqlens_core::copy::{Copied, Copy, There};
use mqlens_core::oidc_login::no_browser_opener;
use std::sync::Mutex;
use std::time::Duration;

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

/// Needs a real server, named as in connect.rs. Copies between two databases.
async fn server(test: &str) -> Option<(String, Database, Database)> {
    let uri = std::env::var("MQLENS_TEST_MONGO_URI").ok()?;
    let client = Client::with_uri_str(&uri).await.unwrap();
    let name = |side| format!("mqlens_core_copy_{test}_{side}_{}", std::process::id());
    let (from, to) = (client.database(&name("from")), client.database(&name("to")));
    Some((uri, from, to))
}

fn copy(names: &[&str], there: There) -> Copy {
    let names = names.iter().map(|name| (name.to_string(), name.to_string())).collect();
    Copy { names, there, indexes: true, filter: Document::new() }
}

async fn described(database: &Database, name: &str) -> Document {
    let ask = doc! { "listCollections": 1, "filter": { "name": name } };
    let told = database.run_command(ask).await.unwrap();
    let found = told.get_document("cursor").unwrap().get_array("firstBatch").unwrap();
    found[0].as_document().unwrap().get_document("options").unwrap().clone()
}

async fn count(database: &Database, name: &str, filter: Document) -> u64 {
    database.collection::<Document>(name).count_documents(filter).await.unwrap()
}

async fn fill(database: &Database, name: &str, ids: std::ops::Range<i32>, v: &str) {
    let documents = ids.map(|id| doc! { "_id": id, "v": v });
    database.collection(name).insert_many(documents).await.unwrap();
}

async fn clean(from: Database, to: Database) {
    from.drop().await.unwrap();
    to.drop().await.unwrap();
}

#[tokio::test]
async fn collections_arrive_as_they_were() {
    let Some((uri, from, to)) = server("whole").await else { return };
    let connection = open(&uri, "normal").await;
    let order = doc! { "locale": "en", "strength": 2 };
    let words = doc! {
        "create": "words",
        "collation": &order,
        "validator": { "v": { "$type": "string" } },
        "validationAction": "warn",
    };
    from.run_command(words).await.unwrap();
    fill(&from, "words", 0..1200, "a").await;
    // Stored before there were rules, which let nothing in now.
    from.collection("words").insert_one(doc! { "_id": 5000, "v": 1 }).await.unwrap();
    from.run_command(doc! { "collMod": "words", "validationAction": "error" }).await.unwrap();
    let indexes = doc! { "createIndexes": "words", "indexes": [
        { "key": { "v": 1 }, "name": "by_v" },
        { "key": { "w": 1 }, "name": "exact", "collation": { "locale": "simple" }, "sparse": true },
    ] };
    from.run_command(indexes).await.unwrap();
    from.run_command(doc! { "create": "some", "viewOn": "words", "pipeline": [{ "$match": { "v": "a" } }] })
        .await
        .unwrap();
    from.run_command(doc! { "create": "heat", "timeseries": { "timeField": "at", "granularity": "minutes" } })
        .await
        .unwrap();
    from.collection("heat").insert_one(doc! { "at": mongodb::bson::DateTime::now(), "t": 1 }).await.unwrap();

    let told = Mutex::new(Vec::new());
    let tell = |count| told.lock().unwrap().push(count);
    let names = ["words", "some", "heat"];
    let done =
        connection.copy(from.name(), &connection, to.name(), &copy(&names, There::Keep), false, &tell).await.unwrap();
    assert_eq!(done, Copied { collections: 3, added: 1202, indexes: 2, ..Default::default() });
    assert_eq!(told.into_inner().unwrap(), [500, 1000, 1201, 1202]);
    for name in names {
        assert_eq!(described(&to, name).await, described(&from, name).await, "{name}");
        assert_eq!(count(&to, name, doc! {}).await, count(&from, name, doc! {}).await, "{name}");
    }
    let list = |database: Database| async move {
        let mut found = mqlens_core::indexes::list(&database, "words").await.unwrap();
        found.sort_by_key(|spec| spec.get_str("name").unwrap().to_string());
        found
    };
    assert_eq!(list(to.clone()).await, list(from.clone()).await);

    // Under another name, without indexes, and only some of it.
    let part = Copy {
        names: vec![("words".into(), "few".into())],
        there: There::Keep,
        indexes: false,
        filter: doc! { "_id": { "$lt": 10 } },
    };
    let done = connection.copy(from.name(), &connection, from.name(), &part, false, &|_| {}).await.unwrap();
    assert_eq!(done, Copied { collections: 1, added: 10, ..Default::default() });
    clean(from, to).await;
}

#[tokio::test]
async fn what_is_there_is_kept_or_replaced() {
    let Some((uri, from, to)) = server("there").await else { return };
    let connection = open(&uri, "normal").await;
    let run = |there: There, names: &'static [&'static str]| {
        let (connection, from, to) = (&connection, from.name(), to.name());
        async move { connection.copy(from, connection, to, &copy(names, there), true, &|_| {}).await }
    };
    fill(&from, "c", 0..20, "new").await;
    fill(&from, "d", 0..5, "new").await;
    fill(&to, "c", 10..30, "old").await;

    let done = run(There::Skip, &["c", "d"]).await.unwrap();
    let left = vec!["c".to_string()];
    assert_eq!(done, Copied { collections: 1, added: 5, left, ..Default::default() });
    assert_eq!(count(&to, "c", doc! { "v": "old" }).await, 20);

    let done = run(There::Keep, &["c"]).await.unwrap();
    assert_eq!(done, Copied { collections: 1, added: 10, kept: 10, ..Default::default() });
    assert_eq!(count(&to, "c", doc! { "v": "old" }).await, 20);

    let done = run(There::Replace, &["c"]).await.unwrap();
    assert_eq!(done, Copied { collections: 1, added: 20, ..Default::default() });
    assert_eq!(count(&to, "c", doc! { "v": "new" }).await, 20);
    assert_eq!(count(&to, "c", doc! {}).await, 20);

    // A view takes the new pipeline.
    let view = |v: &str| doc! { "create": "view", "viewOn": "c", "pipeline": [{ "$match": { "v": v } }] };
    from.run_command(view("new")).await.unwrap();
    to.run_command(view("old")).await.unwrap();
    assert_eq!(run(There::Keep, &["view"]).await.unwrap().left, ["view"]);
    assert_eq!(run(There::Replace, &["view"]).await.unwrap().collections, 1);
    assert_eq!(described(&to, "view").await, described(&from, "view").await);

    // An index that deletes old documents would do so to those that are there.
    let old = mongodb::bson::DateTime::from_millis(0);
    from.collection("log").insert_one(doc! { "_id": 1 }).await.unwrap();
    to.collection("log").insert_one(doc! { "_id": 2, "at": old }).await.unwrap();
    let expiring = doc! { "key": { "at": 1 }, "name": "old", "expireAfterSeconds": 60 };
    let indexes = doc! { "createIndexes": "log", "indexes": [expiring, { "key": { "b": 1 }, "name": "b" }] };
    from.run_command(indexes).await.unwrap();
    let done = run(There::Keep, &["log"]).await.unwrap();
    assert_eq!(done, Copied { collections: 1, added: 1, indexes: 1, expiring: 1, ..Default::default() });
    let done = run(There::Replace, &["log"]).await.unwrap();
    assert_eq!(done, Copied { collections: 1, added: 1, indexes: 2, ..Default::default() });

    // What fails does not hold up the rest, nor harm what is there.
    fill(&from, "view2", 0..1, "new").await;
    to.run_command(doc! { "create": "view2", "viewOn": "c", "pipeline": [] }).await.unwrap();
    to.run_command(doc! { "create": "u" }).await.unwrap();
    let only = doc! { "createIndexes": "u", "indexes": [{ "key": { "v": 1 }, "name": "only", "unique": true }] };
    to.run_command(only).await.unwrap();
    fill(&from, "u", 0..2, "same").await;
    let done = run(There::Keep, &["view2", "gone", "u", "d"]).await.unwrap();
    let failed: Vec<_> = done.failed.iter().map(|(name, why)| (name.as_str(), why.as_str())).collect();
    assert_eq!(failed[0], ("view2", "It is a view there, and a collection here."));
    assert_eq!(failed[1], ("gone", "There is no collection gone."));
    assert!(failed[2].0 == "u" && failed[2].1.contains("E11000"), "{failed:?}");
    assert_eq!((done.collections, done.kept), (1, 5));
    clean(from, to).await;
}

#[tokio::test]
async fn stopping_a_replacement_keeps_the_old() {
    let Some((uri, from, to)) = server("stop").await else { return };
    let connection = std::sync::Arc::new(open(&uri, "normal").await);
    fill(&from, "c", 0..20_000, "new").await;
    fill(&to, "c", 0..3, "old").await;
    let (began, begun) = tokio::sync::oneshot::channel();
    let began = Mutex::new(Some(began));
    let (source, target) = (from.name().to_string(), to.name().to_string());
    let running = tokio::spawn(async move {
        let tell = |_| drop(began.lock().unwrap().take().map(|began| began.send(())));
        connection.copy(&source, &connection, &target, &copy(&["c"], There::Replace), true, &tell).await
    });
    begun.await.unwrap();
    running.abort();
    for _ in 0..100 {
        tokio::time::sleep(Duration::from_millis(50)).await;
        if to.list_collection_names().await.unwrap() == ["c"] {
            break;
        }
    }
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(to.list_collection_names().await.unwrap(), ["c"]);
    assert_eq!(count(&to, "c", doc! { "v": "old" }).await, 3);
    clean(from, to).await;
}

#[tokio::test]
async fn copies_are_guarded() {
    let Some((uri, from, to)) = server("guard").await else { return };
    fill(&from, "c", 0..2, "new").await;
    fill(&to, "c", 0..3, "old").await;
    let (normal, guarded, fixed) =
        (open(&uri, "normal").await, open(&uri, "confirm_destructive").await, open(&uri, "read_only").await);
    let (source, target) = (from.name(), to.name());
    let (keep, replace) = (copy(&["c"], There::Keep), copy(&["c"], There::Replace));
    let quiet = |_| {};

    assert!(normal.copy(source, &fixed, target, &keep, true, &quiet).await.is_err());
    // Reading is all that a read-only connection has to do here.
    assert!(fixed.copy(source, &guarded, target, &keep, false, &quiet).await.is_ok());
    // Only what is there needs a confirmation, as it is when its turn comes.
    let mixed = copy(&["new", "c"], There::Replace);
    fill(&from, "new", 0..1, "new").await;
    let done = normal.copy(source, &guarded, target, &mixed, false, &quiet).await.unwrap();
    assert_eq!((done.collections, done.failed.len()), (1, 1));
    assert_eq!(done.failed[0].1, mqlens_core::profiles::CONFIRM_MSG);
    assert_eq!(count(&to, "c", doc! { "v": "old" }).await, 3);
    assert!(normal.copy(source, &guarded, target, &replace, true, &quiet).await.is_ok());
    assert_eq!(count(&to, "c", doc! {}).await, 2);

    let onto_itself = normal.copy(source, &normal, source, &replace, true, &quiet).await.unwrap_err();
    assert_eq!(onto_itself, "This would copy c onto itself.");
    // Through another connection nobody can tell, but nothing is lost.
    assert!(normal.copy(source, &guarded, source, &replace, true, &quiet).await.is_ok());
    assert_eq!(count(&from, "c", doc! { "v": "new" }).await, 2);
    for own in ["local", "config"] {
        assert!(normal.copy(source, &normal, own, &keep, true, &quiet).await.is_err(), "{own}");
    }
    let system = Copy { names: vec![("c".into(), "system.c".into())], ..copy(&[], There::Keep) };
    assert!(normal.copy(source, &normal, target, &system, true, &quiet).await.is_err());
    let twice = Copy { names: vec![("c".into(), "x".into()), ("d".into(), "x".into())], ..copy(&[], There::Keep) };
    let twice = normal.copy(source, &normal, target, &twice, true, &quiet).await.unwrap_err();
    assert_eq!(twice, "Two collections cannot both be called x.");
    clean(from, to).await;
}

/// Between servers of different versions.
#[tokio::test]
async fn copies_go_to_another_server() {
    let Some((uri, from, to)) = server("servers").await else { return };
    let Ok(other) = std::env::var("MQLENS_TEST_REPLICA_URI") else { return };
    let to = Client::with_uri_str(&other).await.unwrap().database(to.name());
    fill(&from, "c", 0..700, "new").await;
    from.collection("c").insert_one(doc! { "_id": 7.5, "deep": { "x": [Bson::Null, Bson::MinKey] } }).await.unwrap();
    let (here, there) = (open(&uri, "read_only").await, open(&other, "normal").await);
    let done = here.copy(from.name(), &there, to.name(), &copy(&["c"], There::Keep), false, &|_| {}).await.unwrap();
    assert_eq!(done, Copied { collections: 1, added: 701, ..Default::default() });
    assert_eq!(count(&to, "c", doc! { "deep.x": Bson::MinKey }).await, 1);
    clean(from, to).await;
}
