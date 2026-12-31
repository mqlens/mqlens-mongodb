use flate2::{write::GzEncoder, Compression};
use mongodb::bson::{doc, Document};
use mqlens_core::connect::Connection;
use mqlens_core::dump::{look, Database, Dump, Item, Kind, Pick, Restore, Restored};
use mqlens_core::mongotools::{locate_tool, managed_tools};
use mqlens_core::oidc_login::no_browser_opener;
use std::io::Write;
use std::path::Path;
use std::sync::Mutex;

fn item(name: &str, kind: Kind) -> Item {
    Item { name: name.into(), kind }
}

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

#[test]
fn a_folder_tells_what_is_in_it() {
    let folder = tempfile::tempdir().unwrap();
    let at = |name: &str| folder.path().join(name);
    write(&at("prelude.json"), b"{}");
    write(&at("shop/a%2Fb%2Ac.bson.gz"), b"");
    write(&at("shop/people.bson.gz"), b"");
    write(&at("shop/people.metadata.json.gz"), b"");
    write(&at("shop/system.buckets.ts.bson.gz"), b"");
    write(&at("shop/ts.metadata.json.gz"), b"");
    write(&at("shop/hours.metadata.json.gz"), b"");
    write(&at("shop/system.buckets.hours.bson.gz"), b"");
    write(&at("shop/v.metadata.json.gz"), b"");
    write(&at("shop/prelude.json.gz"), b"");
    write(&at("shop/$admin.system.users.bson.gz"), b"");
    write(&at("other/x.bson.gz"), b"");
    let found = look(folder.path()).unwrap();
    let shop = Database {
        name: "shop".into(),
        items: vec![
            item("a/b*c", Kind::Collection),
            item("hours", Kind::TimeSeries),
            item("people", Kind::Collection),
            item("ts", Kind::TimeSeries),
            item("v", Kind::View),
        ],
        users: true,
    };
    let other = Database { name: "other".into(), items: vec![item("x", Kind::Collection)], users: false };
    assert!(found.gzip && !found.archive);
    assert_eq!(found.databases, [other, shop.clone()]);

    // The folder of one database is as good.
    let found = look(&at("shop")).unwrap();
    assert_eq!((found.path.as_path(), found.databases), (folder.path(), vec![shop]));

    write(&at("mixed/a/x.bson"), b"");
    write(&at("mixed/a/y.bson.gz"), b"");
    let error = look(&at("mixed")).unwrap_err();
    assert_eq!(error, "Some files in this folder are compressed and some are not, so it is not one dump.");
    let error = look(&at("mixed").join("none")).unwrap_err();
    assert!(error.contains("none"), "{error}");
    std::fs::create_dir(at("empty")).unwrap();
    assert_eq!(look(&at("empty")).unwrap_err(), "There is no dump in this folder.");

    // The accounts of a whole server are no collections of `admin`.
    write(&at("all/admin/system.users.bson"), b"");
    write(&at("all/admin/system.users.metadata.json"), b"");
    write(&at("all/admin/system.version.bson"), b"");
    let found = look(&at("all")).unwrap();
    assert_eq!(found.databases, [Database { name: "admin".into(), items: vec![], users: true }]);
}

fn archive(entries: &[(&str, &str, &str)]) -> Vec<u8> {
    let mut bytes = 0x8199e26d_u32.to_le_bytes().to_vec();
    let mut push = |document: Document| bytes.extend(mongodb::bson::to_vec(&document).unwrap());
    push(doc! { "version": "0.1", "server_version": "8.0" });
    for (db, collection, kind) in entries {
        push(doc! { "db": db, "collection": collection, "metadata": "", "size": 0, "type": kind });
    }
    bytes.extend([0xff; 4]);
    bytes
}

#[test]
fn an_archive_tells_what_is_in_it() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.archive");
    let entries = [
        ("shop", "v", "view"),
        ("shop", "ts", "timeseries"),
        ("shop", "people", "collection"),
        ("shop", "$admin.system.users", ""),
        ("other", "old", ""),
    ];
    let bytes = archive(&entries);
    write(&path, &bytes);
    let found = look(&path).unwrap();
    assert!(found.archive && !found.gzip);
    let shop = vec![item("people", Kind::Collection), item("ts", Kind::TimeSeries), item("v", Kind::View)];
    let databases = [
        Database { name: "other".into(), items: vec![item("old", Kind::Collection)], users: false },
        Database { name: "shop".into(), items: shop, users: true },
    ];
    assert_eq!(found.databases, databases);
    let mut gzip = GzEncoder::new(Vec::new(), Compression::default());
    gzip.write_all(&bytes).unwrap();
    write(&path, &gzip.finish().unwrap());
    let found = look(&path).unwrap();
    assert!(found.gzip);
    assert_eq!(found.databases, databases);

    let not_one = "This file is not an archive made by mongodump.";
    write(&path, b"_id,name\n1,Ada\n");
    assert_eq!(look(&path).unwrap_err(), not_one);
    write(&path, b"");
    assert_eq!(look(&path).unwrap_err(), not_one);
    // Cut off, or a length that is not one.
    for end in [6, 40, bytes.len() - 4] {
        write(&path, &bytes[..end]);
        assert_eq!(look(&path).unwrap_err(), "This archive is damaged: its list of collections breaks off.");
    }
    for size in [2, 0x7fff_fff0_u32] {
        write(&path, &[&bytes[..4], &size.to_le_bytes()].concat());
        assert!(look(&path).unwrap_err().contains("damaged"));
    }
}

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "a", "name": "A", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

