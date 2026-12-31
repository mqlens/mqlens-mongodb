//! What to offer while a query or a document is typed.

use crate::query_text::{name_text, one_line, parse, quoted};
use crate::tree::kind;
use mongodb::bson::{oid::ObjectId, Bson, Document};
use std::collections::BTreeMap;

/// What the text is for.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Place {
    Filter,
    Sort,
    /// The fields a query shows.
    Shown,
    Document,
    Update,
}

/// The fields documents were seen to have, by dotted path, with their types.
//
// ponytail: only documents that were read are known. Sample the collection if
// fields missing from the first page turn out to matter.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Fields(BTreeMap<String, &'static str>);

/// Documents keyed by value would fill the list with names of no use.
const MOST_FIELDS: usize = 1000;
const LONGEST_PATH: usize = 200;

impl Fields {
    pub fn learn(&mut self, document: &Document) {
        self.learn_below("", document);
    }

    /// Those of inner fields have the way to them, as in `address.city`.
    pub fn names(&self) -> Vec<String> {
        self.0.keys().cloned().collect()
    }

    fn learn_below(&mut self, parent: &str, document: &Document) {
        for (name, value) in document {
            if self.0.len() >= MOST_FIELDS {
                return;
            }
            if parent.len() + name.len() > LONGEST_PATH {
                continue;
            }
            let path = format!("{parent}{name}");
            let below = format!("{path}.");
            let known = self.0.entry(path).or_insert("Null");
            if *known == "Null" {
                *known = kind(value);
            }
            match value {
                Bson::Document(inner) => self.learn_below(&below, inner),
                Bson::Array(items) => {
                    for inner in items.iter().take(10).filter_map(Bson::as_document) {
                        self.learn_below(&below, inner);
                    }
                }
                _ => {}
            }
        }
    }
}

#[derive(Debug, Default, PartialEq)]
pub struct Found {
    /// How many bytes before the cursor an item takes the place of.
    pub replaces: usize,
    pub items: Vec<Item>,
}

#[derive(Debug, PartialEq)]
pub struct Item {
    pub label: String,
    /// A snippet: `$1` is where typing goes on, and `\$` a dollar sign.
    pub insert: String,
    /// The type of a field.
    pub detail: &'static str,
}

/// Operators for one field, and what to write as their value.
const OPERATORS: [(&str, &str); 15] = [
    ("$eq", ""),
    ("$ne", ""),
    ("$gt", ""),
    ("$gte", ""),
    ("$lt", ""),
    ("$lte", ""),
    ("$in", "[$1]"),
    ("$nin", "[$1]"),
    ("$exists", "${1:true}"),
    ("$regex", "\"$1\""),
    ("$type", "\"$1\""),
    ("$elemMatch", "{ $1 }"),
    ("$size", ""),
    ("$all", "[$1]"),
    ("$mod", "[$1]"),
];
const NOT: (&str, &str) = ("$not", "{ $1 }");
const LOGIC: [(&str, &str); 3] = [("$and", "[{ $1 }]"), ("$or", "[{ $1 }]"), ("$nor", "[{ $1 }]")];

const UPDATES: [&str; 13] = [
    "$set",
    "$unset",
    "$inc",
    "$push",
    "$pull",
    "$addToSet",
    "$rename",
    "$mul",
    "$min",
    "$max",
    "$pop",
    "$currentDate",
    "$setOnInsert",
];

/// Ways to write a value, with the type of field each is for.
const VALUES: [(&str, &str, &str); 11] = [
    ("ObjectId", "ObjectId(\"$1\")", "ObjectId"),
    ("ISODate", "ISODate(\"$1\")", "Date"),
    ("NumberInt", "NumberInt($1)", "Int32"),
    ("NumberLong", "NumberLong(\"$1\")", "Int64"),
    ("NumberDecimal", "NumberDecimal(\"$1\")", "Decimal128"),
    ("UUID", "UUID(\"$1\")", "Binary"),
    ("BinData", "BinData(0, \"$1\")", "Binary"),
    ("Timestamp", "Timestamp($1)", "Timestamp"),
    ("true", "true", "Boolean"),
    ("false", "false", "Boolean"),
    ("null", "null", "Null"),
];

/// What can take the place of the word being typed at the end of `before`.
pub fn suggest(place: Place, before: &str, after: &str, fields: &Fields) -> Found {
    let is_word = |c: char| c.is_alphanumeric() || matches!(c, '_' | '$');
    match read(before) {
        Some(spot) if !spot.word.is_empty() && !after.starts_with(is_word) => {
            let mut items = spot.items(place, after, fields);
            // Taking it would change nothing, and Enter should run the query.
            if items.iter().any(|item| item.insert == escape(spot.word)) {
                items.clear();
            }
            Found { replaces: spot.word.len(), items }
        }
        _ => Found::default(),
    }
}

