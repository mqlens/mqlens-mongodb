//! Data-generation template engine: a small JSON DSL ("$name", "$email",
//! `{"$int": {...}}`, …) parsed into a validated AST and then rendered into
//! real BSON documents under a caller-supplied seeded RNG, so runs are
//! reproducible (golden tests, "same seed → same data").
//!
//! See `docs/superpowers/specs/2026-07-19-data-generation-design.md` for the
//! DSL table — that table is the contract this module implements.
//!
//! Determinism note: ObjectId/UUID values are NOT built via
//! `bson::oid::ObjectId::new()` / `bson::Uuid::new()` — those draw from
//! system time / the OS RNG and would make the same seed produce different
//! ids on every run. Instead we draw the raw bytes from our own `StdRng` and
//! construct the BSON value from bytes (`ObjectId::from_bytes`,
//! `bson::Uuid::from_bytes`), keeping everything downstream of one seed.

use crate::connect::Connection;
use crate::edit::WRITE;
use crate::files::Progress;
use crate::import::{add, Done, Existing, BATCH, BATCH_BYTES};
use crate::schema::{SchemaReport, TypeCount};
use mongodb::bson::{self, Bson, Document, RawDocumentBuf};
use rand::rngs::StdRng;
use rand::{Rng, RngExt, SeedableRng};
use serde_json::{json, Map, Value};
use std::ops::Range;

/// One generator/literal node in a parsed template.
#[derive(Debug, Clone, PartialEq)]
pub enum Spec {
    Name,
    FirstName,
    LastName,
    Email,
    Company,
    ObjectId,
    Uuid,
    Bool,
    /// `#` stands for a digit and `?` for a capital letter.
    Pattern(String),
    Int {
        min: i64,
        max: i64,
    },
    Float {
        min: f64,
        max: f64,
        decimals: u8,
    },
    Date(DateSpec),
    Lorem {
        words: u32,
    },
    /// Uniform choice among literal (unvalidated-as-BSON-at-parse-time is
    /// false — each element is checked in `parse_pick`) values.
    Pick(Vec<Value>),
    Array {
        of: Box<Spec>,
        min: u32,
        max: u32,
    },
    /// A literal value copied verbatim (Extended JSON allowed), including
    /// real strings that happen to start with `$` (via `{"$literal": "..."}`).
    Literal(Value),
    Object(Vec<(String, Spec)>),
}

/// The two `$date` forms from the DSL table.
#[derive(Debug, Clone, PartialEq)]
pub enum DateSpec {
    PastDays(u32),
    /// Pre-parsed at `parse_template` time (fail fast on bad ISO strings
    /// rather than at every `generate_doc` call).
    Range {
        from: bson::DateTime,
        to: bson::DateTime,
    },
}

/// A validated template: an ordered list of top-level field specs. The DSL
/// requires the template root to be a JSON object (a document shape), so
/// this is deliberately not just `Spec` — `generate_doc` can build a
/// `bson::Document` from it without a runtime variant check.
#[derive(Debug, Clone, PartialEq)]
pub struct Template(Vec<(String, Spec)>);

/// Parse and validate a JSON template string into a `Template`.
///
/// Errors carry the JSON path of the offending node, e.g.
/// `"users[0].email: unknown generator $emial"` — `[N]` for `$array`'s `of`
/// (always index 0, since `of` describes one representative element, not an
/// actual generated index) and `.field` for object nesting.
pub fn parse_template(json: &str) -> Result<Template, String> {
    let value: Value = serde_json::from_str(json).map_err(|e| format!("invalid JSON: {e}"))?;
    if !value.is_object() {
        return Err("template root must be a JSON object".to_string());
    }
    match parse_spec("", value)? {
        Spec::Object(fields) => Ok(Template(fields)),
        // Reachable when the top-level object is itself a single-key `$…`
        // wrapper (e.g. `{"$literal": {...}}`) — the DSL only allows that
        // shape for leaf values, not the document root.
        _ => Err("template root must be a JSON object".to_string()),
    }
}

fn join_field(base: &str, field: &str) -> String {
    if base.is_empty() {
        field.to_string()
    } else {
        format!("{base}.{field}")
    }
}

/// Bare `"$…"` string generators (no options object).
fn string_generator(s: &str) -> Option<Spec> {
    match s {
        "$name" => Some(Spec::Name),
        "$firstName" => Some(Spec::FirstName),
        "$lastName" => Some(Spec::LastName),
        "$email" => Some(Spec::Email),
        "$company" => Some(Spec::Company),
        "$objectId" => Some(Spec::ObjectId),
        "$uuid" => Some(Spec::Uuid),
        "$bool" => Some(Spec::Bool),
        _ => None,
    }
}

fn parse_spec(path: &str, value: Value) -> Result<Spec, String> {
    match value {
        Value::String(s) => {
            if let Some(spec) = string_generator(&s) {
                Ok(spec)
            } else if s.starts_with('$') {
                Err(format!("{path}: unknown generator {s}"))
            } else {
                Ok(Spec::Literal(Value::String(s)))
            }
        }
        Value::Object(map) => {
            let dollar_count = map.keys().filter(|k| k.starts_with('$')).count();
            if dollar_count == 0 {
                let mut fields = Vec::with_capacity(map.len());
                for (k, v) in map {
                    let child_path = join_field(path, &k);
                    let spec = parse_spec(&child_path, v)?;
                    fields.push((k, spec));
                }
                Ok(Spec::Object(fields))
            } else if map.len() == 1 {
                let (key, inner) = map.into_iter().next().expect("len == 1");
                match key.as_str() {
                    "$int" => parse_int(path, inner),
                    "$float" => parse_float(path, inner),
                    "$date" => parse_date(path, inner),
                    "$lorem" => parse_lorem(path, inner),
                    "$pick" => parse_pick(path, inner),
                    "$array" => parse_array(path, inner),
                    "$pattern" => match inner {
                        Value::String(pattern) => Ok(Spec::Pattern(pattern)),
                        _ => Err(format!("{path}: $pattern requires text")),
                    },
                    "$literal" => Ok(Spec::Literal(inner)),
                    other => Err(format!("{path}: unknown generator {other}")),
                }
            } else {
                // Multiple keys, at least one `$`-prefixed: never a valid
                // literal object (bare literal objects have zero `$` keys)
                // and never a valid wrapper (wrappers are single-key) — a
                // typo'd/ambiguous generator, so error rather than guess.
                let bad = map.keys().find(|k| k.starts_with('$')).cloned().expect("dollar_count > 0");
                Err(format!("{path}: unknown generator {bad}"))
            }
        }
        other => Ok(Spec::Literal(other)),
    }
}

fn expect_object<'a>(path: &str, name: &str, value: &'a Value) -> Result<&'a serde_json::Map<String, Value>, String> {
    value.as_object().ok_or_else(|| format!("{path}: {name} requires an object"))
}

fn parse_int(path: &str, inner: Value) -> Result<Spec, String> {
    let obj = expect_object(path, "$int", &inner)?;
    let min = match obj.get("min") {
        Some(v) => v.as_i64().ok_or_else(|| format!("{path}: $int min must be an integer"))?,
        None => 0,
    };
    let max = match obj.get("max") {
        Some(v) => v.as_i64().ok_or_else(|| format!("{path}: $int max must be an integer"))?,
        None => 1000,
    };
    if min > max {
        return Err(format!("{path}: $int min must be <= max"));
    }
    Ok(Spec::Int { min, max })
}

fn parse_float(path: &str, inner: Value) -> Result<Spec, String> {
    let obj = expect_object(path, "$float", &inner)?;
    let min = obj.get("min").and_then(Value::as_f64).ok_or_else(|| format!("{path}: $float requires a numeric min"))?;
    let max = obj.get("max").and_then(Value::as_f64).ok_or_else(|| format!("{path}: $float requires a numeric max"))?;
    let decimals = match obj.get("decimals") {
        Some(v) => v.as_u64().ok_or_else(|| format!("{path}: $float decimals must be a non-negative integer"))?,
        None => 2,
    };
    if min > max {
        return Err(format!("{path}: $float min must be <= max"));
    }
    if decimals > 10 {
        return Err(format!("{path}: $float decimals must be <= 10"));
    }
    Ok(Spec::Float { min, max, decimals: decimals as u8 })
}

fn parse_date(path: &str, inner: Value) -> Result<Spec, String> {
    let obj = expect_object(path, "$date", &inner)?;
    if let Some(pd) = obj.get("past_days") {
        let days = pd.as_u64().ok_or_else(|| format!("{path}: $date past_days must be a non-negative integer"))?;
        let days: u32 = days.try_into().map_err(|_| format!("{path}: $date past_days out of range"))?;
        return Ok(Spec::Date(DateSpec::PastDays(days)));
    }
    if let (Some(from), Some(to)) = (obj.get("from"), obj.get("to")) {
        let from_s = from.as_str().ok_or_else(|| format!("{path}: $date from must be an ISO date string"))?;
        let to_s = to.as_str().ok_or_else(|| format!("{path}: $date to must be an ISO date string"))?;
        let from_dt = bson::DateTime::parse_rfc3339_str(from_s).map_err(|e| format!("{path}: $date from: {e}"))?;
        let to_dt = bson::DateTime::parse_rfc3339_str(to_s).map_err(|e| format!("{path}: $date to: {e}"))?;
        if from_dt > to_dt {
            return Err(format!("{path}: $date from must be <= to"));
        }
        return Ok(Spec::Date(DateSpec::Range { from: from_dt, to: to_dt }));
    }
    Err(format!("{path}: $date requires past_days or from/to"))
}