#[tokio::test]
async fn a_database_is_dumped_and_restored() {
    let uri = std::env::var("MQLENS_TEST_MONGO_URI");
    let (Ok(uri), Ok(tools)) = (uri, std::env::var("MQLENS_TEST_TOOLS")) else {
        return;
    };
    let tool = |name| locate_tool(name, Some(&tools), None).unwrap().path;
    let (dump, restore) = (tool("mongodump"), tool("mongorestore"));
    let (name, copy) = (format!("mqlens_core_dump_{}", std::process::id()), "mqlens_core_dump_copy");
    let client = mongodb::Client::with_uri_str(&uri).await.unwrap();
    let (db, there) = (client.database(&name), client.database(copy));
    there.drop().await.unwrap();
    let people = db.collection("people");
    people.insert_many((0..30).map(|n| doc! { "_id": n })).await.unwrap();
    db.collection("a/b*c").insert_one(doc! { "_id": 1 }).await.unwrap();
    db.run_command(doc! { "create": "ts", "timeseries": { "timeField": "t" } }).await.unwrap();
    db.collection("ts").insert_one(doc! { "t": mongodb::bson::DateTime::now() }).await.unwrap();
    db.run_command(doc! { "create": "v", "viewOn": "people", "pipeline": [] }).await.unwrap();
    let user = doc! { "createUser": "mqlens_dumped", "pwd": "fixture-password", "roles": ["read"] };
    db.run_command(doc! { "dropAllUsersFromDatabase": 1 }).await.unwrap();
    db.run_command(user).await.unwrap();
    let fixed = open(&uri, "read_only").await;
    let connection = open(&uri, "confirm_destructive").await;
    let folder = tempfile::tempdir().unwrap();
    let told = Mutex::new(0);
    let tell = |count| *told.lock().unwrap() = count;
    let quiet = |_| {};

    // Reading is no change, and an old file stays until the new one is whole.
    let file = folder.path().join("a.archive.gz");
    std::fs::write(&file, "old").unwrap();
    let mut what = Dump { database: name.clone(), archive: true, gzip: true, users: true, ..Dump::default() };
    what.to = file.clone();
    let wrong = Dump { collection: "people".into(), users: false, query: "{".into(), ..what.clone() };
    assert!(fixed.dump(&dump, &wrong, &quiet).await.is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"old");
    assert_eq!(fixed.dump(&dump, &what, &tell).await, Ok(Some(32)));
    assert_eq!(*told.lock().unwrap(), 32);
    let plain = Dump { archive: false, gzip: false, to: folder.path().join("plain"), ..what.clone() };
    assert_eq!(connection.dump(&dump, &plain, &quiet).await, Ok(Some(32)));
    let error = connection.dump(&dump, &plain, &quiet).await.unwrap_err();
    assert_eq!(error, "There are files in this folder already. Choose a new or an empty one.");
    let part =
        Dump { collection: "people".into(), users: false, query: r#"{"_id": {"$lt": 5}}"#.into(), ..plain.clone() };
    let part = Dump { to: folder.path().join("part"), ..part };
    assert_eq!(connection.dump(&dump, &part, &quiet).await, Ok(Some(5)));
    assert_eq!(std::fs::read_dir(folder.path()).unwrap().count(), 3, "nothing is left behind");

    for path in [&file, &plain.to] {
        let found = look(path).unwrap();
        assert_eq!(found.databases.len(), 1);
        let pick = |from: &str, to: &str| Pick { from: (name.clone(), from.into()), to: (copy.into(), to.into()) };
        // Each under another name, the time series too, and nothing else.
        let mut some = Restore { indexes: true, ..Restore::default() };
        some.picks = vec![pick("a/b*c", "abc"), pick("ts", "ts2"), pick("v", "v2")];
        assert!(fixed.restore(&restore, &found, &some, true, &quiet).await.is_err());
        let done = connection.restore(&restore, &found, &some, false, &quiet).await;
        assert_eq!(done, Ok(Some(Restored { documents: 2, refused: 0, why: None })));
        let mut names = there.list_collection_names().await.unwrap();
        names.retain(|name| !name.starts_with("system."));
        names.sort();
        assert_eq!(names, ["abc", "ts2", "v2"]);
        assert_eq!(there.collection::<Document>("ts2").count_documents(doc! {}).await.unwrap(), 1);

        // What is there already stays, unless it is dropped.
        let copied = there.collection("people");
        copied.insert_many([doc! { "_id": 1, "old": true }, doc! { "_id": 99 }]).await.unwrap();
        let mut whole = Restore { indexes: true, ..Restore::default() };
        whole.picks = ["a/b*c", "people", "ts", "v"].map(|name| pick(name, name)).into();
        let done = connection.restore(&restore, &found, &whole, false, &tell).await.unwrap().unwrap();
        assert_eq!((done.documents, done.refused), (31, 1));
        assert!(done.why.unwrap().contains("duplicate key"));
        assert_eq!(copied.count_documents(doc! {}).await.unwrap(), 31);
        whole.drop = true;
        let asks = connection.restore(&restore, &found, &whole, false, &quiet).await;
        assert!(asks.is_err());
        let done = connection.restore(&restore, &found, &whole, true, &quiet).await.unwrap().unwrap();
        assert_eq!((done.documents, done.refused), (32, 0));
        assert_eq!(copied.count_documents(doc! {}).await.unwrap(), 30);

        // Accounts go with the whole database under its own name.
        whole.users = true;
        let error = connection.restore(&restore, &found, &whole, true, &quiet).await.unwrap_err();
        let expected = format!("Users and roles can only be restored with all of {name}, under its own name.");
        assert_eq!(error, expected);
        db.run_command(doc! { "dropAllUsersFromDatabase": 1 }).await.unwrap();
        db.collection::<Document>("people").delete_many(doc! {}).await.unwrap();
        for pick in &mut whole.picks {
            pick.to = pick.from.clone();
        }
        let done = connection.restore(&restore, &found, &whole, true, &quiet).await.unwrap().unwrap();
        assert_eq!((done.documents, done.refused), (32, 0));
        let users = db.run_command(doc! { "usersInfo": 1 }).await.unwrap();
        assert_eq!(users.get_array("users").unwrap().len(), 1);

        whole.picks[0].to = whole.picks[1].to.clone();
        let error = connection.restore(&restore, &found, &whole, true, &quiet).await.unwrap_err();
        assert_eq!(error, format!("Two of them would be restored as {name}.people."));
        whole.users = false;
        whole.picks[0].to.1 = " ".into();
        let error = connection.restore(&restore, &found, &whole, true, &quiet).await.unwrap_err();
        assert_eq!(error, "a/b*c needs a name.");
        whole.picks.clear();
        let error = connection.restore(&restore, &found, &whole, true, &quiet).await.unwrap_err();
        assert_eq!(error, "Choose what to restore.");
        there.drop().await.unwrap();
    }
    db.run_command(doc! { "dropAllUsersFromDatabase": 1 }).await.unwrap();

    // A whole server, with the accounts apart from the rest.
    let server = Dump { to: folder.path().join("all"), ..Dump::default() };
    connection.dump(&dump, &server, &quiet).await.unwrap();
    let found = look(&server.to).unwrap();
    let admin = found.databases.iter().find(|one| one.name == "admin").unwrap();
    assert!(admin.users);
    db.drop().await.unwrap();
    let from = (name.clone(), "people".to_string());
    let people =
        Restore { picks: vec![Pick { to: from.clone(), from }], indexes: true, users: true, ..Restore::default() };
    let done = connection.restore(&restore, &found, &people, true, &quiet).await.unwrap().unwrap();
    assert_eq!((done.documents, done.refused), (30, 0));
    db.drop().await.unwrap();
}

#[tokio::test]
async fn a_tool_that_cannot_connect_does_not_tell_the_password() {
    let uri = std::env::var("MQLENS_TEST_AUTH_URI");
    let (Ok(uri), Ok(tools)) = (uri, std::env::var("MQLENS_TEST_TOOLS")) else {
        return;
    };
    let tool = locate_tool("mongodump", Some(&tools), None).unwrap().path;
    let connection = open(&uri, "normal").await;
    let folder = tempfile::tempdir().unwrap();
    let to = folder.path().join("missing").join("x");
    let error = connection.dump(&tool, &Dump { to, ..Dump::default() }, &|_| {}).await.unwrap_err();
    assert!(!error.contains("fixture-password"), "{error}");
    let to = folder.path().join("x");
    // The accounts of one database need not be there.
    let what = Dump { to, database: "admin".into(), ..Dump::default() };
    assert!(connection.dump(&tool, &what, &|_| {}).await.is_ok());
    let error = connection.dump("no-such-tool", &what, &|_| {}).await.unwrap_err();
    assert!(error.contains("no-such-tool") || error.contains("folder"), "{error}");
}

#[test]
fn the_newest_installed_tools_are_used() {
    let config = tempfile::tempdir().unwrap();
    let tools = config.path().join("tools");
    assert_eq!(managed_tools(config.path(), "database-tools"), None);
    for name in ["database-tools-100.9.0", "database-tools-100.17.0", "mongosh-200.0.0"] {
        std::fs::create_dir_all(tools.join(name)).unwrap();
    }
    assert_eq!(managed_tools(config.path(), "database-tools"), Some(tools.join("database-tools-100.17.0").join("bin")));
    assert_eq!(managed_tools(config.path(), "mongosh"), Some(tools.join("mongosh-200.0.0").join("bin")));
}
