//! Queries and documents as text, in the style of mongosh: `{ total: { $gt: 5 } }`,
//! `ObjectId("…")`. The shipping app reads the same text with a JavaScript
//! library. Nothing here is run as code.

use base64::prelude::{Engine as _, BASE64_STANDARD};
pub use mongodb::bson::Document;
use mongodb::bson::{oid::ObjectId, spec::BinarySubtype, Binary, Bson, DateTime, Decimal128, Regex, Timestamp};
use std::str::FromStr;

/// MongoDB itself takes no more than this.
const MAX_DEPTH: usize = 100;

/// Integers a double holds exactly, which is what arithmetic works in.
const EXACT: f64 = 9_007_199_254_740_992.0;

/// Reads an object. Its outer braces may be left out: `total: 5`.
pub fn parse(text: &str) -> Result<Document, String> {
    read(text, Reader::query)
}

/// Reads a list, such as the stages of a pipeline.
pub fn parse_list(text: &str) -> Result<Vec<Bson>, String> {
    read(text, |reader| {
        let list = reader.value()?;
        reader.end("nothing can follow the closing ].")?;
        match list {
            Bson::Array(list) => Ok(list),
            _ => reader.fail(0, "a list in [ ] belongs here."),
        }
    })
}

fn read<T>(text: &str, part: impl FnOnce(&mut Reader) -> Read<T>) -> Result<T, String> {
    let mut reader = Reader { text: text.chars().collect(), at: 0, depth: 0, left_out_g: false };
    part(&mut reader).map_err(|error| {
        let before = &reader.text[..error.at.min(reader.text.len())];
        let line = before.iter().filter(|c| **c == '\n').count() + 1;
        let column = before.iter().rev().take_while(|c| **c != '\n').count() + 1;
        format!("Line {line}, column {column}: {}", error.what)
    })
}

/// Whether reading `text` leaves out a pattern's `g`, which MongoDB does not have.
pub fn leaves_out_g(text: &str) -> bool {
    read(text, |reader| reader.query().map(|_| reader.left_out_g)) == Ok(true)
}

/// Reads a filter. An id on its own finds the document that has it.
pub fn parse_filter(text: &str) -> Result<Document, String> {
    let mut id = text.trim();
    if let Some(inner) = id.strip_prefix("ObjectId(").and_then(|rest| rest.strip_suffix(')')) {
        id = inner.trim();
    }
    for quote in ['"', '\''] {
        id = id.strip_prefix(quote).and_then(|rest| rest.strip_suffix(quote)).unwrap_or(id);
    }
    match ObjectId::parse_str(id) {
        Ok(id) => Ok(mongodb::bson::doc! { "_id": id }),
        Err(_) => parse(text),
    }
}

struct Error {
    at: usize,
    what: String,
}

type Read<T> = Result<T, Error>;

struct Reader {
    text: Vec<char>,
    at: usize,
    depth: usize,
    left_out_g: bool,
}

fn in_name(c: char) -> bool {
    // The joiners tell two field names apart, so they stay.
    c.is_alphanumeric() || matches!(c, '_' | '$' | '\u{200c}' | '\u{200d}')
}

impl Reader {
    fn fail<T>(&self, at: usize, what: impl Into<String>) -> Read<T> {
        Err(Error { at, what: what.into() })
    }

    fn peek(&self) -> Option<char> {
        self.text.get(self.at).copied()
    }

    fn starts(&self, with: &str) -> bool {
        with.chars().enumerate().all(|(i, c)| self.text.get(self.at + i) == Some(&c))
    }

    fn take(&mut self, c: char) -> bool {
        let found = self.peek() == Some(c);
        self.at += found as usize;
        found
    }

    /// Skips spaces, characters a paste brings that nobody can see, and comments.
    fn space(&mut self) -> Read<()> {
        loop {
            if self.peek().is_some_and(|c| c.is_whitespace() || matches!(c, '\u{200b}' | '\u{2060}' | '\u{feff}')) {
                self.at += 1;
            } else if self.starts("//") {
                while self.peek().is_some_and(|c| c != '\n') {
                    self.at += 1;
                }
            } else if self.starts("/*") {
                let start = self.at;
                self.at += 2;
                while !self.starts("*/") {
                    if self.peek().is_none() {
                        return self.fail(start, "this comment is never closed.");
                    }
                    self.at += 1;
                }
                self.at += 2;
            } else {
                return Ok(());
            }
        }
    }

