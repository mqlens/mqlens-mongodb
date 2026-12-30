use mongodb::bson::doc;
use mqlens_core::tree::{fields, Field};

#[test]
fn a_document_opens_level_by_level() {
    let document = doc! {
        "name": "Ada", "n": 1_i64, "tags": ["a", { "deep": true }], "empty": {}, "at": null,
    };
    let field = |name: &str, value: &str, kind, nested| Field { name: name.into(), value: value.into(), kind, nested };
    assert_eq!(
        fields(&document, &[]),
        [
            field("name", "Ada", "String", false),
            field("n", "1", "Int64", false),
            field("tags", "[ 2 items ]", "Array", true),
            field("empty", "{ 0 fields }", "Object", false),
            field("at", "null", "Null", false),
        ]
    );
    let tags = [field("0", "a", "String", false), field("1", "{ 1 field }", "Object", true)];
    assert_eq!(fields(&document, &[2]), tags);
    assert_eq!(fields(&document, &[2, 1]), [field("deep", "true", "Boolean", false)]);
    // Nothing is below a plain value, or a place that is not there.
    assert_eq!(fields(&document, &[0]), []);
    assert_eq!(fields(&document, &[9, 1]), []);
}
