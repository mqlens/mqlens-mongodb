use mongodb::bson::{doc, Document};
use mongodb::Client;
use mqlens_core::collections::Kind;
use mqlens_core::connect::Connection;
use mqlens_core::oidc_login::no_browser_opener;

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

/// Needs a real server, named as in connect.rs.
fn server() -> Option<(String, String)> {
    let uri = std::env::var("MQLENS_TEST_MONGO_URI").ok()?;
    let test = std::thread::current().name().unwrap().chars().take(12).collect::<String>();
    Some((uri, format!("mqlens_{test}_{}", std::process::id())))
}

async fn options(client: &Client, database: &str, name: &str) -> Document {
    let ask = doc! { "listCollections": 1, "filter": { "name": name } };
    let told = client.database(database).run_command(ask).await.unwrap();
    let found = told.get_document("cursor").unwrap().get_array("firstBatch").unwrap();
    found[0].as_document().unwrap().get_document("options").unwrap().clone()
}

#[tokio::test]
async fn collections_are_made_as_asked() {
    let Some((uri, name)) = server() else { return };
    let (connection, client) = (open(&uri, "normal").await, Client::with_uri_str(&uri).await.unwrap());
    let make = |collection: &'static str, kind: Kind, order: &'static str| {
        let (connection, name) = (&connection, &name);
        async move { connection.create_collection(name, collection, &kind, order).await }
    };
    make("plain", Kind::Standard, "").await.unwrap();
    assert!(options(&client, &name, "plain").await.is_empty());
    make("words", Kind::Standard, "{ locale: 'en', strength: 2 }").await.unwrap();
    let words = options(&client, &name, "words").await;
    assert_eq!(words.get_document("collation").unwrap().get_i32("strength").unwrap(), 2);
    make("log", Kind::Capped { bytes: 1_048_576, documents: Some(500) }, "").await.unwrap();
    let log = options(&client, &name, "log").await;
    assert!(log.get_bool("capped").unwrap());
    assert_eq!(
        (log.get("size").unwrap().to_string(), log.get("max").unwrap().to_string()),
        ("1048576".into(), "500".into())
    );
    let kind = Kind::TimeSeries { time: "at".into(), source: "sensor".into(), unit: "minutes" };
    make("temperatures", kind, "").await.unwrap();
    let series = options(&client, &name, "temperatures").await;
    let series = series.get_document("timeseries").unwrap();
    let text = |field| series.get_str(field).unwrap();
    assert_eq!((text("timeField"), text("metaField"), text("granularity")), ("at", "sensor", "minutes"));
    // Without a source.
    let kind = Kind::TimeSeries { time: "at".into(), source: "".into(), unit: "seconds" };
    make("beats", kind, "").await.unwrap();

    let again = make("plain", Kind::Standard, "").await.unwrap_err();
    assert_eq!(again, format!("{name} already has plain."));
    assert_eq!(make("", Kind::Standard, "").await.unwrap_err(), "Type a name.");

    let pipeline = "[{ $match: { a: { $gt: 1 } } }]";
    connection.create_view(&name, "big", "plain", pipeline).await.unwrap();
    let view = options(&client, &name, "big").await;
    assert_eq!(view.get_str("viewOn").unwrap(), "plain");
    assert_eq!(view.get_array("pipeline").unwrap().len(), 1);
    assert_eq!(connection.create_view(&name, "x", "", "[]").await.unwrap_err(), "Type the collection it reads from.");
    let writes = connection.create_view(&name, "x", "plain", "[{ $out: 'y' }]").await.unwrap_err();
    assert_eq!(writes, "A view only reads, so its pipeline cannot write.");
    client.database(&name).drop().await.unwrap();
}

