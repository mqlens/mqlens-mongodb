use mongodb::bson::{doc, Bson, Document};
use mqlens_core::connect::Connection;
use mqlens_core::oidc_login::no_browser_opener;
use mqlens_core::query_text::to_text;
use mqlens_core::schema::{infer_schema, rules_from, Rules};

fn from(documents: &[Document]) -> Document {
    let mut rules = rules_from(&infer_schema(documents));
    assert_eq!(rules.len(), 1);
    match rules.remove("$jsonSchema") {
        Some(Bson::Document(schema)) => schema,
        other => panic!("{other:?}"),
    }
}

#[test]
fn rules_are_made_from_the_documents_there_are() {
    let blob = mongodb::bson::Binary { subtype: mongodb::bson::spec::BinarySubtype::Generic, bytes: vec![1] };
    let documents =
        [doc! { "_id": 1, "address": { "city": "Oslo" }, "age": 5 }, doc! { "_id": 2, "age": null, "blob": blob }];
    let made = doc! {
        "bsonType": "object",
        "required": ["_id", "age"],
        "properties": {
            "_id": { "bsonType": "int" },
            "address": {
                "bsonType": "object",
                "required": ["city"],
                "properties": { "city": { "bsonType": "string" } },
            },
            "age": { "bsonType": ["int", "null"] },
            "blob": { "bsonType": "binData" },
        },
    };
    assert_eq!(from(&documents), made);

    let unnamed = doc! {
        "bsonType": "object",
        "required": ["", "name"],
        "properties": { "": { "bsonType": "string" }, "name": { "bsonType": "string" } },
    };
    assert_eq!(from(&[doc! { "": "a", "name": "b" }]), unnamed);

    // Both kinds of code are seen as one.
    let code = from(&[doc! { "f": Bson::JavaScriptCode("x".into()) }]);
    let types = code.get_document("properties").unwrap().get_document("f").unwrap().get_array("bsonType").unwrap();
    assert_eq!(*types, [Bson::from("javascript"), Bson::from("javascriptWithScope")]);
}

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

#[tokio::test]
async fn a_schema_is_read_and_rules_are_kept() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_schema_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let people = db.collection::<Document>("people");
    let some = (0..5).map(|i| {
        if i < 3 {
            doc! { "_id": i, "a": i }
        } else {
            doc! { "_id": i }
        }
    });
    people.insert_many(some).await.unwrap();
    db.create_collection("all").view_on("people".to_string()).await.unwrap();
    let connection = open(&uri, "normal").await;

    for (collection, first) in [("people", true), ("people", false), ("all", true)] {
        let report = connection.schema(&name, collection, 100, first).await.unwrap();
        assert_eq!(report.sampled, 5);
        let a = report.fields.iter().find(|field| field.path == "a").unwrap();
        assert_eq!((a.presence, a.types[0].type_name.as_str()), (3, "int"));
    }
    assert_eq!(connection.schema(&name, "people", 2, true).await.unwrap().sampled, 2);

    // What the server does unless told otherwise.
    let mut rules = connection.rules(&name, "people").await.unwrap();
    assert_eq!((rules.text.as_str(), rules.level.as_str(), rules.action.as_str()), ("{}", "strict", "error"));
    assert!(connection.rules(&name, "nobody").await.is_err_and(|e| e == "There is no collection nobody."));

    rules.text = "{ $jsonSchema: { required: ['a'] } }".into();
    assert_eq!(connection.count_breaking(&name, "people", &rules.text).await.unwrap(), 2);
    assert_eq!(connection.count_breaking(&name, "people", "").await.unwrap(), 0);
    assert!(connection.count_breaking(&name, "people", "{ a: ").await.is_err());
    let refused = open(&uri, "read_only").await.set_rules(&name, "people", &rules).await.unwrap_err();
    assert!(refused.contains("read-only"), "{refused}");
    people.insert_one(doc! { "_id": 10 }).await.unwrap();

    connection.set_rules(&name, "people", &rules).await.unwrap();
    assert!(people.insert_one(doc! { "_id": 11 }).await.is_err());
    people.insert_one(doc! { "_id": 11, "a": 1 }).await.unwrap();
    rules.action = "warn".into();
    connection.set_rules(&name, "people", &rules).await.unwrap();
    people.insert_one(doc! { "_id": 12 }).await.unwrap();
    let read = connection.rules(&name, "people").await.unwrap();
    assert_eq!((read.level.as_str(), read.action.as_str()), ("strict", "warn"));

    // Bad rules leave the good ones.
    let bad = Rules { text: "{ $nope: 1 }".into(), ..read };
    let why = connection.set_rules(&name, "people", &bad).await.unwrap_err();
    assert!(why.starts_with("The server refused this: "), "{why}");
    assert!(connection.rules(&name, "people").await.unwrap().text.contains("required"));

    // No text clears them.
    let none = Rules { text: " ".into(), level: "strict".into(), action: "error".into() };
    connection.set_rules(&name, "people", &none).await.unwrap();
    people.insert_one(doc! { "_id": 13 }).await.unwrap();

    // Changing how strict they are changes nothing in the rules themselves.
    let decimal: mongodb::bson::Decimal128 = "1.50".parse().unwrap();
    let pattern = mongodb::bson::Regex { pattern: "^a/b".into(), options: "i".into() };
    let mixed =
        doc! { "a": { "$in": [1, 2_i64, 3.0, decimal, pattern, "it's", mongodb::bson::DateTime::from_millis(5)] } };
    db.run_command(doc! { "collMod": "people", "validator": mixed.clone() }).await.unwrap();
    let stored = || async {
        let listed = db.run_command(doc! { "listCollections": 1, "filter": { "name": "people" } }).await.unwrap();
        let batch = listed.get_document("cursor").unwrap().get_array("firstBatch").unwrap()[0].as_document().unwrap();
        batch.get_document("options").unwrap().get_document("validator").unwrap().clone()
    };
    let mut read = connection.rules(&name, "people").await.unwrap();
    assert_eq!(read.text, to_text(&mixed));
    read.level = "off".into();
    connection.set_rules(&name, "people", &read).await.unwrap();
    assert_eq!(stored().await, mixed);
    assert_eq!(connection.rules(&name, "people").await.unwrap().level, "off");
    db.drop().await.unwrap();
}