    fn query(&mut self) -> Read<Document> {
        self.space()?;
        let braces = self.take('{');
        let document = self.fields(braces)?;
        self.end(if braces { "nothing can follow the closing }." } else { "a comma is missing here." })?;
        Ok(document)
    }

    fn end(&mut self, otherwise: &str) -> Read<()> {
        self.space()?;
        while self.take(';') {
            self.space()?;
        }
        match self.peek() {
            None => Ok(()),
            Some(_) => self.fail(self.at, otherwise),
        }
    }

    /// Fields up to a closing brace, or to the end for a query without braces.
    fn fields(&mut self, braces: bool) -> Read<Document> {
        let mut document = Document::new();
        loop {
            self.space()?;
            match self.peek() {
                Some('}') if braces => {
                    self.at += 1;
                    return Ok(document);
                }
                None | Some(';') if !braces => return Ok(document),
                None => return self.fail(self.at, "a closing } is missing here."),
                _ => {}
            }
            let name = self.field_name()?;
            self.space()?;
            if !self.take(':') {
                let what = if self.peek() == Some('.') {
                    "a field name with a dot needs quotes."
                } else {
                    "a colon is missing here."
                };
                return self.fail(self.at, what);
            }
            let value = self.value()?;
            document.insert(name, value);
            if !self.take(',') {
                match self.peek() {
                    Some('}') if braces => {}
                    None if braces => return self.fail(self.at, "a closing } is missing here."),
                    _ if braces => return self.fail(self.at, "a comma is missing here."),
                    _ => return Ok(document),
                }
            }
        }
    }

    fn field_name(&mut self) -> Read<String> {
        if let Some(text) = self.string()? {
            return Ok(text);
        }
        match self.name() {
            name if name.is_empty() => self.fail(self.at, "a field name is missing here."),
            name => Ok(name),
        }
    }

    fn name(&mut self) -> String {
        let start = self.at;
        while self.peek().is_some_and(in_name) {
            self.at += 1;
        }
        self.text[start..self.at].iter().collect()
    }

    /// A value with the space around it, which may be sums of numbers.
    fn value(&mut self) -> Read<Bson> {
        let mut total = self.product()?;
        while let Some(sign @ ('+' | '-')) = self.peek() {
            let at = self.at;
            self.at += 1;
            let next = self.product()?;
            total = self.calculate(at, sign, total, next)?;
        }
        Ok(total)
    }

    fn product(&mut self) -> Read<Bson> {
        let mut total = self.signed()?;
        while let Some(sign @ ('*' | '/' | '%')) = self.peek() {
            let at = self.at;
            self.at += 1;
            let next = self.signed()?;
            total = self.calculate(at, sign, total, next)?;
        }
        Ok(total)
    }

    fn calculate(&self, at: usize, sign: char, left: Bson, right: Bson) -> Read<Bson> {
        let (Some(left), Some(right)) = (number(&left), number(&right)) else {
            return self.fail(at, "only numbers can be calculated with.");
        };
        let result = match sign {
            '+' => left + right,
            '-' => left - right,
            '*' => left * right,
            '/' => left / right,
            _ => left % right,
        };
        Ok(if result.fract() == 0.0 && result.abs() <= EXACT { integer(result as i64) } else { Bson::Double(result) })
    }