fn parse_lorem(path: &str, inner: Value) -> Result<Spec, String> {
    let obj = expect_object(path, "$lorem", &inner)?;
    let words = obj.get("words").and_then(Value::as_u64).ok_or_else(|| format!("{path}: $lorem requires words"))?;
    let words: u32 = words.try_into().map_err(|_| format!("{path}: $lorem words out of range"))?;
    Ok(Spec::Lorem { words })
}

fn parse_pick(path: &str, inner: Value) -> Result<Spec, String> {
    let arr = match inner {
        Value::Array(a) => a,
        _ => return Err(format!("{path}: $pick requires a non-empty array")),
    };
    if arr.is_empty() {
        return Err(format!("{path}: $pick requires a non-empty array"));
    }
    for v in &arr {
        Bson::try_from(v.clone()).map_err(|e| format!("{path}: $pick invalid value: {e}"))?;
    }
    Ok(Spec::Pick(arr))
}

fn parse_array(path: &str, inner: Value) -> Result<Spec, String> {
    let obj = expect_object(path, "$array", &inner)?;
    let of_value = obj.get("of").cloned().ok_or_else(|| format!("{path}: $array requires of"))?;
    let of_path = format!("{path}[0]");
    let of_spec = parse_spec(&of_path, of_value)?;
    let min = obj.get("min").and_then(Value::as_u64).ok_or_else(|| format!("{path}: $array requires min"))?;
    let max = obj.get("max").and_then(Value::as_u64).ok_or_else(|| format!("{path}: $array requires max"))?;
    if min > max {
        return Err(format!("{path}: $array min must be <= max"));
    }
    let min: u32 = min.try_into().map_err(|_| format!("{path}: $array min out of range"))?;
    let max: u32 = max.try_into().map_err(|_| format!("{path}: $array max out of range"))?;
    Ok(Spec::Array { of: Box::new(of_spec), min, max })
}

/// Generate one document from a validated template.
///
/// `now` is injected (rather than read via `bson::DateTime::now()` inside)
/// so `$date { past_days }` is reproducible under a fixed seed — the whole
/// point of the golden/determinism tests.
pub fn generate_doc(t: &Template, rng: &mut StdRng, now: bson::DateTime) -> Document {
    let mut doc = Document::new();
    for (k, spec) in &t.0 {
        doc.insert(k.clone(), generate_value(spec, rng, now));
    }
    doc
}

fn random_bytes<const N: usize>(rng: &mut StdRng) -> [u8; N] {
    let mut bytes = [0u8; N];
    // `fill_bytes` (from `Rng`) takes a plain `&mut [u8]` slice — unlike
    // `RngExt::fill`, it has no `Fill` trait bound, so it works for a
    // const-generic `N` without a per-size impl.
    rng.fill_bytes(&mut bytes);
    bytes
}

fn generate_value(spec: &Spec, rng: &mut StdRng, now: bson::DateTime) -> Bson {
    use fake::Fake;

    match spec {
        Spec::Name => Bson::String(fake::faker::name::en::Name().fake_with_rng::<String, _>(rng)),
        Spec::FirstName => Bson::String(fake::faker::name::en::FirstName().fake_with_rng::<String, _>(rng)),
        Spec::LastName => Bson::String(fake::faker::name::en::LastName().fake_with_rng::<String, _>(rng)),
        Spec::Email => Bson::String(fake::faker::internet::en::SafeEmail().fake_with_rng::<String, _>(rng)),
        Spec::Company => Bson::String(fake::faker::company::en::CompanyName().fake_with_rng::<String, _>(rng)),
        Spec::Pattern(pattern) => {
            let fill = |c| match c {
                '#' => rng.random_range('0'..='9'),
                '?' => rng.random_range('A'..='Z'),
                c => c,
            };
            Bson::String(pattern.chars().map(fill).collect())
        }
        Spec::ObjectId => {
            let bytes: [u8; 12] = random_bytes(rng);
            Bson::ObjectId(bson::oid::ObjectId::from_bytes(bytes))
        }
        Spec::Uuid => {
            let mut bytes: [u8; 16] = random_bytes(rng);
            // RFC 4122 v4: version nibble = 4, variant bits = 10xxxxxx.
            bytes[6] = (bytes[6] & 0x0f) | 0x40;
            bytes[8] = (bytes[8] & 0x3f) | 0x80;
            Bson::String(bson::Uuid::from_bytes(bytes).to_string())
        }
        Spec::Bool => Bson::Boolean(rng.random()),
        Spec::Int { min, max } => Bson::Int64(rng.random_range(*min..=*max)),
        Spec::Float { min, max, decimals } => {
            let raw: f64 = rng.random_range(*min..=*max);
            let factor = 10f64.powi(*decimals as i32);
            Bson::Double((raw * factor).round() / factor)
        }
        Spec::Date(date_spec) => {
            let millis = match date_spec {
                DateSpec::PastDays(days) => {
                    let span_ms = (*days as i64).saturating_mul(86_400_000);
                    let offset_ms = if span_ms == 0 { 0 } else { rng.random_range(0..=span_ms) };
                    now.timestamp_millis() - offset_ms
                }
                DateSpec::Range { from, to } => rng.random_range(from.timestamp_millis()..=to.timestamp_millis()),
            };
            Bson::DateTime(bson::DateTime::from_millis(millis))
        }
        Spec::Lorem { words } => {
            let n = *words as usize;
            let words: Vec<String> = fake::faker::lorem::en::Words(n..(n + 1)).fake_with_rng(rng);
            Bson::String(words.join(" "))
        }
        Spec::Pick(values) => {
            let idx = rng.random_range(0..values.len());
            // Validated convertible in `parse_pick`; a fresh `try_from` here
            // (rather than caching pre-converted Bson) keeps `Spec` cheap to
            // clone/compare and the DSL's "literal" surface (serde_json
            // `Value`) uniform between `Pick` and `Literal`.
            Bson::try_from(values[idx].clone()).unwrap_or(Bson::Null)
        }
        Spec::Array { of, min, max } => {
            let len = rng.random_range(*min..=*max) as usize;
            let items = (0..len).map(|_| generate_value(of, rng, now)).collect();
            Bson::Array(items)
        }
        Spec::Literal(value) => Bson::try_from(value.clone()).unwrap_or(Bson::Null),
        Spec::Object(fields) => {
            let mut doc = Document::new();
            for (k, spec) in fields {
                doc.insert(k.clone(), generate_value(spec, rng, now));
            }
            Bson::Document(doc)
        }
    }
}

/// What fills a field, as chosen from a list.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    Name,
    FirstName,
    LastName,
    Email,
    Company,
    Words,
    Pattern,
    Pick,
    Int,
    Float,
    Bool,
    Date,
    ObjectId,
    Uuid,
    Literal,
    Object,
    Array,
}

/// One field of a template, to be edited in a list of them.
#[derive(Clone, Debug, PartialEq)]
pub struct Row {
    /// How many fields it is inside of. Those of an object or a list follow it.
    pub depth: usize,
    /// Empty for the values of a list that have no fields themselves.
    pub name: String,
    pub kind: Kind,
    /// The rest, as people write it: `0 to 1000`.
    pub options: String,
}

/// The fields of `template`, unless it is not valid or a list of fields cannot
/// say all of it.
pub fn rows_of(template: &str) -> Option<Vec<Row>> {
    let Template(fields) = parse_template(template).ok()?;
    let mut rows = Vec::new();
    add_rows(&fields, 0, &mut rows).then_some(rows)
}

fn add_rows(fields: &[(String, Spec)], depth: usize, rows: &mut Vec<Row>) -> bool {
    fields.iter().all(|(name, spec)| !name.is_empty() && add_row(name, spec, depth, rows))
}

