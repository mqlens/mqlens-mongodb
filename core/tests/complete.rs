use mongodb::bson::{doc, oid::ObjectId, DateTime};
use mqlens_core::complete::{ids_in_filter, suggest, Fields, Place};

fn fields() -> Fields {
    let mut fields = Fields::default();
    fields.learn(&doc! {
        "_id": ObjectId::new(), "paid": true, "placed": DateTime::now(), "names": "a",
        "address": { "city": "Oslo", "zip": 1 }, "items": [1, { "sku": "a", "size": { "w": 1 } }],
        "odd key": 1, "none": null,
    });
    // The first type that says something is kept.
    fields.learn(&doc! { "none": 1, "paid": null });
    fields
}

/// What is offered at `|`: labels, and the text after taking the first.
fn at(place: Place, text: &str) -> (Vec<String>, String) {
    let (before, after) = text.split_once('|').unwrap();
    let found = suggest(place, before, after, &fields());
    let taken = found
        .items
        .first()
        .map_or_else(String::new, |item| format!("{}{}{after}", &before[..before.len() - found.replaces], item.insert));
    (found.items.into_iter().map(|item| item.label).collect(), taken)
}

fn labels(place: Place, text: &str) -> Vec<String> {
    at(place, text).0
}

#[test]
fn fields_are_offered_where_a_name_goes() {
    use Place::*;
    assert_eq!(at(Filter, "{ pa|"), (vec!["paid".into()], "{ paid: ".into()));
    // The braces may be left out.
    assert_eq!(at(Filter, "PA|").1, "paid: ");
    assert_eq!(at(Filter, "paid: true, pl|").1, "paid: true, placed: ");
    assert_eq!(at(Filter, "{ pa| : true }").1, "{ paid : true }");
    assert_eq!(at(Filter, "{ \"pa|\": true }").1, "{ \"paid\": true }");
    assert_eq!(at(Filter, "{ address.c|").1, "{ \"address.city\": ");
    assert_eq!(at(Filter, "{ odd|").1, "{ \"odd key\": ");
    assert_eq!(labels(Filter, "{ items.s|"), ["items.size", "items.size.w", "items.sku"]);
    assert_eq!(labels(Filter, "{ $or: [{ pa|"), ["paid"]);
    assert_eq!(labels(Filter, "{ items: { $elemMatch: { sk|"), ["sku"]);
    assert_eq!(at(Sort, "{ pa|").1, "{ paid: ${1:1}");
    assert_eq!(at(Shown, "{ pa|").1, "{ paid: ${1:1}");
    // A document is written level by level.
    assert_eq!(labels(Document, "{ address: { c|"), ["city"]);
    assert_eq!(labels(Document, "{ items: [{ s|"), ["size", "sku"]);
    assert_eq!(labels(Document, "{ address.|"), [""; 0]);
}

#[test]
fn operators_are_offered_in_a_filter() {
    use Place::*;
    assert_eq!(labels(Filter, "{ $o|"), ["$or"]);
    assert_eq!(at(Filter, "{ $o|").1, r"{ \$or: [{ $1 }]");
    assert_eq!(labels(Filter, "{ zip: { $gt|"), ["$gt", "$gte"]);
    assert_eq!(at(Filter, "{ zip: $gt|").1, r"{ zip: { \$gt: $1 }");
    assert_eq!(labels(Filter, "{ zip: { $gt|: 1 }"), [""; 0]);
    assert_eq!(labels(Filter, "{ zip: { $g|"), ["$gt", "$gte"]);
    assert_eq!(at(Filter, "{ zip: { $g|").1, r"{ zip: { \$gt: ");
    assert_eq!(at(Filter, "{ zip: $i|").1, r"{ zip: { \$in: [$1] }");
    assert_eq!(labels(Document, "{ $o|"), [""; 0]);
}

#[test]
fn values_are_offered_for_the_type_of_the_field() {
    use Place::*;
    assert_eq!(at(Filter, "{ placed: I|").1, "{ placed: ISODate(\"$1\")");
    assert_eq!(labels(Filter, "{ paid: t|"), ["true", "Timestamp"]);
    assert_eq!(labels(Filter, "{ _id: { $in: [Ob|"), ["ObjectId"]);
    // N could be several; the one the field holds comes first.
    assert_eq!(labels(Document, "{ none: N|")[0], "NumberInt");
    assert_eq!(labels(Sort, "{ paid: t|"), [""; 0]);
}

