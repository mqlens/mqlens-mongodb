use mongodb::bson::{doc, Bson, Document};
use mqlens_core::connect::Connection;
use mqlens_core::files::buckets;
use mqlens_core::oidc_login::no_browser_opener;
use std::sync::Mutex;
use std::time::Duration;

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

#[test]
fn a_bucket_is_files_and_their_chunks() {
    let names = ["b.files", "fs.chunks", "fs.files", "orders", "b", "x.chunks", ".files", ".chunks"];
    assert_eq!(buckets(names.into_iter()), ["fs"]);
}

#[tokio::test]
async fn files_are_stored_and_fetched() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_files_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let connection = open(&uri, "normal").await;
    let folder = std::env::temp_dir().join(&name);
    std::fs::create_dir_all(&folder).unwrap();
    let bytes: Vec<u8> = (0..700_000u32).map(|n| (n * 7 % 251) as u8).collect();
    let source = folder.join("source.bin");
    std::fs::write(&source, &bytes).unwrap();
    let quiet = |_| {};

    let told = Mutex::new(Vec::new());
    let tell = |sent| told.lock().unwrap().push(sent);
    connection.upload(&name, "fs", &source, "Berlin (1).JPG", "{ store: 'ST-4' }", &tell).await.unwrap();
    let told = told.into_inner().unwrap();
    assert!(told.is_sorted() && told.len() > 1);
    assert_eq!(told.last(), Some(&700_000));
    connection.upload(&name, "fs", &source, "a.txt", "", &quiet).await.unwrap();

    let (files, more) = connection.files(&name, "fs", "").await.unwrap();
    assert!(!more);
    assert_eq!(files.iter().map(|file| file.name.as_str()).collect::<Vec<_>>(), ["Berlin (1).JPG", "a.txt"]);
    let berlin = files[0].clone();
    assert_eq!((berlin.size, berlin.kind.as_str()), (700_000, "image/jpeg"));
    assert!(berlin.uploaded.ends_with(" UTC"), "{}", berlin.uploaded);
    assert!(berlin.text.contains("store: \"ST-4\"") && berlin.text.contains("chunkSize"), "{}", berlin.text);
    // Found by a part of the name, whatever stands in it.
    assert_eq!(connection.files(&name, "fs", "LIN (1)").await.unwrap().0, std::slice::from_ref(&berlin));
    assert!(connection.files(&name, "fs", ".*").await.unwrap().0.is_empty());

    // It comes back as it was, over what was there.
    let target = folder.join("target.bin");
    std::fs::write(&target, "mine").unwrap();
    connection.download(&name, "fs", &berlin, &target, &quiet).await.unwrap();
    assert!(std::fs::read(&target).unwrap() == bytes);

    // One that breaks off leaves what was there, and nothing half done.
    std::fs::write(&target, "mine").unwrap();
    let chunks = db.collection::<Document>("fs.chunks");
    chunks.delete_one(doc! { "files_id": &berlin.id, "n": 2 }).await.unwrap();
    connection.download(&name, "fs", &berlin, &target, &quiet).await.unwrap_err();
    assert_eq!(std::fs::read(&target).unwrap(), b"mine");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 2);

    for (named, metadata, why) in [(" ", "", "Type a name."), ("x", "{ a: ", "Line 1")] {
        let refused = connection.upload(&name, "fs", &source, named, metadata, &quiet).await.unwrap_err();
        assert!(refused.starts_with(why), "{refused}");
    }
    let gone = connection.upload(&name, "fs", &folder.join("gone"), "x", "", &quiet).await.unwrap_err();
    assert!(gone.contains("gone"), "{gone}");
    assert!(connection.upload(&name, "fs", &folder, "x", "", &quiet).await.is_err());

    // On a read-only connection a file can only be fetched.
    let reader = open(&uri, "read_only").await;
    let a = files[1].clone();
    let refusals = [
        reader.upload(&name, "fs", &source, "x", "", &quiet).await,
        reader.rename_file(&name, "fs", &a, "x").await,
        reader.delete_file(&name, "fs", &a).await,
    ];
    assert!(refusals.into_iter().all(|refused| refused.is_err_and(|why| why.contains("read-only"))));
    reader.download(&name, "fs", &a, &target, &quiet).await.unwrap();

    // An id may be anything, and is taken for what it is.
    let date = mongodb::bson::DateTime::from_millis(0);
    let kind = doc! { "contentType": "x/y" };
    let odd =
        doc! { "_id": 5_i64, "filename": "odd", "length": 0, "chunkSize": 10, "uploadDate": date, "metadata": kind };
    db.collection::<Document>("fs.files").insert_one(odd).await.unwrap();
    let odd = connection.files(&name, "fs", "odd").await.unwrap().0.remove(0);
    assert_eq!((&odd.id, odd.kind.as_str(), odd.uploaded.as_str()), (&Bson::Int64(5), "x/y", "1970-01-01 00:00 UTC"));
    connection.download(&name, "fs", &odd, &target, &quiet).await.unwrap();
    assert!(std::fs::read(&target).unwrap().is_empty());
    connection.rename_file(&name, "fs", &odd, "even").await.unwrap();
    assert_eq!(connection.files(&name, "fs", "even").await.unwrap().0.len(), 1);
    assert_eq!(connection.rename_file(&name, "fs", &odd, " ").await.unwrap_err(), "Type a name.");
    connection.delete_file(&name, "fs", &odd).await.unwrap();
    connection.delete_file(&name, "fs", &a).await.unwrap();
    assert_eq!(chunks.count_documents(doc! { "files_id": &a.id }).await.unwrap(), 0);
    assert!(connection.delete_file(&name, "fs", &a).await.is_err());

    db.drop().await.unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[tokio::test(flavor = "multi_thread")]
async fn an_upload_that_is_stopped_at_any_moment_leaves_nothing() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_stopped_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let connection = open(&uri, "normal").await;
    let source = std::env::temp_dir().join(&name);
    std::fs::write(&source, vec![7; 6_000_000]).unwrap();
    connection.upload(&name, "fs", &source, "whole", "", &|_| {}).await.unwrap();
    for turn in 0..150 {
        let until = std::time::Instant::now() + Duration::from_micros(turn * 200);
        let stop = async {
            while std::time::Instant::now() < until {
                tokio::task::yield_now().await;
            }
        };
        tokio::select! {
            _ = stop => {}
            done = connection.upload(&name, "fs", &source, "x", "", &|_| {}) => done.unwrap(),
        }
    }
    tokio::time::sleep(Duration::from_secs(2)).await;
    let chunks = db.collection::<Document>("fs.chunks").distinct("files_id", doc! {}).await.unwrap();
    let files = db.collection::<Document>("fs.files").distinct("_id", doc! {}).await.unwrap();
    let left = chunks.iter().filter(|id| !files.contains(id)).count();
    db.drop().await.unwrap();
    std::fs::remove_file(&source).unwrap();
    assert_eq!(left, 0);
}
