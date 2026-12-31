use mongodb::bson::{doc, Document};
use mqlens_core::connect::Connection;
use mqlens_core::generate::{parse_template, samples};
use mqlens_core::oidc_login::no_browser_opener;
use std::sync::Mutex;

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "a", "name": "A", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

#[tokio::test]
async fn documents_are_generated_into_a_collection() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_generate_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let made = db.collection::<Document>("made");
    let connection = open(&uri, "confirm_destructive").await;
    let template = r#"{"_id": "$uuid", "n": {"$int": {"min": 1, "max": 6}}, "who": "$name"}"#;
    let template = parse_template(template).unwrap();

    let told = Mutex::new(Vec::new());
    let tell = |count| told.lock().unwrap().push(count);
    let count = connection.generate(&name, "made", &template, 1201, 5, &tell).await;
    assert_eq!(count, Ok(1201));
    assert_eq!(*told.lock().unwrap(), [500, 1000, 1201]);
    assert_eq!(made.count_documents(doc! { "n": { "$gte": 1, "$lte": 6 } }).await.unwrap(), 1201);
    // What was shown is what was written.
    for sample in samples(&template, 5, 3).unwrap() {
        assert_eq!(made.find_one(doc! { "_id": sample.get_str("_id").unwrap() }).await.unwrap(), Some(sample));
    }

    // The same again has the same ids, and what was written before that stays.
    let few = parse_template(r#"{"_id": {"$int": {"min": 1, "max": 20}}}"#).unwrap();
    let error = connection.generate(&name, "few", &few, 100, 5, &tell).await.unwrap_err();
    let written = db.collection::<Document>("few").count_documents(doc! {}).await.unwrap();
    assert!(error.starts_with("A document with the _id "), "{error}");
    assert!(error.ends_with(&format!(" {written} documents were added before that.")), "{error}");

    let huge = parse_template(r#"{"a": {"$lorem": {"words": 200000}}}"#).unwrap();
    assert!(connection.generate(&name, "none", &huge, 1, 5, &tell).await.is_err());
    let fixed = open(&uri, "read_only").await;
    assert!(fixed.generate(&name, "none", &template, 1, 5, &tell).await.is_err());
    assert_eq!(db.collection::<Document>("none").count_documents(doc! {}).await.unwrap(), 0);
    db.drop().await.unwrap();
}