fn add_row(name: &str, spec: &Spec, depth: usize, rows: &mut Vec<Row>) -> bool {
    let count = |count: u32, unit: &str| format!("{count} {unit}{}", if count == 1 { "" } else { "s" });
    let day = |at: &bson::DateTime| {
        let at = at.try_to_rfc3339_string().unwrap_or_default();
        at.strip_suffix("T00:00:00Z").unwrap_or(&at).to_string()
    };
    let (kind, options) = match spec {
        Spec::Name => (Kind::Name, String::new()),
        Spec::FirstName => (Kind::FirstName, String::new()),
        Spec::LastName => (Kind::LastName, String::new()),
        Spec::Email => (Kind::Email, String::new()),
        Spec::Company => (Kind::Company, String::new()),
        Spec::ObjectId => (Kind::ObjectId, String::new()),
        Spec::Uuid => (Kind::Uuid, String::new()),
        Spec::Bool => (Kind::Bool, String::new()),
        Spec::Object(_) => (Kind::Object, String::new()),
        Spec::Pattern(pattern) => (Kind::Pattern, pattern.clone()),
        Spec::Int { min, max } => (Kind::Int, format!("{min} to {max}")),
        Spec::Float { min, max, decimals } => {
            let places = count((*decimals).into(), "place");
            (Kind::Float, format!("{min} to {max}, {places}"))
        }
        Spec::Date(DateSpec::PastDays(days)) => (Kind::Date, format!("past {}", count(*days, "day"))),
        Spec::Date(DateSpec::Range { from, to }) => (Kind::Date, format!("{} to {}", day(from), day(to))),
        Spec::Lorem { words } => (Kind::Words, count(*words, "word")),
        Spec::Pick(values) => {
            if values.iter().any(|value| value.is_object() || value.is_array()) {
                return false;
            }
            let values: Vec<_> = values.iter().map(|value| write_value(value, &[',', '"'])).collect();
            (Kind::Pick, values.join(", "))
        }
        Spec::Literal(value) => (Kind::Literal, write_value(value, &[])),
        Spec::Array { min, max, .. } if min == max => (Kind::Array, count(*max, "value")),
        Spec::Array { min, max, .. } => (Kind::Array, format!("{min} to {}", count(*max, "value"))),
    };
    rows.push(Row { depth, name: name.into(), kind, options });
    match spec {
        Spec::Object(fields) => add_rows(fields, depth + 1, rows),
        Spec::Array { of, .. } => match &**of {
            Spec::Object(fields) if !fields.is_empty() => add_rows(fields, depth + 1, rows),
            of => add_row("", of, depth + 1, rows),
        },
        _ => true,
    }
}

/// As JSON, or without the quotes if it is still read as the same text.
fn write_value(value: &Value, except: &[char]) -> String {
    match value.as_str() {
        Some(text) if !text.contains(except) && !text.is_empty() && read_value(text) == *value => text.into(),
        _ => value.to_string(),
    }
}

fn read_value(text: &str) -> Value {
    serde_json::from_str(text).unwrap_or_else(|_| text.trim().into())
}

/// The template that `rows` make, or which row is wrong and why.
pub fn template_of(rows: &[Row]) -> Result<String, (usize, String)> {
    let fields = read_fields(rows, 0..rows.len())?;
    serde_json::to_string_pretty(&fields).map_err(|error| (0, error.to_string()))
}

fn read_fields(rows: &[Row], within: Range<usize>) -> Result<Map<String, Value>, (usize, String)> {
    let mut fields = Map::new();
    let mut at = within.start;
    while at < within.end {
        let row = &rows[at];
        let name = row.name.trim();
        let wrong = match name {
            "" => "This field needs a name.",
            _ if name.starts_with('$') => "A name cannot start with $ here.",
            _ if fields.contains_key(name) => "Another field here has this name.",
            _ => "",
        };
        if !wrong.is_empty() {
            return Err((at, wrong.into()));
        }
        let end = end_of(rows, at);
        fields.insert(name.into(), read_row(rows, at..end)?);
        at = end;
    }
    Ok(fields)
}

/// Where the row at `at` ends, with all that is inside of it.
pub fn end_of(rows: &[Row], at: usize) -> usize {
    let inside = rows[at + 1..].iter().take_while(|row| row.depth > rows[at].depth);
    at + 1 + inside.count()
}

/// The value of the first row, which has the others inside.
fn read_row(rows: &[Row], within: Range<usize>) -> Result<Value, (usize, String)> {
    let at = within.start;
    let inside = at + 1..within.end;
    let Row { kind, options, .. } = &rows[at];
    if *kind == Kind::Object {
        return Ok(read_fields(rows, inside)?.into());
    }
    let mut value = read_options(*kind, options.trim()).map_err(|why| (at, why))?;
    if *kind == Kind::Array {
        if inside.is_empty() {
            return Err((at, "Add a field for what is in the list.".into()));
        }
        let alone = rows[inside.start].name.trim().is_empty() && end_of(rows, inside.start) == inside.end;
        value["$array"]["of"] = match alone {
            true => read_row(rows, inside)?,
            false => read_fields(rows, inside)?.into(),
        };
    }
    Ok(value)
}

fn read_options(kind: Kind, typed: &str) -> Result<Value, String> {
    let lower = typed.to_ascii_lowercase();
    // `6 words`, or only the number.
    let count = |text: &str, unit: &str| {
        let text = text.strip_suffix('s').unwrap_or(text);
        text.strip_suffix(unit).unwrap_or(text).trim().parse::<u32>().ok()
    };
    // `1 to 6`, or twice the same.
    let ends = |text: &str| {
        let middle = text.to_ascii_lowercase().find(" to ");
        let (from, to) = middle.map_or((text, text), |at| (&text[..at], &text[at + 4..]));
        (from.trim().to_string(), to.trim().to_string())
    };
    let in_order = |ordered: bool| match ordered {
        true => Ok(()),
        false => Err("The smaller one goes first.".to_string()),
    };
    Ok(match kind {
        Kind::Name => "$name".into(),
        Kind::FirstName => "$firstName".into(),
        Kind::LastName => "$lastName".into(),
        Kind::Email => "$email".into(),
        Kind::Company => "$company".into(),
        Kind::ObjectId => "$objectId".into(),
        Kind::Uuid => "$uuid".into(),
        Kind::Bool => "$bool".into(),
        Kind::Object => json!({}),
        Kind::Words => {
            let words = count(&lower, "word").ok_or("Write how many words, as in 2 words.")?;
            json!({ "$lorem": { "words": words } })
        }
        Kind::Pattern if typed.is_empty() => {
            return Err("Write a pattern, where # is a digit and ? a letter, as in ORD-####.".into());
        }
        Kind::Pattern => json!({ "$pattern": typed }),
        Kind::Int => {
            let (min, max) = ends(typed);
            let (Ok(min), Ok(max)) = (min.parse::<i64>(), max.parse::<i64>()) else {
                return Err("Write two whole numbers, as in 0 to 1000.".into());
            };
            in_order(min <= max)?;
            json!({ "$int": { "min": min, "max": max } })
        }
        Kind::Float => {
            let (range, places) = lower.split_once(',').unwrap_or((&lower, "2"));
            let (min, max) = ends(range);
            let number = |text: String| text.parse::<f64>().ok().filter(|number| number.is_finite());
            let places = count(places, "place").filter(|places| *places <= 10);
            let (Some(min), Some(max), Some(places)) = (number(min), number(max), places) else {
                return Err(
                    "Write two numbers and how many decimal places, up to 10, as in 0 to 1000, 2 places.".into()
                );
            };
            in_order(min <= max)?;
            let whole = |number: f64| match number.fract() == 0. && number.abs() < 1e15 {
                true => json!(number as i64),
                false => json!(number),
            };
            json!({ "$float": { "min": whole(min), "max": whole(max), "decimals": places } })
        }
        Kind::Date => {
            if let Some(days) = lower.strip_prefix("past ").and_then(|days| count(days, "day")) {
                return Ok(json!({ "$date": { "past_days": days } }));
            }
            let (from, to) = ends(typed);
            let read = |text: String| {
                let text = if text.len() == 10 { format!("{text}T00:00:00Z") } else { text };
                bson::DateTime::parse_rfc3339_str(&text).ok().map(|at| (at, text))
            };
            let (Some((from, first)), Some((to, last))) = (read(from), read(to)) else {
                return Err("Write past 365 days, or two dates, as in 2025-01-01 to 2025-12-31.".into());
            };
            in_order(from <= to)?;
            json!({ "$date": { "from": first, "to": last } })
        }
        Kind::Array => {
            let (min, max) = ends(&lower);
            let (Some(min), Some(max)) = (count(&min, "value"), count(&max, "value")) else {
                return Err("Write how many values, as in 1 to 3 values.".into());
            };
            in_order(min <= max)?;
            json!({ "$array": { "of": null, "min": min, "max": max } })
        }
        Kind::Pick => {
            let (mut values, mut quoted, mut escaped) = (vec![String::new()], false, false);
            for c in typed.chars() {
                if c == ',' && !quoted {
                    values.push(String::new());
                    continue;
                }
                quoted ^= c == '"' && !escaped;
                escaped = c == '\\' && !escaped;
                values.last_mut().expect("starts with one").push(c);
            }
            let values = values.iter().map(|value| value.trim()).filter(|value| !value.is_empty());
            let values: Vec<_> = values.map(read_value).collect();
            if values.is_empty() {
                return Err("Write the values to choose from, as in paid, shipped, pending.".into());
            }
            json!({ "$pick": values })
        }
        Kind::Literal => {
            let value = read_value(typed);
            Bson::try_from(value.clone()).map_err(|error| format!("MongoDB cannot store this: {error}"))?;
            match value.is_object() || value.as_str().is_some_and(|text| text.starts_with('$')) {
                true => json!({ "$literal": value }),
                false => value,
            }
        }
    })
}

/// How many values a document can have.
const MOST_VALUES: u64 = 100_000;

fn most_values(spec: &Spec) -> u64 {
    match spec {
        Spec::Lorem { words } => (*words).into(),
        Spec::Array { of, max, .. } => most_values(of).max(1).saturating_mul((*max).into()),
        Spec::Object(fields) => fields.iter().fold(1, |sum, (_, spec)| sum.saturating_add(most_values(spec))),
        _ => 1,
    }
}

fn reject_huge(Template(fields): &Template) -> Result<(), String> {
    match fields.iter().fold(0, |sum: u64, (_, spec)| sum.saturating_add(most_values(spec))) > MOST_VALUES {
        true => Err("These documents could get too large. Ask for shorter lists or fewer words.".into()),
        false => Ok(()),
    }
}

