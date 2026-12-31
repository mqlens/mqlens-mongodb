use mongodb::bson::{doc, Document};
use mongodb::{Client, Database};
use mqlens_core::compare::{compare, Choice, Comparison, Counts, Kind, Request, Side, Synced};
use mqlens_core::connect::Connection;
use mqlens_core::oidc_login::no_browser_opener;
use mqlens_core::profiles::{CONFIRM_MSG, READ_ONLY_MSG};
use std::sync::{Arc, Mutex};
use std::time::Duration;

async fn open(uri: &str, mode: &str) -> Arc<Connection> {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Arc::new(Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap())
}

/// Two collections of a database of its own, on a real server.
struct Test {
    uri: String,
    connection: Arc<Connection>,
    db: Database,
}

impl Test {
    async fn new(name: &str) -> Option<Self> {
        let uri = std::env::var("MQLENS_TEST_MONGO_URI").ok()?;
        let client = Client::with_uri_str(&uri).await.unwrap();
        let db = client.database(&format!("mqlens_core_compare_{name}_{}", std::process::id()));
        Some(Self { connection: open(&uri, "normal").await, uri, db })
    }

    async fn fill(&self, source: Vec<Document>, target: Vec<Document>) {
        for (name, documents) in [("src", source), ("dst", target)] {
            let collection = self.db.collection::<Document>(name);
            collection.drop().await.unwrap();
            if !documents.is_empty() {
                collection.insert_many(documents).await.unwrap();
            }
        }
    }

    fn request(&self, key: &str, filter: Document, ignore: &[&str]) -> Request {
        let side = |name: &str| Side {
            connection: self.connection.clone(),
            database: self.db.name().into(),
            collection: name.into(),
        };
        let ignore = ignore.iter().map(|path| path.to_string()).collect();
        Request { source: side("src"), target: side("dst"), key: key.into(), filter, ignore }
    }

    async fn compare(&self, key: &str, filter: Document, ignore: &[&str]) -> Result<Arc<Comparison>, String> {
        compare(self.request(key, filter, ignore), &|_| {}).await.map(Arc::new)
    }

    async fn find(&self, key: i32) -> Option<Document> {
        self.db.collection("dst").find_one(doc! { "_id": key }).await.unwrap()
    }
}

fn all() -> Choice {
    Choice { insert: true, update: true, delete: true, ..Default::default() }
}

fn told(comparison: &Comparison) -> (u64, u64, u64, u64) {
    let Counts { added, changed, removed, same, cut } = comparison.counts;
    assert!(!cut);
    (added, changed, removed, same)
}

async fn sync(comparison: &Arc<Comparison>, choice: &Choice) -> Synced {
    comparison.clone().sync(choice, true, &|_| {}).await.unwrap()
}

/// Inserted, updated, deleted, skipped, failed.
fn done(synced: &Synced) -> (u64, u64, u64, u64, u64) {
    (synced.inserted, synced.updated, synced.deleted, synced.skipped, synced.failed)
}