/// Where the text stops.
struct Spot<'a> {
    word: &'a str,
    /// The quote the word is in.
    quote: Option<char>,
    /// Whether a value goes here, not a name.
    value: bool,
    /// The names above, without operators, and the field a value is for.
    path: String,
    /// Whether this is somewhere in an operator.
    operated: bool,
    /// How many objects this is in below the outermost one.
    nested: bool,
}

#[derive(Default)]
struct Open<'a> {
    bracket: char,
    name: &'a str,
    /// Past the colon.
    value: bool,
}

/// Reads up to the word at the end, or gives up where nothing can be offered.
fn read(text: &str) -> Option<Spot<'_>> {
    // The outermost braces may be left out.
    let mut open = vec![Open { bracket: '{', ..Default::default() }];
    let mut last = "";
    let mut at = 0;
    let mut word = ("", None);
    let mut braces = false;
    while let Some(c) = text[at..].chars().next() {
        let rest = &text[at..];
        let top = open.last_mut()?;
        let mut len = c.len_utf8();
        match c {
            '"' | '\'' => match closing(rest, c) {
                Some(end) => {
                    last = &rest[1..end];
                    len = end + 1;
                }
                None => {
                    word = (&rest[1..], Some(c));
                    len = rest.len();
                }
            },
            '/' if rest.starts_with("//") => len = rest.find('\n')?,
            '/' if rest.starts_with("/*") => len = rest.find("*/")? + 2,
            '/' => len = closing(rest, c)? + 1,
            ':' => {
                top.name = last;
                top.value = true;
            }
            ',' if top.bracket == '{' => top.value = false,
            '{' | '[' | '(' => {
                if open.len() == 1 && !open[0].value {
                    braces = true;
                }
                open.push(Open { bracket: c, ..Default::default() });
            }
            '}' | ']' | ')' => {
                open.pop();
                if braces && open.len() == 1 {
                    return None;
                }
            }
            _ if is_name(c) => {
                len = rest.find(|c| !is_name(c)).unwrap_or(rest.len());
                last = &rest[..len];
                if at + len == text.len() {
                    word = (last, None);
                }
            }
            _ => {}
        }
        at += len;
    }
    let top = open.last()?;
    if top.bracket == '(' {
        return None;
    }
    let operated = open.iter().any(|open| open.name.starts_with('$'));
    let names = open.iter().filter(|open| open.bracket == '{' && open.value).map(|open| open.name);
    Some(Spot {
        word: word.0,
        quote: word.1,
        value: top.bracket == '[' || top.value,
        path: names.filter(|name| !name.starts_with('$')).collect::<Vec<_>>().join("."),
        operated,
        nested: open.len() > 1 + usize::from(braces),
    })
}

fn is_name(c: char) -> bool {
    c.is_alphanumeric() || matches!(c, '_' | '$' | '.')
}

/// Where the text that starts with `quote` ends.
fn closing(text: &str, quote: char) -> Option<usize> {
    let mut escaped = false;
    text.char_indices().skip(1).find_map(|(ix, c)| {
        let closes = c == quote && !escaped;
        escaped = c == '\\' && !escaped;
        closes.then_some(ix)
    })
}