/// One that nobody has asked for.
pub fn new_seed() -> u64 {
    rand::random()
}

/// The first documents that `generate` writes with the same `seed`.
pub fn samples(template: &Template, seed: u64, count: usize) -> Result<Vec<Document>, String> {
    reject_huge(template)?;
    let (mut rng, now) = (StdRng::seed_from_u64(seed), bson::DateTime::now());
    Ok((0..count).map(|_| generate_doc(template, &mut rng, now)).collect())
}

impl Connection {
    /// Adds `count` new documents, always the same ones for a `seed` but for
    /// dates that count from now. What was added before it fails or is stopped
    /// stays.
    pub async fn generate(
        &self,
        database: &str,
        collection: &str,
        template: &Template,
        count: u64,
        seed: u64,
        progress: Progress<'_>,
    ) -> Result<u64, String> {
        self.may(WRITE)?;
        let to = self.place(database)?;
        reject_huge(template)?;
        let (mut rng, now) = (StdRng::seed_from_u64(seed), bson::DateTime::now());
        let mut done = Done::default();
        while done.added < count {
            let (mut batch, mut bytes) = (Vec::new(), 0);
            let most = (count - done.added).min(BATCH as u64) as usize;
            while batch.len() < most && bytes < BATCH_BYTES {
                let raw = RawDocumentBuf::from_document(&generate_doc(template, &mut rng, now));
                let raw = raw.map_err(|error| error.to_string())?;
                bytes += raw.as_bytes().len();
                batch.push(raw);
                // Others get their turn, and this can be stopped.
                tokio::task::yield_now().await;
            }
            if let Err(error) = add(&to, collection, &batch, Existing::Stop, &mut done).await {
                let before = match done.added {
                    0 => "Nothing was added.".into(),
                    1 => "1 document was added before that.".into(),
                    added => format!("{added} documents were added before that."),
                };
                return Err(format!("{error} {before}"));
            }
            progress(done.added);
        }
        Ok(done.added)
    }
}

// ---------------------------------------------------------------------------
// Schema-seeded inference
// ---------------------------------------------------------------------------

/// Turn a `SchemaReport` into a template `Value` of the same shape
/// `parse_template` accepts. Pure and deterministic (the report's `fields`
/// are already sorted by path — see `infer_schema`).
///
/// Heuristics, in order, per field:
/// 1. `enum_values` present and non-empty → `{"$pick": [...values]}`. Wins
///    over every name-based rule below. `enum_values` are stored as their
///    canonical string form (`infer_schema`'s `enum_scalar`) even for
///    numeric/bool fields, so `enum_pick_values` coerces them back to the
///    field's dominant BSON type (int/long/double/decimal/bool) before
///    building `$pick` — see its doc comment for the coercion/fallback
///    rules. Without this, a `$pick`-seeded int field would silently
///    regenerate string values.
/// 2. Name-based, case-insensitive substring match on the LAST dotted path
///    segment (`a.b.c` → `c`): `email` → `$email`; `first`+`name` →
///    `$firstName`; `last`+`name` → `$lastName`; `name` → `$name`; ends with
///    `_at` or contains `date`/`created`/`updated` → `$date past_days 365`;
///    ends with `id` AND the field's dominant type is `objectId` →
///    `$objectId`. These are deliberately naive substring/suffix checks
///    (e.g. a field literally named "valid" ends with "id" too) — false
///    positives are a cosmetic seeding annoyance, not a correctness bug,
///    since the builder/raw editor always lets a user fix a wrong guess.
/// 3. Dominant-type fallback (highest `count` in `types`; ties keep the
///    alphabetically-first type name, since `infer_schema` populates `types`
///    from a `BTreeMap`): string → `{"$lorem":{"words":2}}`; int/long →
///    `{"$int":{"min":0,"max":1000}}`; double/decimal →
///    `{"$float":{"min":0,"max":1000,"decimals":2}}`; bool → `"$bool"`;
///    date → `$date past_days 365`; objectId → `"$objectId"`; array →
///    `{"$array":{"of":{"$lorem":{"words":2}},"min":1,"max":3}}` (the
///    schema report doesn't descend into array elements, so this is a fixed
///    guess, not shape-aware); anything else (null, regex, binary,
///    timestamp, javascript, symbol, minKey, maxKey, undefined, dbPointer)
///    → the field is omitted entirely (no sensible generator maps to it).
///
/// `object`-typed fields are a deliberate exception to rule ordering: they
/// always recurse via their `parent.child` `FieldStat` entries (built
/// automatically as those child paths are inserted — see `insert_path`)
/// regardless of what their own name looks like. Applying the name-based
/// rules to an object field first (as the plan's literal rule ordering would
/// suggest — e.g. a subdocument named `createdBy`) would silently replace
/// real nested structure with a scalar generator and drop its children; the
/// object recursion note ("the parent's own object entry emits nothing
/// itself") is the actual intent, so the object check short-circuits ahead
/// of the name-based rules here. No such guard is needed for `array`, since
/// the array fallback doesn't use per-element schema anyway.
///
/// `_id` (top-level, or nested under an `_id.` prefix) is always omitted —
/// the server generates it. Field coverage/presence is intentionally
/// ignored: v1 always generates every field on every document (per spec,
/// optional-field probability is out of scope).
pub fn infer_template_from_schema(report: &SchemaReport) -> Value {
    let mut root = Map::new();
    for field in &report.fields {
        if field.path == "_id" || field.path.starts_with("_id.") {
            continue;
        }
        let dominant = dominant_type(&field.types);
        if dominant == Some("object") {
            // Recurse only: children (`field.path`-prefixed FieldStats)
            // build the nested object as their own paths are inserted.
            continue;
        }
        let spec = field
            .enum_values
            .as_ref()
            .filter(|values| !values.is_empty())
            .map(|values| enum_pick_values(values, dominant))
            .or_else(|| name_heuristic(&field.path, dominant))
            .or_else(|| dominant.and_then(type_fallback));
        if let Some(value) = spec {
            insert_path(&mut root, &field.path, value);
        }
    }
    Value::Object(root)
}

/// Build the `{"$pick": [...]}` value for an enum-eligible field, coercing
/// `enum_values`' canonicalized strings (`infer_schema`'s `enum_scalar`
/// stores every scalar — including numbers and bools — as a `String`) back
/// into the field's dominant BSON type first. Without this, an int/bool
/// field's enum would silently regenerate as STRING values on every
/// `$pick` draw, changing the field's type from what the sampled collection
/// actually has — exactly backwards for a "generate more documents like
/// this" feature.
///
/// `int`/`long` parse as `i64` (`Bson::try_from` narrows a JSON integer to
/// `Int32`/`Int64` itself at generation time — see `extjson::de`);
/// `double`/`decimal` parse as `f64`; `bool` parses `"true"`/`"false"`
/// literally (matching `bool`'s `Display`, which is what `enum_scalar`
/// used to produce the string in the first place). Every other dominant
/// type (`string`, and the `None`/anything-else case) leaves values as-is.
///
/// If ANY value fails to parse as the target type, ALL values fall back to
/// plain strings — a `$pick` with some coerced and some string values would
/// still be a *valid* template, but silently mixing types inside one
/// generator is more likely to mean "the sample was mixed/dirty" than
/// "half-coerce and hope"; leaving the whole enum as strings is the safer,
/// simpler behavior (and still round-trips through `parse_template` fine).
fn enum_pick_values(values: &[String], dominant: Option<&str>) -> Value {
    let coerced: Option<Vec<Value>> = match dominant {
        Some("int") | Some("long") => values.iter().map(|v| v.parse::<i64>().ok().map(Value::from)).collect(),
        Some("double") | Some("decimal") => values
            .iter()
            .map(|v| v.parse::<f64>().ok().and_then(serde_json::Number::from_f64).map(Value::Number))
            .collect(),
        Some("bool") => values.iter().map(|v| v.parse::<bool>().ok().map(Value::Bool)).collect(),
        _ => None,
    };
    let items = coerced.unwrap_or_else(|| values.iter().cloned().map(Value::String).collect());
    serde_json::json!({ "$pick": items })
}

/// The type with the highest `count`; ties keep whichever came first in
/// `types` (alphabetically first, per `infer_schema`'s `BTreeMap` iteration
/// order) for deterministic output.
fn dominant_type(types: &[TypeCount]) -> Option<&str> {
    let mut best: Option<&TypeCount> = None;
    for t in types {
        if best.is_none_or(|b| t.count > b.count) {
            best = Some(t);
        }
    }
    best.map(|t| t.type_name.as_str())
}

/// Name-based heuristics on the last dotted path segment. `dominant` gates
/// only the `id`-suffix → `$objectId` rule (an ObjectId-typed field named
/// `userId`/`user_id`); every other rule fires on name alone.
fn name_heuristic(path: &str, dominant: Option<&str>) -> Option<Value> {
    let last = path.rsplit('.').next().unwrap_or(path).to_lowercase();
    if last.contains("email") {
        return Some(Value::String("$email".to_string()));
    }
    if last.contains("first") && last.contains("name") {
        return Some(Value::String("$firstName".to_string()));
    }
    if last.contains("last") && last.contains("name") {
        return Some(Value::String("$lastName".to_string()));
    }
    if last.contains("name") {
        return Some(Value::String("$name".to_string()));
    }
    if last.ends_with("_at") || last.contains("date") || last.contains("created") || last.contains("updated") {
        return Some(serde_json::json!({ "$date": { "past_days": 365 } }));
    }
    if last.ends_with("id") && dominant == Some("objectId") {
        return Some(Value::String("$objectId".to_string()));
    }
    None
}