#[test]
fn nothing_gets_in_the_way() {
    use Place::*;
    for text in [
        "",
        "{ |",
        "{ paid: |",
        "{ paid: true|",
        "{ paid|: 1 }",
        "{ a: 'pa|",
        "{ zip: 1|",
        "ISODate(\"2|",
        "{ a: /pa|",
        "{ a: 1 } pa|",
        "{ pa|id: 1 }",
        "{ a: 1 } // pa|",
    ] {
        let text = if text.contains('|') { text.to_string() } else { format!("{text}|") };
        assert_eq!(labels(Filter, &text), [""; 0], "{text}");
    }
    // Brackets in text do not count, and an escaped quote does not end it.
    assert_eq!(labels(Filter, r#"{ a: "}\"{", pa|"#), ["paid"]);
}

#[test]
fn an_update_is_offered_its_operators() {
    use Place::Update;
    assert_eq!(at(Update, "{ $se|").0, ["$set", "$setOnInsert"]);
    assert_eq!(at(Update, "{ $se|").1, r"{ \$set: { $1 }");
    assert_eq!(labels(Update, "{ $set: { pa|"), ["paid"]);
    assert_eq!(labels(Update, "{ $set: { address.c|"), ["address.city"]);
    assert_eq!(labels(Update, "{ $set: { paid: t|"), ["true", "Timestamp"]);
    assert_eq!(labels(Update, "[{ $uns|"), ["$unset"]);
    assert_eq!(labels(Update, "{ pa|"), [""; 0]);
}

/// Tab moves on to the next box, so there is one place to type at.
#[test]
fn nothing_offered_has_a_second_place_to_type() {
    for (text, place) in [("{ zip: { $m", Place::Filter), ("{ zip: Ti", Place::Filter)] {
        let found = suggest(place, text, "", &fields());
        assert!(!found.items.is_empty());
        assert!(found.items.iter().all(|item| !item.insert.contains("$2")));
    }
}

/// A name is written by whoever wrote the document, and must stay one.
#[test]
fn a_name_cannot_end_the_text_it_is_in() {
    let name = "pay\"'\\\n$1}: 1, x";
    let mut fields = Fields::default();
    fields.learn(&doc! { name: 1 });
    for (before, after) in
        [("{ pay", ""), ("{ \"pay", ""), ("{ \"pay", "\": 1 }"), ("{ 'pay", ""), ("{ 'pay", "': 1 }")]
    {
        let found = suggest(Place::Filter, before, after, &fields);
        let insert = &found.items[0].insert;
        // As the editor reads a snippet.
        let (mut taken, mut chars) = (String::new(), insert.chars());
        while let Some(c) = chars.next() {
            taken.push(if c == '\\' { chars.next().unwrap() } else { c });
            assert!(c != '$', "{insert}");
        }
        let end = if after.is_empty() { "1 }" } else { after };
        let text = format!("{}{taken}{end}", &before[..before.len() - found.replaces]);
        assert_eq!(mqlens_core::query_text::parse(&text), Ok(doc! { name: 1 }), "{text}");
    }
}

#[test]
fn long_names_are_not_kept() {
    let mut fields = Fields::default();
    fields.learn(&doc! { "pa".repeat(1000): { "below": 1 }, "part": 1 });
    let found = suggest(Place::Filter, "pa", "", &fields);
    assert_eq!(found.items.iter().map(|item| &item.label).collect::<Vec<_>>(), ["part"]);
}

#[test]
fn an_id_typed_as_text_is_looked_up_as_an_id() {
    let id = "6b357bf098d6068bdb33e000";
    let mut fields = fields();
    fields.learn(&doc! { "owner": { "id": null } });
    fields.learn(&doc! { "owner": { "id": ObjectId::new() }, "code": "x" });
    fields.learn(&doc! { "owner": { "id": null } });
    let with = |text: &str| ids_in_filter(&text.replace("ID", id), &fields).map(|text| text.replace(id, "ID"));
    let some = |text: &str| Some(text.to_string());
    assert_eq!(with("_id: 'ID'"), some("_id: ObjectId(\"ID\")"));
    assert_eq!(with("{ 'owner.id':  \"ID\" }"), some("{ 'owner.id':  ObjectId(\"ID\") }"));
    assert_eq!(with("{ owner: { id: 'ID' } }"), some("{ owner: { id: ObjectId(\"ID\") } }"));
    assert_eq!(
        with("{ $or: [{ _id: { $in: ['ID', 1] } }, { _id: { $not: { $eq: 'ID' } } }] }"),
        some("{ $or: [{ _id: { $in: [ObjectId(\"ID\"), 1] } }, { _id: { $not: { $eq: ObjectId(\"ID\") } } }] }")
    );
    // Text elsewhere stays text, though the same letters are an id beside it.
    assert_eq!(with("{ code: 'ID', _id: 'ID' }"), some("{ code: \"ID\", _id: ObjectId(\"ID\") }"));
    for as_it_is in [
        "",
        "ID",
        "{ code: 'ID' }",
        "_id: ObjectId('ID')",
        "_id: { $regex: 'ID' }",
        "_id: 'short'",
        "_id: 'ID",
        "unknown: 'ID'",
        "{ a:  NaN }",
    ] {
        assert_eq!(with(as_it_is), None, "{as_it_is}");
    }
}