    /// One value and the space around it. Everything nested passes through here.
    fn signed(&mut self) -> Read<Bson> {
        self.space()?;
        let start = self.at;
        self.depth += 1;
        if self.depth > MAX_DEPTH {
            return self.fail(start, "this is nested too deeply.");
        }
        let value = if self.take('-') {
            // With its sign, or the lowest 64-bit integer would not fit.
            if self.peek().is_some_and(|c| c.is_ascii_digit() || c == '.') {
                self.number(true)?
            } else {
                match self.signed()? {
                    Bson::Int32(n) => integer(-(n as i64)),
                    Bson::Int64(n) => n.checked_neg().map_or(Bson::Double(-(n as f64)), integer),
                    Bson::Double(n) => Bson::Double(-n),
                    _ => return self.fail(start, "only a number can be negative."),
                }
            }
        } else {
            self.single()?
        };
        self.depth -= 1;
        self.space()?;
        Ok(value)
    }

    fn single(&mut self) -> Read<Bson> {
        let start = self.at;
        if let Some(text) = self.string()? {
            return Ok(Bson::String(text));
        }
        match self.peek() {
            Some('{') => {
                self.at += 1;
                let document = self.fields(true)?;
                match extended(document) {
                    Ok(value) => Ok(value),
                    Err(what) => self.fail(start, what),
                }
            }
            Some('[') => {
                self.at += 1;
                Ok(Bson::Array(self.list(']')?))
            }
            Some('(') => {
                self.at += 1;
                let value = self.value()?;
                if self.take(')') {
                    Ok(value)
                } else {
                    self.fail(self.at, "a closing ) is missing here.")
                }
            }
            Some('/') => self.pattern(),
            Some(c) if c.is_ascii_digit() || c == '.' => self.number(false),
            Some(c) if in_name(c) => self.named(),
            Some('`') => self.fail(start, "text needs straight quotes."),
            Some(c) if !matches!(c, ',' | '}' | ']' | ')') => self.fail(start, format!("{c} does not belong here.")),
            _ => self.fail(start, "a value is missing here."),
        }
    }

    fn list(&mut self, close: char) -> Read<Vec<Bson>> {
        let mut items = Vec::new();
        loop {
            self.space()?;
            if self.take(close) {
                return Ok(items);
            }
            items.push(self.value()?);
            if !self.take(',') && self.peek() != Some(close) {
                let what = if self.peek().is_none() { "a closing" } else { "a comma or a closing" };
                return self.fail(self.at, format!("{what} {close} is missing here."));
            }
        }
    }

    fn number(&mut self, negative: bool) -> Read<Bson> {
        let start = self.at;
        if self.starts("0x") || self.starts("0X") {
            self.at += 2;
            let digits = self.name();
            return match i64::from_str_radix(&digits, 16) {
                Ok(n) => Ok(integer(if negative { -n } else { n })),
                Err(_) => self.fail(start, "this is not a number."),
            };
        }
        while let Some(c) = self.peek() {
            let exponent = matches!(self.text[self.at.max(1) - 1], 'e' | 'E') && self.at > start;
            if !(c.is_ascii_alphanumeric() || c == '.' || exponent && matches!(c, '+' | '-')) {
                break;
            }
            self.at += 1;
        }
        let mut digits: String = self.text[start..self.at].iter().collect();
        if negative {
            digits.insert(0, '-');
        }
        if let Ok(n) = digits.parse() {
            return Ok(integer(n));
        }
        match digits.parse() {
            Ok(n) => Ok(Bson::Double(n)),
            Err(_) => self.fail(start, "this is not a number."),
        }
    }

    /// Text in quotes, if that is what comes next.
    fn string(&mut self) -> Read<Option<String>> {
        let start = self.at;
        let close = match self.peek() {
            Some(quote @ ('"' | '\'')) => quote,
            Some('“' | '”') => '”',
            Some('‘' | '’') => '’',
            _ => return Ok(None),
        };
        self.at += 1;
        let mut text = String::new();
        loop {
            let Some(c) = self.peek() else {
                return self.fail(start, "this text is never closed.");
            };
            self.at += 1;
            match c {
                '\\' => text.extend(self.escape()?),
                '\n' if close.is_ascii() => return self.fail(start, "this text is never closed."),
                c if c == close && (close.is_ascii() || self.ends_value()) => return Ok(Some(text)),
                c => text.push(c),
            }
        }
    }

