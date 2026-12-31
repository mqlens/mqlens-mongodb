use mongodb::bson::{doc, DateTime, Document};
use mqlens_core::connect::Connection;
use mqlens_core::monitor::{Cluster, Operation, Status};
use mqlens_core::oidc_login::no_browser_opener;
use std::time::Duration;

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

#[test]
fn an_operation_is_read_as_people_say_it() {
    let read = |operation: Document| Operation::read(&operation);
    let find = read(doc! {
        "opid": "shard01:482113", "op": "query", "ns": "shop.events", "microsecs_running": 18_400_000_i64,
        "planSummary": "COLLSCAN", "appName": "billing-worker", "client_s": "10.0.4.18:5100",
        "effectiveUsers": [{ "user": "app_reader", "db": "admin" }], "waitingForLock": true,
        "command": { "find": "events", "filter": { "a": 1 }, "lsid": { "id": 1 }, "$db": "shop" },
    });
    assert_eq!((find.id.as_str(), find.kind.as_str(), find.place.as_str()), ("shard01:482113", "Find", "shop.events"));
    assert_eq!((find.plan.as_str(), find.running.as_str()), ("Collection scan", "18 s"));
    assert_eq!((find.client.as_str(), find.address.as_str()), ("billing-worker", "10.0.4.18:5100"));
    assert_eq!((find.user.as_str(), find.waiting), ("app_reader", true));
    assert!(find.text.contains("filter") && !find.text.contains("lsid") && !find.text.contains("$db"), "{}", find.text);

    let update = read(
        doc! { "opid": 7, "op": "update", "ns": "shop.orders", "planSummary": "IXSCAN { a: 1 }", "microsecs_running": 812_000 },
    );
    assert_eq!((update.id.as_str(), update.kind.as_str(), update.running.as_str()), ("7", "Update", "0.8 s"));
    assert_eq!(update.plan, "Index scan");
    let build = read(doc! {
        "opid": 8, "op": "command", "ns": "shop.$cmd", "secs_running": 200, "client": "10.0.4.19:1",
        "command": { "createIndexes": "orders" }, "msg": "Index Build: scanning collection",
        "progress": { "done": 1200, "total": 4800_i64 },
    });
    assert_eq!(
        (build.kind.as_str(), build.place.as_str(), build.running.as_str()),
        ("Create indexes", "shop", "3 min 20 s")
    );
    assert_eq!(
        (build.client.as_str(), build.progress.as_str()),
        ("10.0.4.19:1", "Index Build: scanning collection, 25%")
    );
}

#[test]
fn rates_come_from_two_looks() {
    let look = |millis: i64, query: i64, sent: i64| {
        let counters = doc! { "query": query, "getmore": 5, "insert": 1 };
        Status::read(&doc! {
            "uptimeMillis": millis, "uptime": millis / 1000, "opcounters": counters,
            "network": { "bytesIn": 10, "bytesOut": sent },
            "connections": { "current": 148, "available": 52, "active": 12 },
            "wiredTiger": { "cache": { "bytes currently in the cache": 25_i64, "maximum bytes configured": 100.0 } },
        })
    };
    let (first, second) = (look(10_000, 100, 1000), look(12_000, 150, 5000));
    assert_eq!((first.open, first.most, first.active, first.cache), (148, 200, Some(12), Some((25, 100))));
    let rates = second.since(&first).unwrap();
    assert_eq!((rates.query, rates.insert, rates.sent, rates.received), (25.0, 0.0, 2000.0, 0.0));
    // Nothing can be told over a restart, or from one look.
    assert!(first.since(&second).is_none());
    assert!(first.since(&first).is_none());
}

#[test]
fn members_are_told_apart() {
    let at = |millis: i64| DateTime::from_millis(1_800_000_000_000 + millis);
    let cluster = Cluster::read(&doc! { "set": "rs0", "members": [
        { "name": "a:1", "stateStr": "PRIMARY", "health": 1.0, "uptime": 90_000, "optimeDate": at(41_000), "self": true },
        { "name": "b:1", "stateStr": "SECONDARY", "health": 1.0, "uptime": 60, "optimeDate": at(0), "pingMs": 28_i64, "syncSourceHost": "a:1" },
        { "name": "c:1", "stateStr": "(not reachable/healthy)", "health": 0.0, "uptime": 0, "optimeDate": at(-1), "lastHeartbeatMessage": "refused" },
    ] });
    let Cluster::Set { name, members } = cluster else { panic!() };
    assert_eq!(name, "rs0");
    let [a, b, c] = &members[..] else { panic!() };
    assert_eq!((a.state.as_str(), a.behind, a.up.as_str(), a.ping), ("Primary", None, "1 day 1 h", None));
    assert_eq!((b.state.as_str(), b.behind, b.ping, b.from.as_str()), ("Secondary", Some(41.0), Some(28), "a:1"));
    assert_eq!((c.reachable, c.behind, c.state.as_str(), c.said.as_str()), (false, None, "Not reachable", "refused"));
}

