use mongodb::bson::{doc, Document};
use mqlens_core::connect::Connection;
use mqlens_core::indexes::Index;
use mqlens_core::oidc_login::no_browser_opener;

#[test]
fn an_index_is_described_in_words() {
    let index = |spec: Document| Index::new(&spec);
    let plain = index(doc! { "v": 2, "key": { "region": 1, "total": -1.0 }, "name": "a" });
    assert_eq!((plain.name.as_str(), plain.keys.as_str()), ("a", "region ↑, total ↓"));
    assert!(plain.properties.is_empty() && !plain.hidden);
    assert!(plain.text.contains("total: -1.0"), "{}", plain.text);

    assert_eq!(index(doc! { "key": { "_id": 1 }, "name": "_id_" }).properties, ["Default"]);
    let all = index(doc! {
        "key": { "at": 1 }, "name": "a", "unique": 1, "sparse": true, "hidden": true, "prepareUnique": true,
        "expireAfterSeconds": 63_072_000, "partialFilterExpression": { "a": 1 }, "collation": { "locale": "en" },
    });
    let said =
        ["Unique", "Refuses new duplicates", "Sparse", "Hidden", "Expires after 730 days", "Partial", "Collation en"];
    assert_eq!(all.properties, said);
    assert!(all.hidden);
    let after = |seconds: i64| {
        index(doc! { "key": { "at": 1 }, "name": "a", "expireAfterSeconds": seconds }).properties.remove(0)
    };
    assert_eq!(after(0), "Expires after 0 seconds");
    assert_eq!(after(3600), "Expires after 1 hour");
    assert_eq!(after(90), "Expires after 90 seconds");
    assert_eq!(after(172_800), "Expires after 2 days");

    // The server lists a text index by its inner names.
    let text = index(doc! {
        "key": { "n": 1, "_fts": "text", "_ftsx": 1 }, "name": "t", "weights": { "bio": 1, "title": 3 },
    });
    assert_eq!(text.keys, "n ↑, bio text, title text");
    assert_eq!(index(doc! { "key": { "place": "2dsphere" }, "name": "p" }).keys, "place 2dsphere");
}

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

#[tokio::test]
async fn indexes_can_be_listed_added_hidden_and_dropped() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_indexes_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    db.collection("people").insert_one(doc! { "_id": 1, "a": 1, "b": 1 }).await.unwrap();
    db.collection("people").insert_one(doc! { "_id": 2, "a": 1, "b": 2 }).await.unwrap();
    let connection = open(&uri, "normal").await;
    let names = || async {
        let indexes = connection.indexes(&name, "people").await.unwrap();
        indexes.into_iter().map(|index| index.name).collect::<Vec<_>>()
    };
    let add = |text: &'static str| connection.create_index(&name, "people", text);

    // The name is made from the keys, as the server's own tools do.
    assert_eq!(add("{ key: { a: 1, 'c.d': -1 } }").await.unwrap(), "a_1_c.d_-1");
    assert_eq!(add("key: { b: 1 }, name: 'mine', unique: true").await.unwrap(), "mine");
    assert_eq!(add("{ key: { bio: 'text' } }").await.unwrap(), "bio_text");
    assert_eq!(names().await, ["_id_", "a_1_c.d_-1", "mine", "bio_text"]);

    for (text, why) in [
        ("{ name: 'x' }", "An index needs a key, as in { key: { field: 1 } }."),
        ("{ key: {} }", "An index needs a key, as in { key: { field: 1 } }."),
        ("{ key: { b: 1 }, name: 'mine', unique: true }", "This index already exists."),
        ("{ key: { a: 1, b: 1 }, expireAfterSeconds: 60 }", "A TTL index must have exactly one key field"),
        ("{ key: { z: 1 }, name: 1 }", "The name must be text."),
    ] {
        assert_eq!(add(text).await.unwrap_err(), why, "{text}");
    }
    let duplicates = add("{ key: { a: 1 }, unique: true }").await.unwrap_err();
    assert!(duplicates.starts_with("The server refused this: ") && duplicates.contains("dup key"), "{duplicates}");

    connection.hide_index(&name, "people", "mine", true).await.unwrap();
    let hidden = |indexes: Vec<Index>| indexes.iter().find(|index| index.name == "mine").unwrap().hidden;
    assert!(hidden(connection.indexes(&name, "people").await.unwrap()));
    connection.hide_index(&name, "people", "mine", false).await.unwrap();
    assert!(!hidden(connection.indexes(&name, "people").await.unwrap()));

    db.collection::<Document>("people").find_one(doc! { "b": 2 }).await.unwrap();
    let used = connection.index_use(&name, "people").await.unwrap();
    assert!(used["mine"].size > 0);
    assert_eq!(used["mine"].uses, Some(1));
    assert_eq!(used["bio_text"].uses, Some(0));
    assert_eq!(used["mine"].since.as_ref().unwrap().len(), "2026-12-31".len());

    connection.drop_index(&name, "people", "mine").await.unwrap();
    assert_eq!(names().await, ["_id_", "a_1_c.d_-1", "bio_text"]);
    let kept = connection.drop_index(&name, "people", "_id_").await.unwrap_err();
    assert_eq!(kept, "MongoDB needs the index on _id, so it cannot be dropped.");
    // The server takes this for every index there is.
    assert!(connection.drop_index(&name, "people", "*").await.is_err());
    assert_eq!(names().await.len(), 3);

    let blocked = open(&uri, "read_only").await;
    let refused = [
        blocked.create_index(&name, "people", "{ key: { z: 1 } }").await.err(),
        blocked.hide_index(&name, "people", "bio_text", true).await.err(),
        blocked.drop_index(&name, "people", "bio_text").await.err(),
    ];
    for refused in refused {
        assert!(refused.unwrap().contains("read-only"));
    }
    assert_eq!(blocked.indexes(&name, "people").await.unwrap().len(), 3);
    db.drop().await.unwrap();
}