    /// Whether a curly quote ends the text, or is an apostrophe inside it.
    fn ends_value(&self) -> bool {
        let mut rest = self.text[self.at..].iter().filter(|c| !c.is_whitespace() && **c != '\u{200b}');
        rest.next().is_none_or(|c| ",:;}])".contains(*c))
    }

    fn escape(&mut self) -> Read<Option<char>> {
        let start = self.at - 1;
        let Some(c) = self.peek() else {
            return self.fail(start, "this text is never closed.");
        };
        self.at += 1;
        Ok(Some(match c {
            'n' => '\n',
            't' => '\t',
            'r' => '\r',
            'b' => '\u{8}',
            'f' => '\u{c}',
            'v' => '\u{b}',
            '0' => '\0',
            '\n' => return Ok(None),
            'x' => return self.code(start, 2).map(Some),
            'u' if self.take('{') => {
                let digits = self.name();
                match u32::from_str_radix(&digits, 16).ok().and_then(char::from_u32) {
                    Some(c) if self.take('}') => c,
                    _ => return self.fail(start, "this is not a character."),
                }
            }
            'u' => return self.code(start, 4).map(Some),
            c => c,
        }))
    }

    fn code(&mut self, start: usize, digits: usize) -> Read<char> {
        let mut units = Vec::new();
        loop {
            let hex: String = self.text[self.at..].iter().take(digits).collect();
            match u16::from_str_radix(&hex, 16) {
                Ok(unit) if hex.len() == digits => units.push(unit),
                _ => return self.fail(start, "this is not a character."),
            }
            self.at += digits;
            match String::from_utf16(&units) {
                Ok(text) => return Ok(text.chars().next().unwrap_or_default()),
                // Half of a character: JSON writes the rest as another \u.
                Err(_) if units.len() == 1 && self.starts("\\u") => self.at += 2,
                Err(_) => return self.fail(start, "this is not a character."),
            }
        }
    }

    fn pattern(&mut self) -> Read<Bson> {
        let start = self.at;
        self.at += 1;
        let mut in_set = false;
        loop {
            match self.peek() {
                None | Some('\n') => return self.fail(start, "this pattern is never closed."),
                Some('/') if !in_set => break,
                Some('\\') => self.at += 1,
                Some('[') => in_set = true,
                Some(']') => in_set = false,
                _ => {}
            }
            self.at += 1;
        }
        let pattern = self.text[start + 1..self.at].iter().collect();
        self.at += 1;
        let flags = self.name();
        self.regex(start, pattern, &flags)
    }

    fn regex(&mut self, start: usize, pattern: String, flags: &str) -> Read<Bson> {
        // `g` is about repeating a match, so it changes nothing here. The
        // others JavaScript has would find more than was asked for.
        self.left_out_g |= flags.contains('g');
        let options: String = flags.chars().filter(|flag| *flag != 'g').collect();
        match options.chars().find(|flag| !"imxlsu".contains(*flag)) {
            Some(flag) => self.fail(start, format!("MongoDB has no pattern flag {flag}.")),
            None => Ok(Bson::RegularExpression(Regex { pattern, options })),
        }
    }

    /// A word: `true`, or a type such as `ObjectId("…")`.
    fn named(&mut self) -> Read<Bson> {
        let start = self.at;
        let mut name = self.name();
        if name == "new" {
            self.space()?;
            name = self.name();
        }
        match name.as_str() {
            "true" => return Ok(Bson::Boolean(true)),
            "false" => return Ok(Bson::Boolean(false)),
            "null" => return Ok(Bson::Null),
            "NaN" => return Ok(Bson::Double(f64::NAN)),
            "Infinity" => return Ok(Bson::Double(f64::INFINITY)),
            "Date" if self.starts(".now()") => {
                self.at += 6;
                return Ok(integer(DateTime::now().timestamp_millis()));
            }
            _ => {}
        }
        let unknown = || format!("{name} is not something MQLens can read. Text needs quotes.");
        self.space()?;
        let args = match name.as_str() {
            "MinKey" | "MaxKey" if self.peek() != Some('(') => Vec::new(),
            _ if self.take('(') => self.list(')')?,
            _ => return self.fail(start, unknown()),
        };
        let start = if self.text[start..].starts_with(&['n', 'e', 'w', ' ']) { start + 4 } else { start };
        match typed(&name, &args) {
            Some(Ok(value)) => Ok(value),
            Some(Err(what)) => self.fail(start, what),
            None if name == "RegExp" => match args.as_slice() {
                [Bson::String(pattern)] => self.regex(start, pattern.clone(), ""),
                [Bson::String(pattern), Bson::String(flags)] => self.regex(start, pattern.clone(), flags),
                _ => self.fail(start, "RegExp needs a pattern in quotes."),
            },
            None => self.fail(start, unknown()),
        }
    }
}