#[tokio::test]
async fn differences_are_found_and_taken_over() {
    let Some(test) = Test::new("whole").await else { return };
    // More than one batch is the same on both sides; then one of each
    // difference, and what changes in between.
    let same: Vec<Document> = (1000..1450).map(|n| doc! { "_id": n, "n": n }).collect();
    let source = vec![
        doc! { "_id": 1, "n": 1, "at": 1 },
        doc! { "_id": 2, "n": 2, "at": 1, "deep": { "x": 1, "y": [1, 2] } },
        doc! { "_id": 4, "n": 4 },
        doc! { "_id": 5, "a": 1, "b": 2 },
        doc! { "_id": 6, "n": "new" },
    ];
    let target = vec![
        doc! { "_id": 2, "deep": { "y": [2, 1], "x": 1 }, "n": 0, "at": 9, "old": true },
        doc! { "_id": 3, "n": 3 },
        doc! { "_id": 4.0, "n": 4 },
        doc! { "_id": 5, "b": 2, "a": 1 },
        doc! { "_id": 6, "n": "old" },
        doc! { "_id": 7, "n": 7 },
    ];
    test.fill([same.clone(), source].concat(), [same, target].concat()).await;
    let read = Mutex::new(0);
    let comparison = compare(test.request("_id", doc! {}, &["at"]), &|n| *read.lock().unwrap() = n).await.unwrap();
    let comparison = Arc::new(comparison);
    assert_eq!(*read.lock().unwrap(), 455 + 456);
    // 4 has an _id of another number type.
    assert_eq!(told(&comparison), (1, 3, 2, 451));
    let mut list: Vec<_> =
        comparison.differences.iter().map(|one| (one.name(), one.kind(), one.fields().join(", "))).collect();
    list.sort_by(|a, b| a.0.cmp(&b.0));
    let expected = [
        ("1", Kind::Added, ""),
        ("2", Kind::Changed, "n, deep.y, old"),
        ("3", Kind::Removed, ""),
        ("4", Kind::Changed, "_id"),
        ("6", Kind::Changed, "n"),
        ("7", Kind::Removed, ""),
    ];
    assert_eq!(list, expected.map(|(name, kind, fields)| (name.to_string(), kind, fields.to_string())));
    let dst = test.db.collection::<Document>("dst");
    assert_eq!(dst.count_documents(doc! {}).await.unwrap(), 456, "comparing writes nothing");

    // Side by side, the fields are in the same order.
    let at = |name: &str| comparison.differences.iter().position(|one| one.name() == name).unwrap();
    let (left, right) = comparison.open(at("2")).await.unwrap();
    assert_eq!(left.unwrap().keys().collect::<Vec<_>>(), ["_id", "n", "at", "deep"]);
    let right = right.unwrap();
    assert_eq!(right.keys().collect::<Vec<_>>(), ["_id", "n", "at", "deep", "old"]);
    assert_eq!(right.get_document("deep").unwrap().keys().collect::<Vec<_>>(), ["x", "y"]);
    assert_eq!(comparison.open(at("1")).await.unwrap().1, None);
    assert_eq!(comparison.open(at("3")).await.unwrap().0, None);

    for id in [6, 7] {
        dst.update_one(doc! { "_id": id }, doc! { "$set": { "n": "mine" } }).await.unwrap();
    }
    let told = Mutex::new(0);
    let synced = comparison.clone().sync(&all(), true, &|n| *told.lock().unwrap() = n).await.unwrap();
    assert_eq!((done(&synced), synced.held), ((1, 2, 1, 2, 0), false));
    assert_eq!(*told.lock().unwrap(), 6);
    assert_eq!(test.find(1).await, Some(doc! { "_id": 1, "n": 1, "at": 1 }));
    let expected = doc! { "_id": 2, "n": 2, "deep": { "x": 1, "y": [1, 2] }, "at": 9 };
    assert_eq!(test.find(2).await, Some(expected), "an ignored field keeps the target's value");
    assert_eq!(test.find(3).await, None);
    assert_eq!(test.find(4).await, Some(doc! { "_id": 4.0, "n": 4 }), "an update never changes an _id");
    assert_eq!(test.find(6).await, Some(doc! { "_id": 6, "n": "mine" }), "changed since: left alone");
    assert_eq!(test.find(7).await, Some(doc! { "_id": 7, "n": "mine" }));
    test.db.drop().await.unwrap();
}

#[tokio::test]
async fn only_what_was_chosen_is_written() {
    let Some(test) = Test::new("choice").await else { return };
    let source = vec![doc! { "_id": 1 }, doc! { "_id": 2 }, doc! { "_id": 3, "v": 1 }];
    test.fill(source, vec![doc! { "_id": 3, "v": 0 }, doc! { "_id": 4 }]).await;
    let comparison = test.compare("_id", doc! {}, &[]).await.unwrap();
    let place = comparison.differences.iter().position(|one| one.name() == "1").unwrap();
    let choice = Choice { insert: true, left_out: [place].into(), ..Default::default() };
    assert_eq!(done(&sync(&comparison, &choice).await), (1, 0, 0, 0, 0));
    assert!(test.find(1).await.is_none() && test.find(2).await.is_some() && test.find(4).await.is_some());

    let refused = |choice: Choice, confirmed: bool| {
        let comparison = comparison.clone();
        async move { comparison.sync(&choice, confirmed, &|_| {}).await.unwrap_err() }
    };
    let delete = Choice { delete: true, ..Default::default() };
    let update = Choice { update: true, ..Default::default() };
    assert_eq!(refused(Choice::default(), true).await, "Choose what to take over.");
    assert_eq!(refused(delete.clone(), false).await, CONFIRM_MSG, "on every connection");
    let through = |mode: &'static str| {
        let test = &test;
        async move {
            let mut request = test.request("_id", doc! {}, &[]);
            request.target.connection = open(&test.uri, mode).await;
            Arc::new(compare(request, &|_| {}).await.unwrap())
        }
    };
    let guarded = through("confirm_destructive").await;
    assert_eq!(guarded.clone().sync(&update, false, &|_| {}).await.unwrap_err(), CONFIRM_MSG);
    // What there is nothing of needs no confirmation.
    let left_out = (0..guarded.differences.len()).filter(|ix| guarded.differences[*ix].kind() != Kind::Added).collect();
    let mild = Choice { left_out, ..all() };
    assert_eq!(guarded.sync(&mild, false, &|_| {}).await.unwrap().inserted, 1);
    let fixed = through("read_only").await;
    assert_eq!(fixed.sync(&all(), true, &|_| {}).await.unwrap_err(), READ_ONLY_MSG);
    assert_eq!(test.find(3).await, Some(doc! { "_id": 3, "v": 0 }));
    test.db.drop().await.unwrap();
}