impl Spot<'_> {
    fn items(&self, place: Place, after: &str, fields: &Fields) -> Vec<Item> {
        let choice = matches!(place, Place::Sort | Place::Shown);
        if self.value {
            if choice || self.quote.is_some() {
                return Vec::new();
            }
            return self.values(place, fields);
        }
        if choice && self.nested {
            return Vec::new();
        }
        // The rest of a line that already goes on needs only the name.
        let closed = self.quote.is_some_and(|quote| after.starts_with(quote));
        let goes_on = closed || after.trim_start().starts_with(':');
        let end = |value: &str| if goes_on { String::new() } else { format!(": {value}") };
        let written = |name: &str| match self.quote {
            // Someone else wrote the name, and it must not end the text.
            Some(quote) => {
                let name = quoted(name);
                let name = name[1..name.len() - 1].replace('\'', "\\'");
                escape(&if closed { name } else { format!("{name}{quote}") })
            }
            None => escape(&name_text(name)),
        };

        if place == Place::Update && !self.operated {
            let updates = UPDATES.iter().filter(|name| self.begins(name));
            let updates = updates.map(|name| Item {
                label: name.to_string(),
                insert: written(name) + &end("{ $1 }"),
                detail: "",
            });
            return updates.collect();
        }
        let parent = if self.path.is_empty() { String::new() } else { format!("{}.", self.path) };
        let below = fields.0.range(parent.clone()..).take_while(|(path, _)| path.starts_with(&parent));
        let mut items: Vec<Item> = below
            .map(|(path, kind)| (&path[parent.len()..], *kind))
            .filter(|(name, _)| self.begins(name) && (place != Place::Document || !name.contains('.')))
            .map(|(name, detail)| Item {
                label: name.into(),
                insert: written(name) + &end(if choice { "${1:1}" } else { "" }),
                detail,
            })
            .collect();
        if place == Place::Filter {
            let operators = if self.path.is_empty() { &LOGIC[..] } else { &OPERATORS[..] };
            let not = (!self.path.is_empty()).then_some(&NOT);
            items.extend(operators.iter().chain(not).filter(|(name, _)| self.begins(name)).map(|(name, value)| Item {
                label: name.to_string(),
                insert: written(name) + &end(value),
                detail: "",
            }));
        }
        items
    }

    fn values(&self, place: Place, fields: &Fields) -> Vec<Item> {
        let field = fields.0.get(&self.path).copied().unwrap_or_default();
        let mut values: Vec<_> = VALUES.iter().filter(|(name, ..)| self.begins(name)).collect();
        values.sort_by_key(|(_, _, kind)| *kind != field);
        let values = values.into_iter().map(|(name, insert, _)| (*name, insert.to_string()));
        let operators = OPERATORS.iter().chain([&NOT]).filter(|(name, _)| place == Place::Filter && self.begins(name));
        let operators = operators.map(|(name, value)| {
            let value = if value.is_empty() { "$1" } else { value };
            (*name, format!("{{ {}: {value} }}", escape(name)))
        });
        values.chain(operators).map(|(name, insert)| Item { label: name.into(), insert, detail: "" }).collect()
    }

    fn begins(&self, name: &str) -> bool {
        name.to_lowercase().starts_with(&self.word.to_lowercase())
    }
}

fn escape(text: &str) -> String {
    text.replace('\\', "\\\\").replace('$', "\\$").replace('}', "\\}")
}

/// The filter with ids in place of text that is compared with an ObjectId and
/// looks like one, since as text it can match nothing. Nothing if there is none.
pub fn ids_in_filter(text: &str, fields: &Fields) -> Option<String> {
    let typed = parse(text).ok()?;
    let filter = with_ids(&typed, "", fields);
    let meant = one_line(&filter);
    if meant == one_line(&typed) {
        return None;
    }
    // Keeps the way it was typed, unless the same text is also meant as text.
    let mut kept = String::new();
    let mut rest = text;
    while let Some(at) = rest.find(['"', '\'']) {
        let quote = if rest[at..].starts_with('"') { '"' } else { '\'' };
        let Some(end) = closing(&rest[at..], quote).map(|end| at + end) else { break };
        let id = &rest[at + 1..end];
        let is_id = as_id(id).is_some() && !rest[..at].trim_end().ends_with("ObjectId(");
        kept += &rest[..at];
        kept += &if is_id { format!("ObjectId(\"{id}\")") } else { rest[at..=end].to_string() };
        rest = &rest[end + 1..];
    }
    kept += rest;
    let same = parse(&kept).is_ok_and(|kept| one_line(&kept) == meant);
    Some(if same { kept } else { meant })
}

fn as_id(text: &str) -> Option<ObjectId> {
    ObjectId::parse_str(text).ok()
}

fn with_ids(filter: &Document, path: &str, fields: &Fields) -> Document {
    let convert = |value: &Bson, path: &str| match value {
        Bson::String(text) if fields.0.get(path) == Some(&"ObjectId") => as_id(text).map(Bson::ObjectId),
        _ => None,
    };
    let each = |values: &[Bson], change: &dyn Fn(&Bson) -> Option<Bson>| {
        Bson::Array(values.iter().map(|value| change(value).unwrap_or_else(|| value.clone())).collect())
    };
    let mut out = Document::new();
    for (name, value) in filter {
        let below = |path: &str| value.as_document().map(|inner| with_ids(inner, path, fields).into());
        let changed = match (name.as_str(), value) {
            ("$and" | "$or" | "$nor", Bson::Array(all)) => {
                Some(each(all, &|one| one.as_document().map(|one| with_ids(one, path, fields).into())))
            }
            ("$in" | "$nin", Bson::Array(all)) => Some(each(all, &|one| convert(one, path))),
            ("$eq" | "$ne" | "$gt" | "$gte" | "$lt" | "$lte", _) => convert(value, path),
            ("$not" | "$elemMatch", _) => below(path),
            (name, _) if name.starts_with('$') => None,
            (name, _) => {
                let path = if path.is_empty() { name.to_string() } else { format!("{path}.{name}") };
                below(&path).or_else(|| convert(value, &path))
            }
        };
        out.insert(name, changed.unwrap_or_else(|| value.clone()));
    }
    out
}