fn integer(n: i64) -> Bson {
    i32::try_from(n).map_or(Bson::Int64(n), Bson::Int32)
}

fn number(value: &Bson) -> Option<f64> {
    match value {
        Bson::Int32(n) => Some(*n as f64),
        Bson::Int64(n) => Some(*n as f64),
        Bson::Double(n) => Some(*n),
        _ => None,
    }
}

/// `value` as text for a type that takes a number or the text of one.
fn digits(value: &Bson) -> Option<String> {
    match value {
        Bson::String(text) => Some(text.trim().to_string()),
        Bson::Int32(n) => Some(n.to_string()),
        Bson::Int64(n) => Some(n.to_string()),
        Bson::Double(n) => Some(n.to_string()),
        _ => None,
    }
}

/// The value a type's name and arguments stand for. `None` is an unknown name.
fn typed(name: &str, args: &[Bson]) -> Option<Result<Bson, String>> {
    let cannot = || format!("{name} cannot hold this value.");
    let one = || match args {
        [value] => digits(value).ok_or_else(cannot),
        _ => Err(format!("{name} needs one value.")),
    };
    Some(match name {
        "ObjectId" => match args {
            [] => Ok(Bson::ObjectId(ObjectId::new())),
            [Bson::String(hex)] if hex.len() == 24 => ObjectId::parse_str(hex)
                .map(Bson::ObjectId)
                .map_err(|_| "an ObjectId needs 24 hexadecimal digits.".into()),
            _ => Err("an ObjectId needs 24 hexadecimal digits.".into()),
        },
        "ISODate" | "Date" => match args {
            [] => Ok(Bson::DateTime(DateTime::now())),
            [Bson::String(text)] => date(text, name == "ISODate").map(Bson::DateTime),
            [Bson::DateTime(at)] => Ok(Bson::DateTime(*at)),
            [value] => number(value).map(|ms| Bson::DateTime(DateTime::from_millis(ms as i64))).ok_or_else(cannot),
            _ => Err("write this date as text, such as \"2026-12-30T10:00:00Z\".".into()),
        },
        "NumberLong" | "Long" => one().and_then(|n| n.parse().map(Bson::Int64).map_err(|_| cannot())),
        "NumberInt" | "Int32" => one().and_then(|n| n.parse().map(Bson::Int32).map_err(|_| cannot())),
        "NumberDouble" | "Double" => one().and_then(|n| n.parse().map(Bson::Double).map_err(|_| cannot())),
        "NumberDecimal" | "Decimal128" => {
            one().and_then(|n| Decimal128::from_str(&n).map(Bson::Decimal128).map_err(|_| cannot()))
        }
        "UUID" => match args {
            [Bson::String(text)] => uuid::Uuid::parse_str(text)
                .map_err(|_| cannot())
                .map(|uuid| Bson::Binary(Binary { subtype: BinarySubtype::Uuid, bytes: uuid.as_bytes().to_vec() })),
            _ => Err("UUID needs its value in quotes.".into()),
        },
        "BinData" => match args {
            [Bson::Int32(subtype @ 0..=255), Bson::String(text)] => BASE64_STANDARD
                .decode(text)
                .map_err(|_| cannot())
                .map(|bytes| Bson::Binary(Binary { subtype: BinarySubtype::from(*subtype as u8), bytes })),
            _ => Err("BinData needs a subtype and base64 text.".into()),
        },
        "Timestamp" => {
            let part = |value: &Bson| match value {
                Bson::Int32(n) => u32::try_from(*n).ok(),
                Bson::Int64(n) => u32::try_from(*n).ok(),
                _ => None,
            };
            let parts = match args {
                [time, increment] => part(time).zip(part(increment)),
                [Bson::Document(parts)] => parts.get("t").and_then(part).zip(parts.get("i").and_then(part)),
                _ => None,
            };
            parts
                .map(|(time, increment)| Bson::Timestamp(Timestamp { time, increment }))
                .ok_or_else(|| "Timestamp needs seconds and a counter.".into())
        }
        "MinKey" => Ok(Bson::MinKey),
        "MaxKey" => Ok(Bson::MaxKey),
        _ => return None,
    })
}