#[tokio::test]
async fn an_operation_can_be_seen_and_stopped() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_monitor_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    db.collection("slow").insert_one(doc! { "_id": 1 }).await.unwrap();
    let slow = db.collection::<Document>("slow");
    let slow = tokio::spawn(async move { slow.find_one(doc! { "$where": "sleep(20000) || true" }).await });
    let connection = open(&uri, "normal").await;
    let place = format!("{name}.slow");
    let mut found = None;
    for _ in 0..50 {
        let (operations, all) = connection.operations().await.unwrap();
        assert!(all);
        // The question itself is not one of them.
        assert!(!operations.iter().any(|operation| operation.text.contains("$currentOp")));
        found = operations.into_iter().find(|operation| operation.place == place);
        if found.is_some() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(50)).await;
    }
    let found = found.expect("the slow one");
    assert_eq!(found.kind, "Find");
    assert!(open(&uri, "read_only").await.stop_operation(&found).await.is_err());
    assert!(!slow.is_finished());
    connection.stop_operation(&found).await.unwrap();
    let error = tokio::time::timeout(Duration::from_secs(8), slow).await.unwrap().unwrap().unwrap_err();
    assert!(error.to_string().contains("interrupted"), "{error}");

    let status = connection.status().await.unwrap();
    assert!(status.version.starts_with(char::is_numeric) && status.open > 0 && status.cache.is_some());
    assert!(matches!(connection.cluster().await.unwrap(), Cluster::Alone));
    db.drop().await.unwrap();
}

#[tokio::test]
async fn what_may_not_be_seen_is_said() {
    let Ok(uri) = std::env::var("MQLENS_TEST_AUTH_URI") else {
        return;
    };
    let name = format!("mqlens_core_monitor_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    db.run_command(doc! { "createUser": "ann", "pwd": "fixture-password", "roles": ["read"] }).await.unwrap();
    let host = uri.rsplit('@').next().unwrap();
    let ann = open(&format!("mongodb://ann:fixture-password@{host}/?authSource={name}"), "normal").await;
    // One's own operations can always be seen.
    let own = ann.operations().await;
    let status = ann.status().await;
    db.run_command(doc! { "dropUser": "ann" }).await.unwrap();
    assert!(!own.unwrap().1);
    let error = status.unwrap_err();
    assert!(error.ends_with("Monitoring needs the clusterMonitor role."), "{error}");
}

#[tokio::test]
async fn slow_operations_are_collected_by_shape() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_profile_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let orders = db.collection::<Document>("orders");
    let many = (0..300).map(|n| doc! { "_id": n, "total": n, "tags": ["a"] });
    orders.insert_many(many).await.unwrap();
    let connection = open(&uri, "normal").await;
    let before = connection.profiling(&name).await.unwrap();
    assert_eq!(before.level, 0);
    assert!(open(&uri, "read_only").await.set_profiling(&name, 2, before.slow).await.is_err());
    assert_eq!(connection.profiling(&name).await.unwrap().level, 0);
    connection.set_profiling(&name, 2, before.slow).await.unwrap();
    assert_eq!(connection.profiling(&name).await.unwrap().level, 2);

    for total in [5, 6] {
        orders.find_one(doc! { "total": { "$gt": total }, "tags": { "$in": ["a", "b"] } }).await.unwrap();
    }
    let mut all = orders.find(doc! { "total": { "$gte": 0 } }).batch_size(200).await.unwrap();
    while all.advance().await.unwrap() {}
    orders.update_one(doc! { "_id": 4 }, doc! { "$set": { "total": 1 } }).await.unwrap();
    let stages = [doc! { "$match": { "total": 1 } }, doc! { "$group": { "_id": "$tags" } }];
    orders.aggregate(stages).await.unwrap().advance().await.unwrap();
    // Looking is not counted.
    connection.profiled(&name).await.unwrap();
    connection.set_profiling(&name, 0, before.slow).await.unwrap();

    let shapes = connection.profiled(&name).await.unwrap();
    let found = |kind: &str, part: &str| {
        let mut found = shapes.iter().filter(|shape| shape.kind == kind && shape.shape.contains(part));
        found.next().unwrap_or_else(|| panic!("{kind} {part} in {shapes:#?}")).clone()
    };
    let find = found("Find", "{ total: { $gt: ? }, tags: { $in: ? } }");
    assert_eq!((find.count, find.collection.as_str(), find.plan.as_str()), (2, "orders", "Collection scan"));
    assert!(find.text.contains("$gt: ") && find.last.ends_with(" UTC"), "{find:?}");
    assert_eq!(found("Get more", "{ total: { $gte: ? } }").count, 1);
    assert_eq!(found("Update", "{ _id: ? }").count, 1);
    found("Aggregate", "{ $match: { total: ? } }, { $group: { _id: ? } }");
    assert!(shapes.iter().all(|shape| shape.collection != "system.profile"));
    assert!(shapes.is_sorted_by(|a, b| a.total >= b.total));
    db.drop().await.unwrap();
}
