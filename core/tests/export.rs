use mongodb::bson::doc;
use mqlens_core::connect::{Connection, Find};
use mqlens_core::export::options::{ExportOptions, JsonMode};
use mqlens_core::export::{fields_of, text_of, Export, Format, Source};
use mqlens_core::oidc_login::no_browser_opener;
use mqlens_core::pipeline::Pipeline;
use std::sync::Mutex;

async fn open(uri: &str) -> Connection {
    // What only reads is never blocked.
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": "read_only" });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

fn only(fields: &[&str]) -> ExportOptions {
    ExportOptions { fields: Some(fields.iter().map(|field| field.to_string()).collect()), ..Default::default() }
}

#[test]
fn fields_are_listed_as_first_seen_with_what_they_hold() {
    let documents = [doc! { "b": 1, "a": { "z": 1, "y": { "x": 1 } } }, doc! { "c": [{ "no": 1 }], "a": { "w": 1 } }];
    assert_eq!(fields_of(&documents), ["b", "a", "a.z", "a.y", "a.y.x", "a.w", "c"]);
}

#[test]
fn text_shows_what_the_file_will_hold() {
    let documents = [doc! { "b": 1, "a": "x,y" }, doc! { "c": null, "a": { "z": 2 } }];
    let text = |format, options: &ExportOptions| text_of(&documents, format, options).unwrap();
    let all = ExportOptions::default();
    assert_eq!(text(Format::Csv, &all), "b,a,c\n1,\"x,y\",\n,\"{\"\"z\"\":2}\",\n");
    assert_eq!(text(Format::Csv, &only(&["a.z", "b"])), "a.z,b\n,1\n2,\n");
    assert_eq!(text(Format::Json, &only(&["b"])), "[\n{\"b\":1},\n{}\n]\n");
    assert_eq!(text(Format::JsonLines, &only(&["a.z"])), "{}\n{\"a\":{\"z\":2}}\n");
    let full = ExportOptions { json_mode: JsonMode::Canonical, ..only(&["b"]) };
    assert_eq!(text(Format::JsonLines, &full), "{\"b\":{\"$numberInt\":\"1\"}}\n{}\n");
    assert!(text_of(&documents, Format::Bson, &all).is_err());
    assert!(text_of(&documents, Format::Csv, &only(&[])).is_err());
}

#[tokio::test]
async fn documents_are_written_to_a_file() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_export_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    // The last one alone has a field `late`, which reads like a number's type.
    let documents = (0..250).map(|n| match n {
        249 => doc! { "_id": n, "n": n, "even": false, "late": { "$numberLong": "7" } },
        _ => doc! { "_id": n, "n": n, "even": n % 2 == 0 },
    });
    db.collection("c").insert_many(documents).await.unwrap();
    let connection = open(&uri).await;
    let folder = std::env::temp_dir().join(&name);
    std::fs::create_dir_all(&folder).unwrap();
    let path = folder.join("out");
    let export =
        |source, format, options| Export { database: name.clone(), collection: "c".into(), source, format, options };
    let find = |filter, fields, skip, most| Source::Find {
        query: Find::read(filter, "{ n: -1 }", fields).unwrap(),
        skip,
        most,
    };
    let quiet = |_| {};
    let all = ExportOptions::default;

    // Every field of every document has a column, also one that comes last.
    let whole = export(find("", "", 0, None), Format::Csv, all());
    let told = Mutex::new(Vec::new());
    let tell = |count| told.lock().unwrap().push(count);
    assert_eq!(connection.export(&whole, &path, &tell).await, Ok(250));
    assert_eq!(told.into_inner().unwrap(), [100, 200, 250]);
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.starts_with("_id,n,even,late\n249,249,false,"), "{text}");
    assert!(text.ends_with("\n0,0,true,\n"), "{text}");
    assert_eq!(text.lines().count(), 251);

    // What the query finds, the fields it computes, and no more than asked for.
    let computed = "{ _id: 0, twice: { $multiply: ['$n', 2] }, n: 1 }";
    let some = export(find("{ even: true }", computed, 1, Some(2)), Format::JsonLines, only(&["twice"]));
    assert_eq!(connection.export(&some, &path, &quiet).await, Ok(2));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "{\"twice\":492}\n{\"twice\":488}\n");
    // What is shown first is what the file starts with.
    let shown = connection.export_sample(&some).await.unwrap();
    assert_eq!(text_of(&shown, some.format, &some.options).unwrap(), std::fs::read_to_string(&path).unwrap());

    let stages = |text| Source::Pipeline(Pipeline::read(text).unwrap());
    let grouped = "[{ $group: { _id: '$even', sum: { $sum: '$n' } } }, { $sort: { _id: 1 } }]";
    let grouped = export(stages(grouped), Format::Json, only(&["sum"]));
    assert_eq!(connection.export(&grouped, &path, &quiet).await, Ok(2));
    assert_eq!(std::fs::read_to_string(&path).unwrap(), "[\n{\"sum\":15625},\n{\"sum\":15500}\n]\n");
    assert_eq!(connection.export_sample(&grouped).await.unwrap().len(), 2);

    // Documents already read, written as they are stored.
    let read = connection.find(&name, "c", &Find::read("{ n: 249 }", "", "").unwrap(), 0, 5).await.unwrap().documents;
    let dump = export(Source::Documents(read), Format::Bson, all());
    assert_eq!(connection.export(&dump, &path, &quiet).await, Ok(1));
    let stored = mongodb::bson::RawDocumentBuf::from_bytes(std::fs::read(&path).unwrap()).unwrap();
    assert_eq!(stored.get_document("late").unwrap().get_str("$numberLong"), Ok("7"));

    let excel = export(find("", "", 0, None), Format::Excel, all());
    assert_eq!(connection.export(&excel, &path, &quiet).await, Ok(250));
    assert_eq!(std::fs::read(&path).unwrap()[..2], *b"PK");

    // One that fails or is stopped leaves what was there, and nothing half done.
    std::fs::write(&path, "mine").unwrap();
    let fails =
        export(stages("[{ $project: { x: { $divide: [1, { $subtract: ['$n', 200] }] } } }]"), Format::Json, all());
    connection.export(&fails, &path, &quiet).await.unwrap_err();
    let writes = export(stages("[{ $out: 'd' }]"), Format::Json, all());
    connection.export(&writes, &path, &quiet).await.unwrap_err();
    connection.export_sample(&writes).await.unwrap_err();
    let slow = "{ $where: 'sleep(20) || true' }";
    let slow = export(find(slow, "", 0, None), Format::Csv, only(&["n"]));
    let stopped = tokio::time::timeout(std::time::Duration::from_millis(300), connection.export(&slow, &path, &quiet));
    assert!(stopped.await.is_err());
    assert_eq!(std::fs::read(&path).unwrap(), b"mine");
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 1);
    assert!(!db.list_collection_names().await.unwrap().contains(&"d".to_string()));
    let nowhere = connection.export(&whole, &folder.join("no/out"), &quiet).await.unwrap_err();
    assert_eq!(nowhere, format!("There is no folder {}.", folder.join("no").display()));

    db.drop().await.unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}