/// A date as ISO 8601 writes it, where the seconds or the whole time may be
/// missing. mongosh takes a time without a zone as UTC in `ISODate` and as local
/// time in `Date`, so the second has to say.
fn date(text: &str, utc: bool) -> Result<DateTime, String> {
    let (day, time) = text.trim().split_once(['T', ' ']).unwrap_or((text.trim(), "00:00Z"));
    let zone = time.find(['Z', 'z', '+', '-']);
    if zone.is_none() && !utc {
        return Err("this date needs a time zone, such as a Z at the end.".into());
    }
    if !text.is_ascii() {
        return Err("this is not a date. Write it like \"2026-12-30T10:00:00Z\".".into());
    }
    let (time, zone) = time.split_at(zone.unwrap_or(time.len()));
    let seconds = if time.len() == 5 { ":00" } else { "" };
    let zone = match zone {
        "" | "z" => "Z".to_string(),
        zone if zone.len() == 5 && !zone.contains(':') => format!("{}:{}", &zone[..3], &zone[3..]),
        zone => zone.to_string(),
    };
    DateTime::parse_rfc3339_str(format!("{day}T{time}{seconds}{zone}"))
        .map_err(|_| "this is not a date. Write it like \"2026-12-30T10:00:00Z\".".into())
}

/// Turns extended JSON such as `{ "$oid": "…" }` into the value it stands for.
fn extended(document: Document) -> Result<Bson, String> {
    const TYPES: [&str; 14] = [
        "$oid",
        "$date",
        "$numberLong",
        "$numberInt",
        "$numberDouble",
        "$numberDecimal",
        "$binary",
        "$uuid",
        "$regularExpression",
        "$timestamp",
        "$minKey",
        "$maxKey",
        "$code",
        "$symbol",
    ];
    let Some((kind, value)) = document.iter().next().filter(|(kind, _)| TYPES.contains(&kind.as_str())) else {
        return Ok(Bson::Document(document));
    };
    if let ("$date", Bson::Int32(_) | Bson::Int64(_)) = (kind.as_str(), value) {
        return typed("Date", std::slice::from_ref(value)).expect("a known type");
    }
    let kind = kind.clone();
    let serde_json::Value::Object(json) = Bson::Document(document).into_relaxed_extjson() else {
        unreachable!("a document is an object")
    };
    Bson::try_from(json).map_err(|_| format!("this is not a valid {kind}."))
}

/// A line no longer than this keeps an inner value on it.
const LINE: usize = 60;

/// Writes a document the way [`parse`] reads it.
//
// ponytail: a stored sub-document that looks like extended JSON, such as
// `{ $oid: "…" }`, reads back as the type it looks like, and the retired types
// Undefined and DBPointer read back as documents. Refuse to edit those.
pub fn to_text(document: &Document) -> String {
    let mut text = String::new();
    write_fields(document, 1, &mut text);
    text
}

fn write_fields(document: &Document, indent: usize, text: &mut String) {
    if document.is_empty() {
        return text.push_str("{}");
    }
    text.push_str("{\n");
    for (i, (name, value)) in document.iter().enumerate() {
        text.push_str(if i > 0 { ",\n" } else { "" });
        text.push_str(&"  ".repeat(indent));
        text.push_str(&name_text(name));
        text.push_str(": ");
        write_value(value, indent, text);
    }
    text.push('\n');
    text.push_str(&"  ".repeat(indent - 1));
    text.push('}');
}