#[tokio::test]
async fn another_field_can_say_which_belong_together() {
    let Some(test) = Test::new("key").await else { return };
    // A document that only one side's filter finds is a change, never an extra.
    let source = vec![doc! { "_id": 1, "sku": "a", "on": false }, doc! { "_id": 2, "sku": "b", "on": true }];
    let target = vec![doc! { "_id": 11, "sku": "a", "on": true }, doc! { "_id": 12, "sku": "b", "on": true }];
    test.fill(source, target).await;
    let comparison = test.compare("sku", doc! { "on": true }, &[]).await.unwrap();
    assert_eq!(told(&comparison), (0, 1, 0, 1));
    assert_eq!(done(&sync(&comparison, &all()).await), (0, 1, 0, 0, 0));
    assert_eq!(test.find(11).await, Some(doc! { "_id": 11, "sku": "a", "on": false }));

    // An insert that the target's own _id is in the way of is told, not forced.
    test.db.collection("src").insert_one(doc! { "_id": 11, "sku": "c" }).await.unwrap();
    let synced = sync(&test.compare("sku", doc! {}, &[]).await.unwrap(), &all()).await;
    assert_eq!(done(&synced), (0, 0, 0, 0, 1));
    assert!(synced.failures[0].0 == "c" && synced.failures[0].1.contains("E11000"), "{synced:?}");

    // Two that the filter leaves out may share a value, but not with a compared one.
    let source =
        vec![doc! { "_id": 1, "sku": "a", "on": true }, doc! { "_id": 2, "sku": "x" }, doc! { "_id": 3, "sku": "x" }];
    test.fill(source, vec![doc! { "_id": 11, "sku": "a", "on": true }]).await;
    let comparison = test.compare("sku", doc! { "on": true }, &[]).await.unwrap();
    assert_eq!(told(&comparison), (0, 0, 0, 1));
    test.db.collection("src").insert_one(doc! { "_id": 4, "sku": "a" }).await.unwrap();
    let shared = "share the same \"sku\"";
    let error = test.compare("sku", doc! { "on": true, "_id": { "$lt": 4 } }, &[]).await.err().unwrap();
    assert!(error.contains(shared), "{error}");

    // A field that does not tell documents apart is refused.
    test.fill(vec![doc! { "_id": 1, "sku": "b" }], vec![doc! { "_id": 2, "sku": "b" }, doc! { "_id": 3, "sku": "b" }])
        .await;
    assert!(test.compare("sku", doc! {}, &[]).await.err().unwrap().contains(shared));
    test.fill(vec![doc! { "_id": 1, "sku": "b" }], vec![doc! { "_id": 2 }]).await;
    assert!(test.compare("sku", doc! {}, &[]).await.err().unwrap().contains("no single value in \"sku\""));

    let refused = |key: &'static str, ignore: &'static [&'static str]| {
        let test = &test;
        async move { test.compare(key, doc! {}, ignore).await.err().unwrap() }
    };
    assert_eq!(refused(" ", &[]).await, "Type the field that tells which documents belong together.");
    assert_eq!(refused("sku", &["sku"]).await, "The field that documents are matched by cannot be ignored.");
    assert_eq!(refused("a.b", &["a"]).await, "The field that documents are matched by cannot be ignored.");
    let mut itself = test.request("_id", doc! {}, &[]);
    itself.target = itself.source.clone();
    assert_eq!(compare(itself, &|_| {}).await.err().unwrap(), "Choose two different collections.");
    test.db.drop().await.unwrap();
}