/// Dominant-type fallback generator for a field with no enum/name match.
/// `"object"` is never passed in — `infer_template_from_schema` short-
/// circuits it before this is called.
fn type_fallback(type_name: &str) -> Option<Value> {
    match type_name {
        "string" => Some(serde_json::json!({ "$lorem": { "words": 2 } })),
        "int" | "long" => Some(serde_json::json!({ "$int": { "min": 0, "max": 1000 } })),
        "double" | "decimal" => Some(serde_json::json!({ "$float": { "min": 0, "max": 1000, "decimals": 2 } })),
        "bool" => Some(Value::String("$bool".to_string())),
        "date" => Some(serde_json::json!({ "$date": { "past_days": 365 } })),
        "objectId" => Some(Value::String("$objectId".to_string())),
        "array" => Some(serde_json::json!({
            "$array": { "of": { "$lorem": { "words": 2 } }, "min": 1, "max": 3 }
        })),
        // null, regex, binary, timestamp, javascript, symbol, minKey,
        // maxKey, undefined, dbPointer: no sensible generator — omit.
        _ => None,
    }
}

/// Insert `value` at a dotted `path` (`"a.b.c"`) into `root`, creating
/// intermediate JSON objects as needed. Parent segments are never inserted
/// directly by `infer_template_from_schema` (object-typed fields are
/// skipped, not given a leaf value), so the only writer of an intermediate
/// node is this function auto-vivifying it on the way to a leaf.
fn insert_path(root: &mut Map<String, Value>, path: &str, value: Value) {
    let segments: Vec<&str> = path.split('.').collect();
    insert_segments(root, &segments, value);
}