fn write_value(value: &Bson, indent: usize, text: &mut String) {
    if let Some(short) = line(value, LINE) {
        return text.push_str(&short);
    }
    match value {
        Bson::Document(inner) => write_fields(inner, indent + 1, text),
        Bson::Array(items) => {
            text.push_str("[\n");
            for (i, item) in items.iter().enumerate() {
                text.push_str(if i > 0 { ",\n" } else { "" });
                text.push_str(&"  ".repeat(indent + 1));
                write_value(item, indent + 1, text);
            }
            text.push('\n');
            text.push_str(&"  ".repeat(indent));
            text.push(']');
        }
        other => text.push_str(&scalar(other)),
    }
}

/// `value` on one line, unless it is a list or document longer than `room`.
fn line(value: &Bson, room: usize) -> Option<String> {
    let (open, close, parts): (_, _, Vec<(Option<&String>, &Bson)>) = match value {
        Bson::Document(inner) if inner.is_empty() => return Some("{}".into()),
        Bson::Document(inner) => ("{ ", " }", inner.iter().map(|(name, value)| (Some(name), value)).collect()),
        Bson::Array(items) => ("[", "]", items.iter().map(|item| (None, item)).collect()),
        other => return Some(scalar(other)),
    };
    let mut text = open.to_string();
    for (i, (name, value)) in parts.into_iter().enumerate() {
        text.push_str(if i > 0 { ", " } else { "" });
        if let Some(name) = name {
            text.push_str(&name_text(name));
            text.push_str(": ");
        }
        text.push_str(&line(value, room.checked_sub(text.len())?)?);
        if text.len() > room {
            return None;
        }
    }
    text.push_str(close);
    Some(text)
}

pub(crate) fn quoted(text: &str) -> String {
    serde_json::Value::from(text).to_string()
}

pub(crate) fn one_line(document: &Document) -> String {
    // A line break in a value is written `\n`.
    to_text(document).lines().map(str::trim).collect::<Vec<_>>().join(" ")
}

pub(crate) fn name_text(name: &str) -> String {
    let plain = name.chars().all(in_name) && !name.is_empty();
    if plain {
        name.to_string()
    } else {
        quoted(name)
    }
}

fn scalar(value: &Bson) -> String {
    match value {
        Bson::String(text) => quoted(text),
        Bson::Boolean(yes) => yes.to_string(),
        Bson::Null => "null".into(),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => format!("NumberLong(\"{n}\")"),
        Bson::Double(n) if n.is_infinite() => format!("{}Infinity", if *n < 0.0 { "-" } else { "" }),
        Bson::Double(n) => format!("{n:?}"),
        Bson::Decimal128(n) => format!("NumberDecimal(\"{n}\")"),
        Bson::ObjectId(id) => format!("ObjectId(\"{id}\")"),
        Bson::DateTime(at) => match at.try_to_rfc3339_string() {
            Ok(text) => format!("ISODate(\"{text}\")"),
            Err(_) => format!("Date({})", at.timestamp_millis()),
        },
        Bson::Timestamp(at) => format!("Timestamp({}, {})", at.time, at.increment),
        Bson::MinKey => "MinKey()".into(),
        Bson::MaxKey => "MaxKey()".into(),
        Bson::RegularExpression(Regex { pattern, options }) => {
            if pattern.is_empty() || pattern.starts_with('*') || pattern.contains(['/', '\n', '[', '\\']) {
                format!("RegExp({}, {})", quoted(pattern), quoted(options))
            } else {
                format!("/{pattern}/{options}")
            }
        }
        Bson::Binary(Binary { subtype: BinarySubtype::Uuid, bytes }) if bytes.len() == 16 => {
            format!("UUID(\"{}\")", uuid::Uuid::from_slice(bytes).unwrap_or_default())
        }
        Bson::Binary(Binary { subtype, bytes }) => {
            format!("BinData({}, \"{}\")", u8::from(*subtype), BASE64_STANDARD.encode(bytes))
        }
        other => other.clone().into_canonical_extjson().to_string(),
    }
}