#[tokio::test]
async fn names_change_and_nothing_else() {
    let Some((uri, name)) = server() else { return };
    let (connection, client) = (open(&uri, "normal").await, Client::with_uri_str(&uri).await.unwrap());
    let (database, new) = (client.database(&name), format!("{name}_new"));
    for collection in ["a", "b"] {
        let documents = [doc! { "_id": 1, "n": 1 }, doc! { "_id": 2, "n": 2 }];
        database.collection::<Document>(collection).insert_many(documents).await.unwrap();
    }
    let index = doc! { "createIndexes": "a", "indexes": [{ "key": { "n": 1 }, "name": "n_1", "unique": true }] };
    database.run_command(index).await.unwrap();

    assert_eq!(connection.held(&name, None).await.unwrap(), "2 collections with 4 documents");
    assert_eq!(connection.held(&name, Some("a")).await.unwrap(), "2 documents and 2 indexes");

    // Another collection is never replaced.
    let taken = connection.rename_collection(&name, "a", "b", false).await.unwrap_err();
    assert!(taken.starts_with("The server refused this: "), "{taken}");
    connection.rename_collection(&name, "b", "c", false).await.unwrap();

    // A view stays with the database, so the database keeps its name too.
    connection.create_view(&name, "v", "a", "[]").await.unwrap();
    let held = connection.rename_database(&name, &new, false).await.unwrap_err();
    assert_eq!(held, "MongoDB cannot move views and time series, and this database has v.");
    connection.drop_collection(&name, "v", false).await.unwrap();

    // What cannot move brings the others back.
    let long = "z".repeat(254 - name.len());
    database.create_collection(&long).await.unwrap();
    let refused = connection.rename_database(&name, &new, false).await.unwrap_err();
    assert!(refused.starts_with("The server refused this: "), "{refused}");
    let mut names = database.list_collection_names().await.unwrap();
    names.retain(|name| !name.starts_with("system."));
    names.sort();
    assert_eq!(names, ["a", "c", long.as_str()]);
    connection.drop_collection(&name, &long, false).await.unwrap();

    let taken = connection.rename_database(&name, "admin", false).await.unwrap_err();
    assert_eq!(taken, "There is already a database called admin.");
    // The server would read this as a collection of another database.
    let dotted = connection.rename_database(&name, "shop.old", false).await.unwrap_err();
    assert_eq!(dotted, "A database's name cannot have a dot.");
    assert_eq!(client.list_database_names().await.unwrap().iter().filter(|name| *name == "shop.old").count(), 0);
    assert_eq!(connection.held(&name, Some("a")).await.unwrap(), "2 documents and 2 indexes");
    let own = connection.rename_database(&name, "config", false).await.unwrap_err();
    assert!(own.starts_with("MongoDB keeps its own") || own.starts_with("There is already"), "{own}");
    connection.rename_database(&name, &new, false).await.unwrap();
    let databases = client.list_database_names().await.unwrap();
    assert!(databases.contains(&new) && !databases.contains(&name), "{databases:?}");
    assert_eq!(connection.held(&new, Some("a")).await.unwrap(), "2 documents and 2 indexes");

    connection.drop_database(&new, false).await.unwrap();
    assert!(!client.list_database_names().await.unwrap().contains(&new));
}

#[tokio::test]
async fn guarded_connections_lose_nothing() {
    let Some((uri, name)) = server() else { return };
    let client = Client::with_uri_str(&uri).await.unwrap();
    let database = client.database(&name);
    for collection in ["a", "fs.files", "fs.chunks"] {
        database.collection::<Document>(collection).insert_one(doc! {}).await.unwrap();
    }
    let connection = open(&uri, "read_only").await;
    let refused = [
        connection.create_collection(&name, "x", &Kind::Standard, "").await,
        connection.create_view(&name, "x", "a", "[]").await,
        connection.rename_collection(&name, "a", "b", true).await,
        connection.rename_database(&name, "b", true).await,
        connection.drop_collection(&name, "a", true).await,
        connection.drop_bucket(&name, "fs", true).await,
        connection.drop_database(&name, true).await,
    ];
    assert!(refused.iter().all(|done| done.as_ref().is_err_and(|error| error.contains("read-only"))), "{refused:?}");
    let connection = open(&uri, "confirm_destructive").await;
    let refused = [
        connection.rename_collection(&name, "a", "b", false).await,
        connection.rename_database(&name, "b", false).await,
        connection.drop_collection(&name, "a", false).await,
        connection.drop_bucket(&name, "fs", false).await,
        connection.drop_database(&name, false).await,
    ];
    assert!(refused.iter().all(Result::is_err), "{refused:?}");
    assert_eq!(database.list_collection_names().await.unwrap().len(), 3);

    // MongoDB's own are not for dropping.
    for own in ["admin", "config", "local"] {
        assert!(connection.drop_database(own, true).await.unwrap_err().starts_with("MongoDB keeps its own"));
        assert!(connection.rename_database(own, "b", true).await.unwrap_err().starts_with("MongoDB keeps its own"));
    }
    for own in ["config", "local"] {
        let dropped = connection.drop_collection(own, "mqlens_none", true).await;
        assert!(dropped.is_err_and(|error| error.starts_with("MongoDB keeps its own")));
        let renamed = connection.rename_collection(own, "mqlens_none", "b", true).await;
        assert!(renamed.is_err_and(|error| error.starts_with("MongoDB keeps its own")));
    }
    let system = connection.drop_collection(&name, "system.views", true).await.unwrap_err();
    assert!(system.starts_with("MongoDB keeps its own"), "{system}");

    connection.drop_bucket(&name, "fs", true).await.unwrap();
    assert_eq!(database.list_collection_names().await.unwrap(), ["a"]);
    connection.drop_database(&name, true).await.unwrap();
}
