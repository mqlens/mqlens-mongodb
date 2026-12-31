use mongodb::bson::{doc, oid::ObjectId, Bson, DateTime, Document};
use mqlens_core::connect::Connection;
use mqlens_core::import::{Columns, Done, Existing, Format, Found, Import, Input, Kind};
use mqlens_core::oidc_login::no_browser_opener;
use std::sync::Mutex;

fn text(format: Format, text: &str) -> Import {
    Import { input: Input::Text(text.into()), format, columns: Columns::default() }
}

fn csv(typed: &str, change: impl FnOnce(&mut Columns)) -> Import {
    let mut import = text(Format::Csv, typed);
    change(&mut import.columns);
    import
}

fn read(import: &Import) -> Result<Vec<Document>, String> {
    let mut reader = import.open()?;
    std::iter::from_fn(|| reader.next_document().transpose()).collect()
}

fn found(import: &Import) -> Result<Found, String> {
    import.check(&|_| true)
}

#[test]
fn json_is_a_list_or_documents_one_after_another() {
    let expected = [doc! { "b": "},{ \"[", "a": [1, { "x": 5_000_000_000i64 }] }, doc! { "a": 1.5 }];
    let (one, two) = (r#"{ "b": "},{ \"[", "a": [1, {"x": 5000000000}] }"#, r#"{"a": 1.5}"#);
    for typed in [
        format!("[{one},\n{two}]\n"),
        format!("{one}\n{two}\n"),
        format!("\u{feff}\n{one}\n\n{two}"),
        format!("[\n  {},\n  {two}\n]", one.replace(", ", ",\n  ")),
    ] {
        assert_eq!(read(&text(Format::Json, &typed)).unwrap(), expected, "{typed}");
    }
    let first = read(&text(Format::Json, one)).unwrap().remove(0);
    assert_eq!(first.keys().collect::<Vec<_>>(), ["b", "a"]);
    assert_eq!(read(&text(Format::Json, " [ ] ")).unwrap(), []);
    let typed = r#"{"_id": {"$oid": "65f000000000000000000001"}, "at": {"$date": "2024-01-02T03:04:05Z"}}"#;
    let at = DateTime::parse_rfc3339_str("2024-01-02T03:04:05Z").unwrap();
    let id = ObjectId::parse_str("65f000000000000000000001").unwrap();
    assert_eq!(read(&text(Format::Json, typed)).unwrap(), [doc! { "_id": id, "at": at }]);
}

#[test]
fn json_that_cannot_be_read_says_where() {
    for (typed, problem) in [
        ("{\"a\":1}\n\n{\"a\":\n nope}", "Line 4: "),
        ("{\"a\":1}\n{\"a\":", "Line 2: This document has no end."),
        ("[{\"a\":1},\n{\"a\":2}", "Line 2: The list has no end."),
        ("[1, 2]", "Line 1: A document has to start with {."),
        ("name,age\n", "Line 1: A document has to start with {."),
        ("[{\"a\":1}]\n{\"a\":2}", "Line 2: There is more after the end of the list."),
        ("{\"a\": {\"$oid\": \"nope\"}}", "Line 1: "),
    ] {
        let error = read(&text(Format::Json, typed)).unwrap_err();
        assert!(error.starts_with(problem), "{typed}: {error}");
    }
}

#[test]
fn a_column_gets_the_type_its_values_have() {
    let typed = "\u{feff}_id,name,zip,price,ok,at,tags,none,mixed,big\n\
        65f000000000000000000001,Ada,0150,49.00,true,2026-11-02,[1],,1,12345678901234567890\n\
        65f000000000000000000002,,7,120,FALSE,2026-11-02 10:30:00,\"{\"\"x\"\":2}\",,x,1\n";
    let mut import = csv(typed, |_| {});
    let preview = import.preview(1).unwrap();
    assert_eq!(
        preview.columns,
        [
            ("_id", Kind::ObjectId),
            ("name", Kind::Text),
            ("zip", Kind::Text),
            ("price", Kind::Number),
            ("ok", Kind::Bool),
            ("at", Kind::Date),
            ("tags", Kind::Json),
            ("none", Kind::Text),
            ("mixed", Kind::Text),
            ("big", Kind::Text),
        ]
        .map(|(name, kind)| (name.to_string(), kind))
    );
    assert_eq!(preview.rows.len(), 1);
    assert_eq!(preview.rows[0][2], "0150");
    import.columns.kinds = preview.columns.into_iter().map(|(_, kind)| kind).collect();
    let id = |last| ObjectId::parse_str(format!("65f00000000000000000000{last}")).unwrap();
    let at = |text| DateTime::parse_rfc3339_str(text).unwrap();
    let first = doc! { "_id": id(1), "name": "Ada", "zip": "0150", "price": 49.0, "ok": true,
    "at": at("2026-11-02T00:00:00Z"), "tags": [1], "mixed": "1", "big": "12345678901234567890" };
    let second = doc! { "_id": id(2), "zip": "7", "price": 120i64, "ok": false,
    "at": at("2026-11-02T10:30:00Z"), "tags": { "x": 2 }, "mixed": "x", "big": "1" };
    assert_eq!(read(&import).unwrap(), [first, second]);
}

#[test]
fn codes_stay_text() {
    let kinds = |typed: &str| {
        let columns = csv(typed, |columns| columns.named = false).preview(0).unwrap().columns;
        columns.into_iter().map(|(_, kind)| kind).collect::<Vec<_>>()
    };
    assert_eq!(kinds("0150,12E4,+47123,1.2.3,-,inf\n0151,13E4,+47124,1.2.4,-,nan"), [Kind::Text; 6]);
    assert_eq!(kinds("-1,0,0.5,1700000000000\n"), [Kind::Number; 4]);
    // A few words in between do not make numbers a text, but codes do.
    let rows = "10001,1.5,1\n".repeat(18);
    assert_eq!(kinds(&format!("{rows}0150,on request,\n")), [Kind::Text, Kind::Number, Kind::Number]);
    assert_eq!(kinds(&format!("{rows}{}", "1,n/a,1\n".repeat(3))), [Kind::Number, Kind::Text, Kind::Number]);
}

#[test]
fn values_that_do_not_fit_stay_text_and_are_told_of() {
    let kinds = vec![Kind::Number, Kind::Date];
    let typed = "price,at\n1,2026-01-01\n\"two\nlines\",soon\n007,1700000000000\nNaN,2026-13-01\n";
    let import = csv(typed, |columns| columns.kinds = kinds);
    let documents = read(&import).unwrap();
    assert_eq!(documents[1], doc! { "price": "two\nlines", "at": "soon" });
    assert_eq!(documents[2], doc! { "price": "007", "at": DateTime::from_millis(1700000000000) });
    assert_eq!(documents[3], doc! { "price": "NaN", "at": "2026-13-01" });
    let found = found(&import).unwrap();
    assert_eq!((found.documents, found.as_text), (4, 5));
    let first = found.first_as_text.unwrap();
    assert_eq!((first.line, &*first.column, &*first.value), (3, "price", "two\nlines"));
}

#[test]
fn columns_are_read_as_asked() {
    let typed = "made by hand\nname;'a;b';\n x ;;3\n";
    let import = csv(typed, |columns| {
        columns.separator = b';';
        columns.quote = b'\'';
        columns.skip = 1;
        columns.leave_out_empty = false;
        columns.kinds = vec![Kind::Text, Kind::Number, Kind::Number];
    });
    assert_eq!(read(&import).unwrap(), [doc! { "name": " x ", "a;b": Bson::Null, "column3": 3i64 }]);

    let bare = csv("1,2\n3,4,\n", |columns| columns.named = false);
    let names = bare.preview(9).unwrap().columns.into_iter().map(|(name, _)| name);
    assert_eq!(names.collect::<Vec<_>>(), ["column1", "column2", "column3"]);

    // Names with dots are fields inside others, as exported.
    let typed = "a.x,b,a.y.z\n1,2,3\n,,\n";
    let nested = csv(typed, |columns| columns.kinds = vec![Kind::Number; 3]);
    let expected = [doc! { "a": { "x": 1i64, "y": { "z": 3i64 } }, "b": 2i64 }];
    assert_eq!(read(&nested).unwrap(), expected);
}

#[test]
fn tables_that_cannot_be_read_say_why() {
    for (typed, problem) in [
        ("a,a\n1,2\n", "There are two columns named a."),
        ("a,b,a.x\n1,2,3\n", "The columns a and a.x cannot both be in one document."),
        ("a,b\n1,2\n1,2,3\n", "Line 3 has more values than there are columns."),
        ("", "There is nothing in it."),
    ] {
        let kinds = vec![Kind::Text; typed.lines().next().map_or(0, |line| line.split(',').count())];
        let import = csv(typed, |columns| columns.kinds = kinds);
        assert_eq!(read(&import).unwrap_err(), problem, "{typed}");
    }
    let changed = csv("a,b\n1,2\n", |columns| columns.kinds = vec![Kind::Text]);
    assert!(read(&changed).unwrap_err().contains("has other columns now"));
}

#[test]
fn separators_and_formats_are_guessed() {
    use mqlens_core::import::{fits, format_of};
    let separator = |typed, skip| csv(typed, |columns| columns.skip = skip).separator().unwrap();
    assert_eq!(separator("a;b,c;d\n1,1,1,1,1", 0), b';');
    assert_eq!(separator("1,2,3\na\tb", 1), b'\t');
    assert_eq!(separator("one", 0), b',');
    assert!(fits("", Kind::Number) && fits("7", Kind::Number) && !fits("x", Kind::Number));
    assert_eq!(format_of("x.BSON".as_ref()), Format::Bson);
    assert_eq!(format_of("x.ndjson".as_ref()), Format::Json);
    assert_eq!(format_of("x.tsv".as_ref()), Format::Csv);
}

#[test]
fn bson_is_read_as_stored() {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("a.bson");
    let documents = [doc! { "_id": 1, "v": { "$numberLong": "7", "other": 1 } }, doc! { "_id": 2 }];
    let mut bytes: Vec<u8> = documents.iter().flat_map(|one| mongodb::bson::to_vec(one).unwrap()).collect();
    let import = Import { input: Input::File(path.clone()), format: Format::Bson, columns: Columns::default() };
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(read(&import).unwrap(), documents);
    assert_eq!(import.preview(1).unwrap().documents, documents[..1]);
    bytes.pop();
    std::fs::write(&path, &bytes).unwrap();
    assert_eq!(read(&import).unwrap_err(), "Document 2 is broken, or this is not a BSON file.");
    std::fs::write(&path, "[{}]").unwrap();
    assert_eq!(read(&import).unwrap_err(), "Document 1 is broken, or this is not a BSON file.");
}

async fn open(uri: &str, mode: &str) -> Connection {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await.unwrap()
}

#[tokio::test]
async fn documents_are_added_to_a_collection() {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_core_import_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let there = db.collection::<Document>("c");
    let connection = open(&uri, "normal").await;
    let lines = |ids: std::ops::Range<i32>, v: &str| {
        let lines: String = ids.map(|n| format!("{{\"_id\":{n},\"v\":\"{v}\"}}\n")).collect();
        text(Format::Json, &lines)
    };
    let quiet = |_| {};
    let done = |added, replaced, skipped| Done { added, replaced, skipped, as_text: 0 };

    let told = Mutex::new(Vec::new());
    let tell = |count| told.lock().unwrap().push(count);
    let whole = connection.import(&name, "c", &lines(0..1200, "a"), Existing::Stop, false, &tell).await;
    assert_eq!(whole, Ok(done(1200, 0, 0)));
    assert_eq!(told.into_inner().unwrap(), [500, 1000, 1200]);

    // The server tells which are there: 7.0 is the same as 7.
    let mut again = lines(1190..1210, "b");
    if let Input::Text(text) = &mut again.input {
        text.push_str("{\"_id\": 7.0, \"v\": \"b\"}\n{\"v\": \"new\"}\n{\"_id\": 1209, \"v\": \"twice\"}\n");
    }
    assert_eq!(connection.import(&name, "c", &again, Existing::Skip, false, &quiet).await, Ok(done(11, 0, 12)));
    assert_eq!(there.count_documents(doc! { "v": "a" }).await.unwrap(), 1200);
    assert_eq!(connection.import(&name, "c", &again, Existing::Replace, false, &quiet).await, Ok(done(1, 22, 0)));
    assert_eq!(there.count_documents(doc! { "v": "a" }).await.unwrap(), 1189);
    assert_eq!(there.find_one(doc! { "_id": 1209 }).await.unwrap().unwrap().get_str("v"), Ok("twice"));

    let error = connection.import(&name, "c", &lines(1300..2500, "c"), Existing::Stop, false, &quiet).await;
    assert_eq!(error, Ok(done(1200, 0, 0)));
    let error = connection.import(&name, "c", &lines(700..1300, "d"), Existing::Stop, false, &quiet).await;
    assert_eq!(error.unwrap_err(), "A document with the _id 700 is there already. Nothing was imported.");
    let mut late = lines(3000..3700, "d");
    if let Input::Text(text) = &mut late.input {
        text.push_str("{\"_id\": 1}");
    }
    let error = connection.import(&name, "c", &late, Existing::Stop, false, &quiet).await;
    let expected = "A document with the _id 1 is there already. 700 documents were imported before that.";
    assert_eq!(error.unwrap_err(), expected);
    let broken = text(Format::Json, "{\"v\": \"e\"}\n{\"v\": ");
    let error = connection.import(&name, "c", &broken, Existing::Skip, false, &quiet).await.unwrap_err();
    assert_eq!(error, "Line 2: This document has no end. 1 document was imported before that.");

    // Another rule the server has is not about the same `_id`.
    let rule = mongodb::options::IndexOptions::builder().unique(true).build();
    let index = mongodb::IndexModel::builder().keys(doc! { "k": 1 }).options(rule).build();
    db.collection::<Document>("u").create_index(index).await.unwrap();
    let same = text(Format::Json, r#"{"_id": 1, "k": 1}{"_id": 2, "k": 1}{"_id": 3, "k": 2}"#);
    let error = connection.import(&name, "u", &same, Existing::Skip, false, &quiet).await.unwrap_err();
    assert!(error.contains("k_1") && error.ends_with(" 2 documents were imported before that."), "{error}");

    let guarded = open(&uri, "confirm_destructive").await;
    let mild = guarded.import(&name, "g", &lines(0..1, "a"), Existing::Skip, false, &quiet).await;
    assert_eq!(mild, Ok(done(1, 0, 0)));
    assert!(guarded.import(&name, "g", &lines(0..1, "b"), Existing::Replace, false, &quiet).await.is_err());
    assert!(guarded.import(&name, "g", &lines(0..1, "b"), Existing::Replace, true, &quiet).await.is_ok());
    let fixed = open(&uri, "read_only").await;
    assert!(fixed.import(&name, "g", &lines(5..6, "b"), Existing::Skip, true, &quiet).await.is_err());
    assert_eq!(db.collection::<Document>("g").count_documents(doc! {}).await.unwrap(), 1);
    db.drop().await.unwrap();
}