fn insert_segments(root: &mut Map<String, Value>, segments: &[&str], value: Value) {
    if segments.len() == 1 {
        root.insert(segments[0].to_string(), value);
        return;
    }
    let entry = root.entry(segments[0].to_string()).or_insert_with(|| Value::Object(Map::new()));
    if !entry.is_object() {
        *entry = Value::Object(Map::new());
    }
    if let Value::Object(sub) = entry {
        insert_segments(sub, &segments[1..], value);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn rng(seed: u64) -> StdRng {
        StdRng::seed_from_u64(seed)
    }

    fn fixed_now() -> bson::DateTime {
        // 2026-07-19T00:00:00Z, a fixed instant so past_days math is
        // reproducible independent of wall-clock time.
        bson::DateTime::parse_rfc3339_str("2026-07-19T00:00:00Z").unwrap()
    }

    // ---- golden ----------------------------------------------------------

    #[test]
    fn golden_kitchen_sink() {
        let template = r#"{
            "name": "$name",
            "firstName": "$firstName",
            "lastName": "$lastName",
            "email": "$email",
            "id": "$objectId",
            "uid": "$uuid",
            "active": "$bool",
            "age": {"$int": {"min": 18, "max": 65}},
            "score": {"$float": {"min": 0, "max": 100, "decimals": 2}},
            "joined": {"$date": {"past_days": 365}},
            "eventAt": {"$date": {"from": "2020-01-01T00:00:00Z", "to": "2020-01-02T00:00:00Z"}},
            "bio": {"$lorem": {"words": 5}},
            "tier": {"$pick": ["free", "pro", "enterprise"]},
            "tags": {"$array": {"of": {"$lorem": {"words": 1}}, "min": 2, "max": 2}},
            "literalWithDollar": {"$literal": "$notAGenerator"},
            "nested": {
                "city": {"$lorem": {"words": 1}},
                "zip": {"$int": {"min": 10000, "max": 99999}}
            },
            "constant": 42,
            "flag": true,
            "nothing": null
        }"#;
        let t = parse_template(template).expect("valid template");
        let mut r = rng(42);
        let doc = generate_doc(&t, &mut r, fixed_now());
        let ejson = Bson::Document(doc).into_canonical_extjson().to_string();

        // Sanity checks before locking the golden string in (a golden that
        // encodes a bug is worse than no golden at all).
        assert!(ejson.contains("\"name\":\""));
        assert!(ejson.contains("\"$oid\""), "objectId must be a real BSON ObjectId");
        assert!(ejson.contains("\"$date\""), "date fields must be real BSON dates");
        assert!(
            ejson.contains("\"tier\":\"free\"")
                || ejson.contains("\"tier\":\"pro\"")
                || ejson.contains("\"tier\":\"enterprise\"")
        );
        assert!(ejson.contains("\"literalWithDollar\":\"$notAGenerator\""));
        assert!(ejson.contains("\"constant\":{\"$numberInt\":\"42\"}") || ejson.contains("\"constant\":42"));

        let expected = golden_expected();
        assert_eq!(ejson, expected, "golden EJSON changed — got:\n{ejson}");
    }

    // Generated once from the template above with seed 42 and the fixed
    // `now` above, then eyeballed field-by-field against the sanity checks
    // above before being pasted here.
    fn golden_expected() -> String {
        include_str!("generate_golden.ejson.txt").trim_end().to_string()
    }

    // ---- determinism / distribution ---------------------------------------

    #[test]
    fn same_seed_same_doc() {
        let t = parse_template(r#"{"a": "$name", "b": {"$int": {"min": 0, "max": 1000000}}}"#).unwrap();
        let now = fixed_now();
        let d1 = generate_doc(&t, &mut rng(7), now);
        let d2 = generate_doc(&t, &mut rng(7), now);
        assert_eq!(d1, d2);
    }

    #[test]
    fn many_docs_from_one_rng_are_not_all_identical() {
        let t = parse_template(r#"{"a": {"$int": {"min": 0, "max": 1000000}}}"#).unwrap();
        let mut r = rng(1);
        let now = fixed_now();
        let docs: Vec<Document> = (0..100).map(|_| generate_doc(&t, &mut r, now)).collect();
        let unique: std::collections::HashSet<String> =
            docs.iter().map(|d| Bson::Document(d.clone()).into_canonical_extjson().to_string()).collect();
        assert!(unique.len() > 1, "expected varied output across 100 draws");
    }

    // ---- per-generator ------------------------------------------------------

    #[test]
    fn int_within_range() {
        let t = parse_template(r#"{"a": {"$int": {"min": -5, "max": 5}}}"#).unwrap();
        let mut r = rng(2);
        let now = fixed_now();
        for _ in 0..1000 {
            let doc = generate_doc(&t, &mut r, now);
            let v = doc.get_i64("a").unwrap();
            assert!((-5..=5).contains(&v), "{v} out of range");
        }
    }

    #[test]
    fn int_defaults_to_0_1000() {
        let t = parse_template(r#"{"a": {"$int": {}}}"#).unwrap();
        assert_eq!(t.0[0].1, Spec::Int { min: 0, max: 1000 });
    }

    #[test]
    fn float_within_range_and_decimals_honored() {
        let t = parse_template(r#"{"a": {"$float": {"min": 0, "max": 10, "decimals": 3}}}"#).unwrap();
        let mut r = rng(3);
        let now = fixed_now();
        for _ in 0..1000 {
            let doc = generate_doc(&t, &mut r, now);
            let v = doc.get_f64("a").unwrap();
            assert!((0.0..=10.0).contains(&v), "{v} out of range");
            let scaled = v * 1000.0;
            assert!((scaled - scaled.round()).abs() < 1e-6, "{v} has more than 3 decimals");
        }
    }

    #[test]
    fn date_past_days_within_window() {
        let t = parse_template(r#"{"a": {"$date": {"past_days": 30}}}"#).unwrap();
        let mut r = rng(4);
        let now = fixed_now();
        let floor = now.timestamp_millis() - 30 * 86_400_000;
        for _ in 0..1000 {
            let doc = generate_doc(&t, &mut r, now);
            let dt = doc.get_datetime("a").unwrap();
            let ms = dt.timestamp_millis();
            assert!(ms >= floor && ms <= now.timestamp_millis(), "{ms} outside window");
        }
    }

    #[test]
    fn date_range_within_bounds() {
        let t = parse_template(r#"{"a": {"$date": {"from": "2021-06-01T00:00:00Z", "to": "2021-06-02T00:00:00Z"}}}"#)
            .unwrap();
        let mut r = rng(5);
        let now = fixed_now();
        let from = bson::DateTime::parse_rfc3339_str("2021-06-01T00:00:00Z").unwrap().timestamp_millis();
        let to = bson::DateTime::parse_rfc3339_str("2021-06-02T00:00:00Z").unwrap().timestamp_millis();
        for _ in 0..1000 {
            let doc = generate_doc(&t, &mut r, now);
            let ms = doc.get_datetime("a").unwrap().timestamp_millis();
            assert!(ms >= from && ms <= to);
        }
    }

    #[test]
    fn pick_only_yields_listed_values() {
        let t = parse_template(r#"{"a": {"$pick": ["x", "y", "z"]}}"#).unwrap();
        let mut r = rng(6);
        let now = fixed_now();
        for _ in 0..200 {
            let doc = generate_doc(&t, &mut r, now);
            let v = doc.get_str("a").unwrap();
            assert!(["x", "y", "z"].contains(&v));
        }
    }

    #[test]
    fn array_length_within_bounds() {
        let t = parse_template(r#"{"a": {"$array": {"of": "$bool", "min": 1, "max": 4}}}"#).unwrap();
        let mut r = rng(8);
        let now = fixed_now();
        for _ in 0..200 {
            let doc = generate_doc(&t, &mut r, now);
            let arr = doc.get_array("a").unwrap();
            assert!((1..=4).contains(&arr.len()), "{} out of range", arr.len());
        }
    }

    #[test]
    fn object_id_and_uuid_types_and_uniqueness() {
        let t = parse_template(r#"{"oid": "$objectId", "uid": "$uuid"}"#).unwrap();
        let mut r = rng(9);
        let now = fixed_now();
        let mut oids = std::collections::HashSet::new();
        let mut uuids = std::collections::HashSet::new();
        for _ in 0..200 {
            let doc = generate_doc(&t, &mut r, now);
            let oid = doc.get_object_id("oid").expect("real ObjectId type");
            let uid = doc.get_str("uid").expect("uuid is a BSON string");
            assert_eq!(uid.len(), 36, "not a canonical UUID string: {uid}");
            assert_eq!(uid.as_bytes()[14], b'4', "not a v4 UUID: {uid}");
            oids.insert(oid.to_hex());
            uuids.insert(uid.to_string());
        }
        assert_eq!(oids.len(), 200, "ObjectId collisions");
        assert_eq!(uuids.len(), 200, "UUID collisions");
    }

    #[test]
    fn lorem_word_count() {
        let t = parse_template(r#"{"a": {"$lorem": {"words": 7}}}"#).unwrap();
        let mut r = rng(10);
        let now = fixed_now();
        let doc = generate_doc(&t, &mut r, now);
        let text = doc.get_str("a").unwrap();
        assert_eq!(text.split_whitespace().count(), 7);
    }

    // ---- parse errors -----------------------------------------------------

    #[test]
    fn unknown_generator_string_error_has_exact_path_format() {
        let err = parse_template(r#"{"users": [{"email": "$emial"}]}"#);
        // Arrays of literal objects are literal passthrough (not `$array`),
        // so index this via a real `$array`/`of` template to hit the `[0]`
        // path convention described in the spec.
        assert!(err.is_ok(), "bare JSON arrays are literal, not validated per-element");

        let err =
            parse_template(r#"{"users": {"$array": {"of": {"email": "$emial"}, "min": 1, "max": 1}}}"#).unwrap_err();
        assert_eq!(err, "users[0].email: unknown generator $emial");
    }

    #[test]
    fn unknown_generator_top_level() {
        let err = parse_template(r#"{"email": "$emial"}"#).unwrap_err();
        assert_eq!(err, "email: unknown generator $emial");
    }

    #[test]
    fn unknown_generator_object_key() {
        let err = parse_template(r#"{"a": {"$notreal": {}}}"#).unwrap_err();
        assert_eq!(err, "a: unknown generator $notreal");
    }

    #[test]
    fn pick_requires_non_empty_array() {
        let err = parse_template(r#"{"a": {"$pick": []}}"#).unwrap_err();
        assert_eq!(err, "a: $pick requires a non-empty array");

        let err = parse_template(r#"{"a": {"$pick": "not-an-array"}}"#).unwrap_err();
        assert_eq!(err, "a: $pick requires a non-empty array");
    }

    #[test]
    fn array_requires_of() {
        let err = parse_template(r#"{"a": {"$array": {"min": 1, "max": 2}}}"#).unwrap_err();
        assert_eq!(err, "a: $array requires of");
    }

    #[test]
    fn array_min_max_validation() {
        let err = parse_template(r#"{"a": {"$array": {"of": "$bool", "min": 5, "max": 1}}}"#).unwrap_err();
        assert_eq!(err, "a: $array min must be <= max");
    }

    #[test]
    fn int_min_max_validation() {
        let err = parse_template(r#"{"a": {"$int": {"min": 10, "max": 1}}}"#).unwrap_err();
        assert_eq!(err, "a: $int min must be <= max");
    }

    #[test]
    fn float_min_max_validation() {
        let err = parse_template(r#"{"a": {"$float": {"min": 10, "max": 1, "decimals": 2}}}"#).unwrap_err();
        assert_eq!(err, "a: $float min must be <= max");
    }

    #[test]
    fn float_decimals_cap() {
        let err = parse_template(r#"{"a": {"$float": {"min": 0, "max": 1, "decimals": 11}}}"#).unwrap_err();
        assert_eq!(err, "a: $float decimals must be <= 10");
    }

    #[test]
    fn date_range_min_max_validation() {
        let err = parse_template(r#"{"a": {"$date": {"from": "2021-06-02T00:00:00Z", "to": "2021-06-01T00:00:00Z"}}}"#)
            .unwrap_err();
        assert_eq!(err, "a: $date from must be <= to");
    }

    #[test]
    fn date_requires_a_form() {
        let err = parse_template(r#"{"a": {"$date": {}}}"#).unwrap_err();
        assert_eq!(err, "a: $date requires past_days or from/to");
    }

    #[test]
    fn non_object_top_level_rejected() {
        assert!(parse_template("[1,2,3]").is_err());
        assert!(parse_template("\"hello\"").is_err());
        assert!(parse_template("42").is_err());
        assert_eq!(parse_template("[1,2,3]").unwrap_err(), "template root must be a JSON object");
    }

    #[test]
    fn literal_round_trip() {
        // A real string that happens to start with `$` is expressible only
        // via `{"$literal": "..."}` — a bare `"$foo"` string is a parse
        // error (typo protection), never silently literal.
        let t = parse_template(r#"{"a": {"$literal": "$foo"}}"#).unwrap();
        assert_eq!(t.0[0].1, Spec::Literal(Value::String("$foo".to_string())));

        let mut r = rng(11);
        let doc = generate_doc(&t, &mut r, fixed_now());
        assert_eq!(doc.get_str("a").unwrap(), "$foo");

        let err = parse_template(r#"{"a": "$foo"}"#).unwrap_err();
        assert_eq!(err, "a: unknown generator $foo");
    }

    // ---- schema inference ---------------------------------------------------

    use crate::schema::FieldStat;

    fn tc(type_name: &str, count: usize) -> TypeCount {
        TypeCount { type_name: type_name.to_string(), count }
    }

    fn field(path: &str, types: Vec<TypeCount>, enum_values: Option<Vec<String>>) -> FieldStat {
        let presence = types.iter().map(|t| t.count).sum();
        FieldStat { path: path.to_string(), types, presence, coverage: 1.0, enum_values, enum_counts: None }
    }

    fn schema_report(fields: Vec<FieldStat>) -> SchemaReport {
        SchemaReport { sampled: 10, fields }
    }

    #[test]
    fn enum_wins_over_name_heuristic() {
        // "email" would normally hit the $email name rule, but a present
        // enum short-circuits straight to $pick — enum wins per the spec'd
        // rule order.
        let r = schema_report(vec![field(
            "email",
            vec![tc("string", 10)],
            Some(vec!["a@x.com".to_string(), "b@x.com".to_string()]),
        )]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["email"], serde_json::json!({"$pick": ["a@x.com", "b@x.com"]}));
    }

    #[test]
    fn enum_pick_coerces_int_values_and_generates_int_bson() {
        let r = schema_report(vec![field(
            "level",
            vec![tc("int", 10)],
            Some(vec!["1".to_string(), "2".to_string(), "3".to_string()]),
        )]);
        let t = infer_template_from_schema(&r);
        // Template holds real JSON numbers, not strings.
        assert_eq!(t["level"], serde_json::json!({"$pick": [1, 2, 3]}));

        let parsed = parse_template(&t.to_string()).expect("coerced $pick must still parse");
        let mut rng = rng(1);
        let now = fixed_now();
        for _ in 0..50 {
            let doc = generate_doc(&parsed, &mut rng, now);
            match doc.get("level") {
                Some(Bson::Int32(n)) => assert!((1..=3).contains(n)),
                Some(Bson::Int64(n)) => assert!((1..=3).contains(n)),
                other => panic!("expected Int32/Int64, got {other:?}"),
            }
        }
    }

    #[test]
    fn enum_pick_coerces_bool_values_and_generates_bool_bson() {
        let r = schema_report(vec![field(
            "flagged",
            vec![tc("bool", 10)],
            Some(vec!["true".to_string(), "false".to_string()]),
        )]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["flagged"], serde_json::json!({"$pick": [true, false]}));

        let parsed = parse_template(&t.to_string()).expect("coerced $pick must still parse");
        let mut rng = rng(2);
        let now = fixed_now();
        let doc = generate_doc(&parsed, &mut rng, now);
        assert!(matches!(doc.get("flagged"), Some(Bson::Boolean(_))), "expected Bson::Boolean");
    }

    #[test]
    fn enum_pick_coerces_double_values_and_generates_double_bson() {
        let r = schema_report(vec![field(
            "score",
            vec![tc("double", 10)],
            Some(vec!["1.5".to_string(), "2.5".to_string()]),
        )]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["score"], serde_json::json!({"$pick": [1.5, 2.5]}));

        let parsed = parse_template(&t.to_string()).expect("coerced $pick must still parse");
        let mut rng = rng(3);
        let now = fixed_now();
        for _ in 0..50 {
            let doc = generate_doc(&parsed, &mut rng, now);
            match doc.get("score") {
                Some(Bson::Double(n)) => assert!(*n == 1.5 || *n == 2.5),
                other => panic!("expected Bson::Double, got {other:?}"),
            }
        }
    }

    #[test]
    fn enum_pick_falls_back_to_strings_when_any_value_unparseable() {
        // "abc" can't parse as an int — the WHOLE enum stays strings rather
        // than coercing "1"/"3" and leaving "abc" behind (or panicking).
        let r = schema_report(vec![field(
            "code",
            vec![tc("int", 10)],
            Some(vec!["1".to_string(), "abc".to_string(), "3".to_string()]),
        )]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["code"], serde_json::json!({"$pick": ["1", "abc", "3"]}));
        // Still a valid template, no panic.
        parse_template(&t.to_string()).expect("string fallback must still parse");
    }

    #[test]
    fn name_heuristic_email() {
        let r = schema_report(vec![field("contactEmail", vec![tc("string", 10)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["contactEmail"], serde_json::json!("$email"));
    }

    #[test]
    fn name_heuristic_first_name() {
        let r = schema_report(vec![field("firstName", vec![tc("string", 10)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["firstName"], serde_json::json!("$firstName"));
    }

    #[test]
    fn name_heuristic_last_name() {
        let r = schema_report(vec![field("lastName", vec![tc("string", 10)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["lastName"], serde_json::json!("$lastName"));
    }

    #[test]
    fn name_heuristic_generic_name() {
        let r = schema_report(vec![field("displayName", vec![tc("string", 10)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["displayName"], serde_json::json!("$name"));
    }

    #[test]
    fn name_heuristic_date_variants() {
        let expected = serde_json::json!({"$date": {"past_days": 365}});
        for path in ["createdAt", "eventDate", "created", "lastUpdated"] {
            let r = schema_report(vec![field(path, vec![tc("string", 10)], None)]);
            let t = infer_template_from_schema(&r);
            assert_eq!(t[path], expected, "path {path} did not match $date");
        }
    }

    #[test]
    fn name_heuristic_id_suffix_requires_object_id_type() {
        // "userId" ends with "id" and is dominant-typed objectId -> $objectId.
        let r = schema_report(vec![field("userId", vec![tc("objectId", 10)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["userId"], serde_json::json!("$objectId"));

        // Same name, but dominant type is string -> the id-suffix rule does
        // NOT fire (gated on objectId type); falls through to the string
        // fallback instead.
        let r = schema_report(vec![field("userId", vec![tc("string", 10)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["userId"], serde_json::json!({"$lorem": {"words": 2}}));
    }

    #[test]
    fn type_fallback_string() {
        let r = schema_report(vec![field("bio", vec![tc("string", 10)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["bio"], serde_json::json!({"$lorem": {"words": 2}}));
    }

    #[test]
    fn type_fallback_int_and_long() {
        let expected = serde_json::json!({"$int": {"min": 0, "max": 1000}});
        let r = schema_report(vec![field("qty", vec![tc("int", 10)], None)]);
        assert_eq!(infer_template_from_schema(&r)["qty"], expected);

        let r = schema_report(vec![field("qty", vec![tc("long", 10)], None)]);
        assert_eq!(infer_template_from_schema(&r)["qty"], expected);
    }

    #[test]
    fn type_fallback_double_and_decimal() {
        let expected = serde_json::json!({"$float": {"min": 0, "max": 1000, "decimals": 2}});
        let r = schema_report(vec![field("weight", vec![tc("double", 10)], None)]);
        assert_eq!(infer_template_from_schema(&r)["weight"], expected);

        let r = schema_report(vec![field("weight", vec![tc("decimal", 10)], None)]);
        assert_eq!(infer_template_from_schema(&r)["weight"], expected);
    }

    #[test]
    fn type_fallback_bool() {
        let r = schema_report(vec![field("active", vec![tc("bool", 10)], None)]);
        assert_eq!(infer_template_from_schema(&r)["active"], serde_json::json!("$bool"));
    }

    #[test]
    fn type_fallback_date() {
        // "occurredOn" matches none of the name-based rules — this exercises
        // the dominant-type fallback path for `date`, not the name rule.
        let r = schema_report(vec![field("occurredOn", vec![tc("date", 10)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["occurredOn"], serde_json::json!({"$date": {"past_days": 365}}));
    }

    #[test]
    fn type_fallback_object_id() {
        // "ref" doesn't end with "id", so this exercises the dominant-type
        // fallback, not the name-based id-suffix rule.
        let r = schema_report(vec![field("ref", vec![tc("objectId", 10)], None)]);
        assert_eq!(infer_template_from_schema(&r)["ref"], serde_json::json!("$objectId"));
    }

    #[test]
    fn type_fallback_array() {
        let r = schema_report(vec![field("tags", vec![tc("array", 10)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["tags"], serde_json::json!({"$array": {"of": {"$lorem": {"words": 2}}, "min": 1, "max": 3}}));
    }

    #[test]
    fn unknown_type_omitted() {
        for bad_type in ["regex", "binary", "timestamp", "javascript", "symbol", "null"] {
            let r = schema_report(vec![field("weird", vec![tc(bad_type, 10)], None)]);
            let t = infer_template_from_schema(&r);
            assert!(t.get("weird").is_none(), "expected {bad_type} field to be omitted, got {t:?}");
        }
    }

    #[test]
    fn id_field_always_omitted() {
        let r = schema_report(vec![
            field("_id", vec![tc("objectId", 10)], None),
            field("name", vec![tc("string", 10)], None),
        ]);
        let t = infer_template_from_schema(&r);
        assert!(t.get("_id").is_none());
        assert!(t.get("name").is_some());
    }

    #[test]
    fn nested_object_assembly() {
        // a.b.c: two levels of object parents, neither of which should emit
        // a value of its own — only the leaf `c` does.
        let r = schema_report(vec![
            field("a", vec![tc("object", 10)], None),
            field("a.b", vec![tc("object", 10)], None),
            field("a.b.c", vec![tc("string", 10)], None),
        ]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t, serde_json::json!({"a": {"b": {"c": {"$lorem": {"words": 2}}}}}));
    }

    #[test]
    fn object_field_recurses_even_if_its_own_name_looks_like_a_date() {
        // A pathological but real case: a subdocument field literally named
        // "createdAt" (dominant type object). The name-based $date rule must
        // NOT fire here — object fields always recurse via their children,
        // never get flattened into a scalar.
        let r = schema_report(vec![
            field("createdAt", vec![tc("object", 10)], None),
            field("createdAt.iso", vec![tc("string", 10)], None),
        ]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["createdAt"], serde_json::json!({"iso": {"$lorem": {"words": 2}}}));
    }

    #[test]
    fn full_realistic_schema_report_template_snapshot() {
        let r = schema_report(vec![
            field("_id", vec![tc("objectId", 20)], None),
            field("active", vec![tc("bool", 20)], None),
            field("address", vec![tc("object", 20)], None),
            field("address.city", vec![tc("string", 20)], None),
            field("address.zip", vec![tc("int", 20)], None),
            field("createdAt", vec![tc("date", 20)], None),
            field("email", vec![tc("string", 20)], None),
            field("name", vec![tc("string", 20)], None),
            field("tier", vec![tc("string", 20)], Some(vec!["free".to_string(), "pro".to_string()])),
            field("balance", vec![tc("double", 20)], None),
            field("tags", vec![tc("array", 15), tc("null", 5)], None),
            field("notes", vec![tc("regex", 20)], None),
        ]);
        let t = infer_template_from_schema(&r);
        let expected = serde_json::json!({
            "active": "$bool",
            "address": {
                "city": {"$lorem": {"words": 2}},
                "zip": {"$int": {"min": 0, "max": 1000}}
            },
            "createdAt": {"$date": {"past_days": 365}},
            "email": "$email",
            "name": "$name",
            "tier": {"$pick": ["free", "pro"]},
            "balance": {"$float": {"min": 0, "max": 1000, "decimals": 2}},
            "tags": {"$array": {"of": {"$lorem": {"words": 2}}, "min": 1, "max": 3}}
            // "notes" (regex) and "_id" are both omitted.
        });
        assert_eq!(t, expected);
        // Locks the actual invariant this whole feature depends on: whatever
        // comes out of inference must be a template `parse_template` accepts.
        parse_template(&t.to_string()).expect("inferred template must parse");
    }

    #[test]
    fn dominant_type_breaks_ties_toward_first_seen() {
        // Equal counts for "int" and "string" — types are populated in
        // alphabetical order by infer_schema (BTreeMap iteration), so "int"
        // (alphabetically first) should win the tie, not "string".
        let r = schema_report(vec![field("mixed", vec![tc("int", 5), tc("string", 5)], None)]);
        let t = infer_template_from_schema(&r);
        assert_eq!(t["mixed"], serde_json::json!({"$int": {"min": 0, "max": 1000}}));
    }

    // ---- company, pattern -------------------------------------------------

    #[test]
    fn companies_and_patterns() {
        let t = parse_template(r##"{"a": "$company", "b": {"$pattern": "ORD-####/??"}}"##).unwrap();
        let doc = generate_doc(&t, &mut rng(1), fixed_now());
        assert!(!doc.get_str("a").unwrap().is_empty());
        let code = doc.get_str("b").unwrap();
        let (number, letters) = code.strip_prefix("ORD-").unwrap().split_once('/').unwrap();
        assert!(number.len() == 4 && number.chars().all(|c| c.is_ascii_digit()), "{code}");
        assert!(letters.len() == 2 && letters.chars().all(|c| c.is_ascii_uppercase()), "{code}");
        assert_eq!(parse_template(r#"{"a": {"$pattern": 1}}"#).unwrap_err(), "a: $pattern requires text");
    }

    // ---- rows -------------------------------------------------------------

    fn row(depth: usize, name: &str, kind: Kind, options: &str) -> Row {
        Row { depth, name: name.into(), kind, options: options.into() }
    }

    fn value_of(text: &str) -> Value {
        serde_json::from_str(text).unwrap()
    }

    #[test]
    fn a_template_and_its_rows_say_the_same() {
        let template = r##"{
            "name": "$name", "first": "$firstName", "last": "$lastName", "mail": "$email",
            "firm": "$company", "ref": "$objectId", "uid": "$uuid", "on": "$bool",
            "order": {"$pattern": "ORD-####"},
            "age": {"$int": {"min": -5, "max": 90}},
            "total": {"$float": {"min": 0.5, "max": 900, "decimals": 1}},
            "since": {"$date": {"past_days": 90}},
            "day": {"$date": {"from": "2020-01-01T00:00:00Z", "to": "2020-02-01T10:30:00Z"}},
            "about": {"$lorem": {"words": 5}},
            "tier": {"$pick": ["free", "a, b", "7", 7, true, null, "say \"hi\"", " x"]},
            "place": {"city": "Oslo", "at": {"zip": "0150"}},
            "tags": {"$array": {"of": {"$lorem": {"words": 1}}, "min": 1, "max": 3}},
            "items": {"$array": {"of": {"sku": "$uuid", "more": {"$array": {"of": "$bool", "min": 2, "max": 2}}}, "min": 0, "max": 4}},
            "odd": {"$literal": "$x"}, "seven": "7", "none": null, "list": [1, "a"], "id": {"$literal": {"$oid": "65a000000000000000000001"}},
            "bare": {}
        }"##;
        let rows = rows_of(template).unwrap();
        let expected = [
            row(0, "name", Kind::Name, ""),
            row(0, "first", Kind::FirstName, ""),
            row(0, "last", Kind::LastName, ""),
            row(0, "mail", Kind::Email, ""),
            row(0, "firm", Kind::Company, ""),
            row(0, "ref", Kind::ObjectId, ""),
            row(0, "uid", Kind::Uuid, ""),
            row(0, "on", Kind::Bool, ""),
            row(0, "order", Kind::Pattern, "ORD-####"),
            row(0, "age", Kind::Int, "-5 to 90"),
            row(0, "total", Kind::Float, "0.5 to 900, 1 place"),
            row(0, "since", Kind::Date, "past 90 days"),
            row(0, "day", Kind::Date, "2020-01-01 to 2020-02-01T10:30:00Z"),
            row(0, "about", Kind::Words, "5 words"),
            row(0, "tier", Kind::Pick, r#"free, "a, b", "7", 7, true, null, "say \"hi\"", " x""#),
            row(0, "place", Kind::Object, ""),
            row(1, "city", Kind::Literal, "Oslo"),
            row(1, "at", Kind::Object, ""),
            row(2, "zip", Kind::Literal, "0150"),
            row(0, "tags", Kind::Array, "1 to 3 values"),
            row(1, "", Kind::Words, "1 word"),
            row(0, "items", Kind::Array, "0 to 4 values"),
            row(1, "sku", Kind::Uuid, ""),
            row(1, "more", Kind::Array, "2 values"),
            row(2, "", Kind::Bool, ""),
            row(0, "odd", Kind::Literal, "$x"),
            row(0, "seven", Kind::Literal, "\"7\""),
            row(0, "none", Kind::Literal, "null"),
            row(0, "list", Kind::Literal, "[1,\"a\"]"),
            row(0, "id", Kind::Literal, r#"{"$oid":"65a000000000000000000001"}"#),
            row(0, "bare", Kind::Object, ""),
        ];
        assert_eq!(rows, expected);
        let written = template_of(&rows).unwrap();
        assert_eq!(value_of(&written), value_of(template));
        parse_template(&written).unwrap();
    }

    #[test]
    fn what_rows_cannot_show_has_none() {
        for template in [
            "{",
            "[]",
            r#"{"$literal": {"a": 1}}"#,
            r#"{"a": "$emial"}"#,
            r#"{"a": {"$int": {"min": 1}, "b": 2}}"#,
            r#"{"a": {"$pick": [{"b": 1}]}}"#,
            r#"{"": 1}"#,
        ] {
            assert_eq!(rows_of(template), None, "{template}");
        }
    }

    #[test]
    fn rows_are_read_as_people_type_them() {
        let value = |kind, options: &str| {
            let text = template_of(&[row(0, "a", kind, options)]).map_err(|(_, error)| error)?;
            parse_template(&text).unwrap();
            Ok::<_, String>(value_of(&text)["a"].clone())
        };
        let is = |kind, options, expected: Value| assert_eq!(value(kind, options), Ok(expected), "{options}");
        is(Kind::Int, " 1  TO 6 ", serde_json::json!({"$int": {"min": 1, "max": 6}}));
        is(Kind::Int, "4", serde_json::json!({"$int": {"min": 4, "max": 4}}));
        is(Kind::Float, "1 to 2", serde_json::json!({"$float": {"min": 1, "max": 2, "decimals": 2}}));
        is(Kind::Date, "Past 1 day", serde_json::json!({"$date": {"past_days": 1}}));
        is(Kind::Words, "3", serde_json::json!({"$lorem": {"words": 3}}));
        is(Kind::Pick, "a,, b ,0150", serde_json::json!({"$pick": ["a", "b", "0150"]}));
        is(Kind::Literal, "", serde_json::json!(""));
        let fails = |kind, options, expected: &str| assert_eq!(value(kind, options), Err(expected.into()), "{options}");
        fails(Kind::Int, "1 to x", "Write two whole numbers, as in 0 to 1000.");
        fails(Kind::Int, "6 to 1", "The smaller one goes first.");
        fails(
            Kind::Float,
            "1 to 2, 11 places",
            "Write two numbers and how many decimal places, up to 10, as in 0 to 1000, 2 places.",
        );
        fails(
            Kind::Float,
            "nan to 2",
            "Write two numbers and how many decimal places, up to 10, as in 0 to 1000, 2 places.",
        );
        fails(Kind::Date, "soon", "Write past 365 days, or two dates, as in 2025-01-01 to 2025-12-31.");
        fails(Kind::Date, "2025-01-01 to 2024-01-01", "The smaller one goes first.");
        fails(Kind::Words, "many", "Write how many words, as in 2 words.");
        fails(Kind::Pick, " , ", "Write the values to choose from, as in paid, shipped, pending.");
        fails(Kind::Pattern, "", "Write a pattern, where # is a digit and ? a letter, as in ORD-####.");
    }

    #[test]
    fn rows_that_make_no_document_say_which_and_why() {
        let fails = |rows: &[Row], at: usize, why: &str| assert_eq!(template_of(rows), Err((at, why.into())));
        let one = row(0, "a", Kind::Bool, "");
        fails(&[one.clone(), row(0, " ", Kind::Bool, "")], 1, "This field needs a name.");
        fails(&[one.clone(), one.clone()], 1, "Another field here has this name.");
        fails(&[row(0, "$a", Kind::Bool, "")], 0, "A name cannot start with $ here.");
        fails(&[one.clone(), row(0, "b", Kind::Array, "1 to 2 values")], 1, "Add a field for what is in the list.");
        let list = row(0, "b", Kind::Array, "2 to 1");
        fails(&[one, list, row(1, "", Kind::Bool, "")], 1, "The smaller one goes first.");
        // The same name elsewhere is another field.
        let apart = [row(0, "a", Kind::Object, ""), row(1, "a", Kind::Bool, ""), row(0, "b", Kind::Bool, "")];
        assert!(template_of(&apart).is_ok());
    }

    #[test]
    fn samples_are_what_is_written_first_and_never_huge() {
        let t = parse_template(r#"{"a": "$name", "b": "$objectId"}"#).unwrap();
        let few = samples(&t, 7, 2).unwrap();
        assert_eq!(few, samples(&t, 7, 3).unwrap()[..2]);
        assert_ne!(few, samples(&t, 8, 2).unwrap());
        let huge = r#"{"a": {"$array": {"min": 0, "max": 4000000000, "of": {"$array": {"min": 0, "max": 4000000000, "of": {"$lorem": {"words": 4000000000}}}}}}}"#;
        let huge = parse_template(huge).unwrap();
        assert_eq!(
            samples(&huge, 1, 1).unwrap_err(),
            "These documents could get too large. Ask for shorter lists or fewer words."
        );
    }
}