#[tokio::test]
async fn nothing_is_deleted_unless_all_else_was_written() {
    let Some(test) = Test::new("held").await else { return };
    // A changed key looks like an insert and a delete.
    test.fill(vec![doc! { "_id": 1, "sku": "new" }], vec![doc! { "_id": 1, "sku": "old" }]).await;
    let comparison = test.compare("sku", doc! {}, &[]).await.unwrap();
    assert_eq!(told(&comparison), (1, 0, 1, 0));
    let synced = sync(&comparison, &all()).await;
    assert_eq!((done(&synced), synced.held), ((0, 0, 0, 1, 1), true));
    let old = Some(doc! { "_id": 1, "sku": "old" });
    assert_eq!(test.find(1).await, old);

    // The same when the insert is skipped, as its source changed since.
    let comparison = test.compare("sku", doc! {}, &[]).await.unwrap();
    test.db.collection::<Document>("src").update_one(doc! { "_id": 1 }, doc! { "$set": { "n": 2 } }).await.unwrap();
    let synced = sync(&comparison, &all()).await;
    assert_eq!((done(&synced), synced.held), ((0, 0, 0, 2, 0), true));
    assert_eq!(test.find(1).await, old, "the only copy left");

    // One that the server refuses does not hold up the other updates.
    let mail = |mails: [&str; 3]| (1..).zip(mails).map(|(id, mail)| doc! { "_id": id, "mail": mail }).collect();
    test.fill(mail(["b", "b", "d"]), mail(["a", "b", "c"])).await;
    let only = doc! { "createIndexes": "dst", "indexes": [{ "key": { "mail": 1 }, "name": "mail", "unique": true }] };
    test.db.run_command(only).await.unwrap();
    assert_eq!(done(&sync(&test.compare("_id", doc! {}, &[]).await.unwrap(), &all()).await), (0, 1, 0, 0, 1));

    // An ignored value that the new document has no place for is kept. Fields
    // named like a type are plain fields.
    let odd = doc! { "_id": 2, "v": { "$numberLong": "7", "other": 1 } };
    test.fill(vec![doc! { "_id": 1, "meta": "new" }, odd.clone()], vec![doc! { "_id": 1, "meta": { "at": 3 } }]).await;
    let synced = sync(&test.compare("_id", doc! {}, &["meta.at"]).await.unwrap(), &all()).await;
    assert_eq!(done(&synced), (1, 0, 0, 0, 1));
    assert!(synced.failures[0].1.contains("meta.at"));
    assert_eq!(test.find(1).await, Some(doc! { "_id": 1, "meta": { "at": 3 } }));
    let left = test.compare("_id", doc! {}, &["meta"]).await.unwrap();
    assert_eq!(told(&left), (0, 0, 0, 2), "written as it was");
    test.db.drop().await.unwrap();
}

#[tokio::test]
async fn what_turned_up_on_the_other_side_since_is_left_alone() {
    let Some(test) = Test::new("since").await else { return };
    test.fill(vec![doc! { "_id": 1, "sku": "a" }], vec![doc! { "_id": 2, "sku": "b" }]).await;
    let comparison = test.compare("sku", doc! {}, &[]).await.unwrap();
    test.db.collection("dst").insert_one(doc! { "_id": 11, "sku": "a" }).await.unwrap();
    test.db.collection("src").insert_one(doc! { "_id": 12, "sku": "b" }).await.unwrap();
    assert_eq!(done(&sync(&comparison, &Choice { delete: false, ..all() }).await), (0, 0, 0, 1, 0));
    assert_eq!(done(&sync(&comparison, &Choice { insert: false, ..all() }).await), (0, 0, 0, 1, 0));
    assert!(test.find(1).await.is_none() && test.find(2).await.is_some());
    test.db.drop().await.unwrap();
}

#[tokio::test]
async fn a_stopped_sync_finishes_the_write_it_is_at() {
    let Some(test) = Test::new("stop").await else { return };
    test.fill((0..3000).map(|id| doc! { "_id": id }).collect(), vec![]).await;
    let comparison = test.compare("_id", doc! {}, &[]).await.unwrap();
    let (began, begun) = tokio::sync::oneshot::channel();
    let began = Mutex::new(Some(began));
    let running = tokio::spawn(async move {
        let tell = |_| drop(began.lock().unwrap().take().map(|began| began.send(())));
        comparison.sync(&all(), true, &tell).await
    });
    begun.await.unwrap();
    running.abort();
    tokio::time::sleep(Duration::from_millis(300)).await;
    let dst = test.db.collection::<Document>("dst");
    let some = dst.count_documents(doc! {}).await.unwrap();
    assert!(some > 0 && some < 3000, "{some}");
    tokio::time::sleep(Duration::from_millis(300)).await;
    assert_eq!(dst.count_documents(doc! {}).await.unwrap(), some);
    test.db.drop().await.unwrap();
}
