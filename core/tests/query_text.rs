//! What people type for a query, taken from the shipping app's own cases
//! (`src/lib/__tests__/shellDoc.test.ts`).

use mongodb::bson::{
    doc, oid::ObjectId, spec::BinarySubtype, Binary, Bson, DateTime, Decimal128, Document, Regex, Timestamp,
};
use mqlens_core::query_text::{leaves_out_g, parse, parse_filter, to_text};
use std::str::FromStr;

const ID: &str = "507f1f77bcf86cd799439011";

fn id() -> ObjectId {
    ObjectId::parse_str(ID).unwrap()
}

fn regex(pattern: &str, options: &str) -> Regex {
    Regex { pattern: pattern.into(), options: options.into() }
}

#[track_caller]
fn reads(text: &str, expected: Document) {
    assert_eq!(parse(text), Ok(expected), "{text}");
}

#[test]
fn objects_read_as_the_shell_reads_them() {
    reads("", doc! {});
    reads("  { } ", doc! {});
    reads(r#"{"a": 1, "b": [true, false, null, "x"]}"#, doc! { "a": 1, "b": [true, false, Bson::Null, "x"] });
    reads("{ a: 'x', $or: [{ b_1: 2 }, { 'c.d': 3, }], }", doc! { "a": "x", "$or": [{ "b_1": 2 }, { "c.d": 3 }] });
    reads("total: { $gt: 300 }, region: 'EU'", doc! { "total": { "$gt": 300 }, "region": "EU" });
    reads("{ a: 1 };", doc! { "a": 1 });
    reads("{ 5: 'x', naïve: 2 }", doc! { "5": "x", "naïve": 2 });
    reads("{ a: /* one */ 1, // two\n b: 2 }", doc! { "a": 1, "b": 2 });
    reads(r"{ a: 'it\'s \n \u00e9 \x41 \u{1F600}' }", doc! { "a": "it's \n é A 😀" });
}

#[test]
fn numbers_keep_their_value() {
    reads("{ a: 9007199254740993, b: -9223372036854775808 }", doc! { "a": 9007199254740993i64, "b": i64::MIN });
    reads("{ a: 1.5, b: -2e3, c: .5, d: 0x1F, e: 5.0 }", doc! { "a": 1.5, "b": -2000.0, "c": 0.5, "d": 31, "e": 5.0 });
    reads("{ a: 99999999999999999999 }", doc! { "a": 1e20 });
    reads(
        "{ a: 2 * 3 + 4, b: (1 + 2) / 2, c: 10 - 3, d: 60 * 60 * 24 * 1000 }",
        doc! { "a": 10, "b": 1.5, "c": 7, "d": 86400000 },
    );
}

#[test]
fn shell_types_are_read() {
    reads(&format!("{{ a: ObjectId('{ID}'), b: new ObjectId(\"{ID}\") }}"), doc! { "a": id(), "b": id() });
    let day = DateTime::parse_rfc3339_str("2026-12-30T00:00:00Z").unwrap();
    let at = DateTime::parse_rfc3339_str("2026-12-30T10:15:00.5+02:00").unwrap();
    reads("{ a: ISODate('2026-12-30'), b: new Date(\"2026-12-30\") }", doc! { "a": day, "b": day });
    reads("{ a: ISODate('2026-12-30T10:15:00.5+0200'), b: ISODate('2026-12-30T00:00') }", doc! { "a": at, "b": day });
    reads("{ a: new Date(5) }", doc! { "a": DateTime::from_millis(5) });
    reads(
        "{ a: NumberLong('9007199254740993'), b: Long(7), c: NumberInt(5), d: NumberDecimal('1.10'), e: Double(2) }",
        doc! { "a": 9007199254740993i64, "b": 7i64, "c": 5, "d": Decimal128::from_str("1.10").unwrap(), "e": 2.0 },
    );
    let uuid = uuid::Uuid::from_u128(7);
    reads(
        &format!("{{ a: UUID('{uuid}'), b: BinData(0, 'AQI=') }}"),
        doc! {
            "a": Binary { subtype: BinarySubtype::Uuid, bytes: uuid.as_bytes().to_vec() },
            "b": Binary { subtype: BinarySubtype::Generic, bytes: vec![1, 2] },
        },
    );
    let time = Timestamp { time: 1, increment: 2 };
    reads("{ a: Timestamp(1, 2), b: Timestamp({ t: 1, i: 2 }) }", doc! { "a": time, "b": time });
    reads("{ a: MinKey(), b: MaxKey }", doc! { "a": Bson::MinKey, "b": Bson::MaxKey });
    let ago = parse("{ a: { $gte: new Date(Date.now() - 1000) } }").unwrap();
    let ago = ago.get_document("a").unwrap().get_datetime("$gte").unwrap().timestamp_millis();
    assert!((500..60_000).contains(&(DateTime::now().timestamp_millis() - ago)));
}

#[test]
fn extended_json_is_read() {
    reads(
        &format!(
            r#"{{ "a": {{ "$oid": "{ID}" }}, "b": {{ "$numberLong": "7" }}, "c": {{ "$date": {{ "$numberLong": "5" }} }} }}"#
        ),
        doc! { "a": id(), "b": 7i64, "c": DateTime::from_millis(5) },
    );
    reads("{ a: { $timestamp: { t: 1, i: 2 } } }", doc! { "a": Timestamp { time: 1, increment: 2 } });
    // Operators, not types.
    reads(
        "{ a: { $regex: 'x', $options: 'i' }, b: { $type: 'date' } }",
        doc! { "a": { "$regex": "x", "$options": "i" }, "b": { "$type": "date" } },
    );
}

#[test]
fn patterns_are_read() {
    reads(r"{ a: /^a\/[/]c$/i, b: RegExp('x', 'm') }", doc! { "a": regex(r"^a\/[/]c$", "i"), "b": regex("x", "m") });
    reads("a: /“ACME”/", doc! { "a": regex("“ACME”", "") });
    // Changes nothing about which documents match.
    reads("a: /test/gi", doc! { "a": regex("test", "i") });
    // Would match more than was asked.
    assert!(parse("a: /test/y").unwrap_err().contains("flag y"));
    assert!(leaves_out_g("a: [{ b: /test/gi }]"));
    assert!(leaves_out_g("a: RegExp('test', 'g')"));
    assert!(!leaves_out_g("a: /g/i, g: '/a/g'"));
    assert!(!leaves_out_g("a: /test/g, b: "), "it does not run");
}

#[test]
fn text_pasted_from_a_document_or_chat_is_read() {
    reads("{“domain”: “a.com”}", doc! { "domain": "a.com" });
    reads("{a: ‘x’, b: ‘O’Reilly’}", doc! { "a": "x", "b": "O’Reilly" });
    reads("{domain\u{200b}:\u{a0}“x”\u{200b}};", doc! { "domain": "x" });
    reads("q: “a\\nb”", doc! { "q": "a\nb" });
    reads("{ a\u{200c}b: 1 }", doc! { "a\u{200c}b": 1 });
}

#[test]
fn an_id_on_its_own_is_looked_up() {
    for text in [ID.to_string(), format!(" '{ID}' "), format!("ObjectId(\"{ID}\")")] {
        assert_eq!(parse_filter(&text), Ok(doc! { "_id": id() }), "{text}");
    }
    assert_eq!(parse_filter("a: 1"), Ok(doc! { "a": 1 }));
}

#[test]
fn what_cannot_be_read_says_where() {
    for (text, error) in [
        ("{ a: }", "Line 1, column 6: a value is missing here."),
        ("{ a: 1,\n  b 2 }", "Line 2, column 5: a colon is missing here."),
        ("{ a: 1", "Line 1, column 7: a closing } is missing here."),
        ("{ a: 'x }", "Line 1, column 6: this text is never closed."),
        ("{ a.b: 1 }", "Line 1, column 4: a field name with a dot needs quotes."),
        ("{ a: foo }", "Line 1, column 6: foo is not something MQLens can read. Text needs quotes."),
        ("{ a: ObjectId('12') }", "Line 1, column 6: an ObjectId needs 24 hexadecimal digits."),
        ("{ a: NumberInt(9999999999) }", "Line 1, column 6: NumberInt cannot hold this value."),
        (
            "{ a: new Date('2026-12-30T10:00') }",
            "Line 1, column 10: this date needs a time zone, such as a Z at the end.",
        ),
        ("{ a: 1 } b", "Line 1, column 10: nothing can follow the closing }."),
        ("[1]", "Line 1, column 1: a field name is missing here."),
        ("5 + 5", "Line 1, column 3: a colon is missing here."),
    ] {
        assert_eq!(parse(text).unwrap_err(), error, "{text}");
    }
    for text in [
        "{ a: `x` }",
        "{ a: b[0] }",
        "{ a: 'x' * 2 }",
        "{ a: process.exit() }",
        "{",
        "'",
        "/",
        "{ a: /x",
        "{ a: 1 2 }",
        "{ a: ISODate('soon') }",
        "{ a: ISODate('2026-12-30T10:00+1é2') }",
    ] {
        assert!(parse(text).is_err(), "{text}");
    }
    let deep = "[".repeat(100_000);
    assert!(parse(&format!("a: {deep}")).unwrap_err().contains("nested too deeply"));
}

#[test]
fn a_document_reads_back_as_it_is_shown() {
    let document = doc! {
        "_id": id(), "name": "Ada \"A\"\n", "with.dot": 1, "": 2, "total": Decimal128::from_str("449.31").unwrap(),
        "count": 7i64, "whole": 5.0, "tiny": -1e-300, "nan": f64::NEG_INFINITY, "zero": -0.0,
        "at": DateTime::from_millis(1_798_000_000_123), "far": DateTime::from_millis(i64::MAX),
        "uuid": Binary { subtype: BinarySubtype::Uuid, bytes: vec![7; 16] },
        "bytes": Binary { subtype: BinarySubtype::UserDefined(0x80), bytes: vec![1, 2, 3] },
        "re": [regex("a/b", "i"), regex("^x$", ""), regex("", "")],
        "ts": Timestamp { time: 1, increment: 2 }, "min": Bson::MinKey, "max": Bson::MaxKey, "none": Bson::Null,
        "code": Bson::JavaScriptCode("f()".into()), "empty": [], "nothing": {},
        "items": [{ "sku": "MQL-100", "quantity": 2 }, { "sku": "MQL-204", "quantity": 1 }],
    };
    let text = to_text(&document);
    assert_eq!(parse(&text), Ok(document), "{text}");
}

#[test]
fn a_document_is_laid_out_to_be_read() {
    let document = doc! { "_id": id(), "a-b": "x", "items": [{ "sku": "MQL-100", "quantity": 2 }, { "sku": "MQL-204", "quantity": 1 }], "city": { "name": "Oslo" } };
    let shown = r#"{
  _id: ObjectId("507f1f77bcf86cd799439011"),
  "a-b": "x",
  items: [
    { sku: "MQL-100", quantity: 2 },
    { sku: "MQL-204", quantity: 1 }
  ],
  city: { name: "Oslo" }
}"#;
    assert_eq!(to_text(&document), shown);
}
