//! Reading documents from a file or a text, and adding them to a collection.

use crate::connect::{refusal, Connection};
use crate::files::Progress;
use mongodb::bson::{doc, oid::ObjectId, Bson, DateTime, Document, RawDocumentBuf};
use mongodb::error::{ErrorKind, InsertManyError};
use mongodb::Collection;
use serde_json::Value;
use std::collections::HashSet;
use std::fs::File;
use std::io::{BufRead, BufReader, Cursor, Read};
use std::path::{Path, PathBuf};
use tokio::task::spawn_blocking;

/// Where the documents come from.
#[derive(Clone, Debug)]
pub enum Input {
    File(PathBuf),
    Text(String),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    /// A list of documents, or one after another.
    Json,
    /// A table, whatever separates its columns.
    Csv,
    Bson,
}

/// What a column holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Text,
    Number,
    Bool,
    Date,
    ObjectId,
    Json,
}

/// How to read a table.
#[derive(Clone, Debug)]
pub struct Columns {
    pub separator: u8,
    pub quote: u8,
    /// How many lines come before the table.
    pub skip: u64,
    /// Whether the first row has the names.
    pub named: bool,
    pub leave_out_empty: bool,
    /// One for each column, as `preview` gives them.
    pub kinds: Vec<Kind>,
}

impl Default for Columns {
    fn default() -> Self {
        Self { separator: b',', quote: b'"', skip: 0, named: true, leave_out_empty: true, kinds: Vec::new() }
    }
}

#[derive(Clone, Debug)]
pub struct Import {
    pub input: Input,
    pub format: Format,
    pub columns: Columns,
}

#[derive(Debug, Default)]
pub struct Preview {
    /// Of a table, each with what it seems to hold.
    pub columns: Vec<(String, Kind)>,
    /// The first rows of a table.
    pub rows: Vec<Vec<String>>,
    /// The first documents of anything else.
    pub documents: Vec<Document>,
}

/// A value that is not of its column's kind.
#[derive(Clone, Debug, PartialEq)]
pub struct Misfit {
    pub line: u64,
    pub column: String,
    pub value: String,
}

/// What reading all of it shows.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Found {
    pub documents: u64,
    /// How many values stay text, as they are not of their column's kind.
    pub as_text: u64,
    pub first_as_text: Option<Misfit>,
}

/// What to do with a document whose `_id` is in the collection.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Existing {
    Skip,
    Replace,
    Stop,
}

#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Done {
    pub added: u64,
    pub replaced: u64,
    pub skipped: u64,
    pub as_text: u64,
}

/// How many documents go to the server at once, and how many bytes they have.
pub(crate) const BATCH: usize = 500;
pub(crate) const BATCH_BYTES: usize = 16 << 20;
/// How many rows tell what a column holds.
const SAMPLE: usize = 1000;
/// The longest a document is as JSON. A stray quote may hide where it ends.
const LONGEST: usize = 200 << 20;

pub fn format_of(path: &Path) -> Format {
    let ending = path.extension().unwrap_or_default().to_string_lossy().to_lowercase();
    match ending.as_str() {
        "bson" => Format::Bson,
        "csv" | "tsv" | "tab" | "txt" => Format::Csv,
        _ => Format::Json,
    }
}

/// Whether `cell` can be a `kind`.
pub fn fits(cell: &str, kind: Kind) -> bool {
    cell.is_empty() || value_of(cell, kind).is_some()
}

/// What separates the columns of a table with this first line.
fn separator_of(line: &[u8]) -> u8 {
    let count = |mark: &u8| line.iter().filter(|byte| *byte == mark).count();
    // The first of those that are there equally often is the last one here.
    b"|\t;,".iter().copied().max_by_key(count).unwrap_or(b',')
}

/// What `cell` is as a `kind`, if it is one.
fn value_of(cell: &str, kind: Kind) -> Option<Bson> {
    let trimmed = cell.trim();
    match kind {
        Kind::Text => Some(cell.into()),
        // Neither `007` nor what no number can hold exactly.
        Kind::Number => match serde_json::from_str(trimmed) {
            Ok(Value::Number(number)) => match number.as_i64() {
                Some(whole) => Some(whole.into()),
                None if trimmed.contains(['.', 'e', 'E']) => number.as_f64().map(Into::into),
                None => None,
            },
            _ => None,
        },
        Kind::Bool if trimmed.eq_ignore_ascii_case("true") => Some(true.into()),
        Kind::Bool if trimmed.eq_ignore_ascii_case("false") => Some(false.into()),
        Kind::Bool => None,
        Kind::Date => {
            let date = match trimmed.parse() {
                Ok(millis) => Some(DateTime::from_millis(millis)),
                Err(_) => {
                    let full = trimmed.replacen(' ', "T", 1);
                    let ways = [full.clone(), format!("{full}Z"), format!("{full}T00:00:00Z")];
                    ways.iter().find_map(|way| DateTime::parse_rfc3339_str(way).ok())
                }
            };
            date.map(Into::into)
        }
        Kind::ObjectId => ObjectId::parse_str(trimmed).ok().map(Into::into),
        Kind::Json if trimmed.starts_with(['{', '[']) => serde_json::from_str::<Value>(trimmed).ok()?.try_into().ok(),
        Kind::Json => None,
    }
}

const KINDS: [Kind; 5] = [Kind::ObjectId, Kind::Number, Kind::Bool, Kind::Date, Kind::Json];

fn kind_of(cell: &str) -> Kind {
    // An article may be called 12E4, or 0150, which is a date in milliseconds.
    let mut kinds = KINDS.into_iter().filter(|kind| match kind {
        Kind::Number => !cell.contains(['e', 'E']),
        Kind::Date => cell.trim().parse::<i64>().is_err(),
        _ => true,
    });
    kinds.find(|kind| value_of(cell, *kind).is_some()).unwrap_or(Kind::Text)
}

/// Sets the field at `path`. No other path is a part of this one.
fn put(into: &mut Document, path: &str, value: Bson) {
    match path.split_once('.') {
        Some((first, rest)) if !first.is_empty() && !rest.is_empty() => {
            let inner = into.entry(first.into()).or_insert_with(|| Document::new().into());
            if let Bson::Document(inner) = inner {
                put(inner, rest, value);
            }
        }
        _ => {
            into.insert(path, value);
        }
    }
}

type Bytes = BufReader<Box<dyn Read + Send>>;

fn unread(error: impl std::fmt::Display) -> String {
    format!("Failed to read it: {error}")
}

/// The rows of a table, of any length.
struct Rows {
    rows: csv::Reader<Bytes>,
    skipped: u64,
    /// Empty if the first row does not have them.
    names: Vec<String>,
}

impl Rows {
    fn next(&mut self) -> Result<Option<(u64, csv::StringRecord)>, String> {
        let mut row = csv::StringRecord::new();
        let start = self.rows.position().line();
        match self.rows.read_record(&mut row) {
            Ok(false) => Ok(None),
            Ok(true) => {
                let line = row.position().map_or(start, |position| position.line());
                Ok(Some((self.skipped + line, row)))
            }
            Err(error) => Err(match error.kind() {
                csv::ErrorKind::Utf8 { .. } => format!(
                    "Line {} is not UTF-8 text. Save the file as UTF-8 and choose it again.",
                    self.skipped + start
                ),
                _ => unread(error),
            }),
        }
    }
}

fn number_names(count: usize) -> Vec<String> {
    (1..=count).map(|ix| format!("column{ix}")).collect()
}

/// Whether one document can have all these.
fn check_names(names: &[String]) -> Result<(), String> {
    let mut all = HashSet::new();
    if let Some(name) = names.iter().find(|name| !all.insert(name.as_str())) {
        return Err(format!("There are two columns named {name}."));
    }
    for name in names {
        for (dot, _) in name.match_indices('.') {
            if let Some(outer) = all.get(&name[..dot]) {
                return Err(format!("The columns {outer} and {name} cannot both be in one document."));
            }
        }
    }
    Ok(())
}

/// Where in a JSON text the next byte is, outside of documents.
#[derive(PartialEq)]
enum Place {
    Start,
    Between,
    List,
    End,
}

/// Finds where each document of a JSON text starts and ends.
struct Json {
    bytes: Bytes,
    line: u64,
    place: Place,
}

impl Json {
    fn byte(&mut self) -> Result<Option<u8>, String> {
        let byte = self.bytes.fill_buf().map_err(unread)?.first().copied();
        if byte.is_some() {
            self.bytes.consume(1);
        }
        self.line += (byte == Some(b'\n')) as u64;
        Ok(byte)
    }

    /// The next document, and the line where it starts.
    fn next(&mut self) -> Result<Option<(u64, Vec<u8>)>, String> {
        loop {
            let line = self.line;
            let problem = match (self.byte()?, &self.place) {
                (None, Place::List) => "The list has no end.",
                (None, _) => return Ok(None),
                (Some(byte), _) if byte.is_ascii_whitespace() => continue,
                (Some(_), Place::End) => "There is more after the end of the list.",
                (Some(b','), Place::List) => continue,
                (Some(b']'), Place::List) => {
                    self.place = Place::End;
                    continue;
                }
                (Some(b'['), Place::Start) => {
                    self.place = Place::List;
                    continue;
                }
                (Some(b'{'), _) => {
                    if self.place == Place::Start {
                        self.place = Place::Between;
                    }
                    return Ok(Some((line, self.rest(line)?)));
                }
                _ => "A document has to start with {.",
            };
            return Err(format!("Line {line}: {problem}"));
        }
    }

    /// Reads on until the document that starts in `line` ends.
    fn rest(&mut self, line: u64) -> Result<Vec<u8>, String> {
        let mut text = vec![b'{'];
        let (mut depth, mut quoted, mut escaped) = (1, false, false);
        while depth > 0 {
            let byte = self.byte()?.filter(|_| text.len() < LONGEST);
            let byte = byte.ok_or_else(|| format!("Line {line}: This document has no end."))?;
            text.push(byte);
            match byte {
                _ if escaped => escaped = false,
                b'\\' if quoted => escaped = true,
                b'"' => quoted = !quoted,
                b'{' if !quoted => depth += 1,
                b'}' if !quoted => depth -= 1,
                _ => {}
            }
        }
        Ok(text)
    }
}

fn read_json(line: u64, text: &[u8]) -> Result<Document, String> {
    let value: Value = serde_json::from_slice(text).map_err(|error| {
        let problem = error.to_string();
        let problem = problem.split(" at line ").next().unwrap_or_default();
        format!("Line {}: {problem}", line + error.line().max(1) as u64 - 1)
    })?;
    match value.try_into() {
        Ok(Bson::Document(document)) => Ok(document),
        Ok(_) => Err(format!("Line {line}: This is a value and not a document.")),
        Err(error) => Err(format!("Line {line}: {error}")),
    }
}

fn read_bson(bytes: &mut Bytes) -> Option<Document> {
    let mut document = vec![0; 4];
    bytes.read_exact(&mut document).ok()?;
    let length = i32::from_le_bytes(document[..].try_into().ok()?);
    // The server stores 16 MB, and a little more for itself.
    if !(5..=17 << 20).contains(&length) {
        return None;
    }
    document.resize(length as usize, 0);
    bytes.read_exact(&mut document[4..]).ok()?;
    let raw = RawDocumentBuf::from_bytes(document).ok()?;
    Document::try_from(raw.as_ref()).ok()
}

enum From {
    Json(Json),
    Table { rows: Rows, columns: Vec<(String, Kind)>, leave_out_empty: bool },
    Bson { bytes: Bytes, read: u64 },
}

/// Reads one document after another.
pub struct Reader {
    from: From,
    as_text: u64,
    first_as_text: Option<Misfit>,
}

impl Reader {
    pub fn next_document(&mut self) -> Result<Option<Document>, String> {
        match &mut self.from {
            From::Json(json) => json.next()?.map(|(line, text)| read_json(line, &text)).transpose(),
            From::Bson { bytes, read } => {
                if bytes.fill_buf().map_err(unread)?.is_empty() {
                    return Ok(None);
                }
                *read += 1;
                let document = read_bson(bytes);
                document.map(Some).ok_or_else(|| format!("Document {read} is broken, or this is not a BSON file."))
            }
            From::Table { rows, columns, leave_out_empty } => {
                while let Some((line, row)) = rows.next()? {
                    if row.iter().skip(columns.len()).any(|cell| !cell.is_empty()) {
                        return Err(format!("Line {line} has more values than there are columns."));
                    }
                    if *leave_out_empty && row.iter().all(str::is_empty) {
                        continue;
                    }
                    let mut document = Document::new();
                    for (ix, (name, kind)) in columns.iter().enumerate() {
                        let cell = row.get(ix).unwrap_or_default();
                        let value = match value_of(cell, *kind) {
                            _ if cell.is_empty() && *leave_out_empty => continue,
                            Some(value) => value,
                            None if cell.is_empty() => Bson::Null,
                            None => {
                                self.as_text += 1;
                                self.first_as_text.get_or_insert_with(|| Misfit {
                                    line,
                                    column: name.clone(),
                                    value: cell.into(),
                                });
                                cell.into()
                            }
                        };
                        put(&mut document, name, value);
                    }
                    return Ok(Some(document));
                }
                Ok(None)
            }
        }
    }

    /// The next documents to write together, and why there are no more.
    fn batch(&mut self) -> (Vec<RawDocumentBuf>, Option<Result<(), String>>) {
        let (mut batch, mut bytes) = (Vec::new(), 0);
        while batch.len() < BATCH && bytes < BATCH_BYTES {
            let raw = match self.next_document() {
                Ok(Some(document)) => RawDocumentBuf::from_document(&document).map_err(|error| error.to_string()),
                Ok(None) => return (batch, Some(Ok(()))),
                Err(error) => Err(error),
            };
            match raw {
                Ok(raw) => {
                    bytes += raw.as_bytes().len();
                    batch.push(raw);
                }
                Err(error) => return (batch, Some(Err(error))),
            }
        }
        (batch, None)
    }
}

impl Import {
    fn bytes(&self) -> Result<Bytes, String> {
        let from: Box<dyn Read + Send> = match &self.input {
            Input::File(path) => Box::new(File::open(path).map_err(unread)?),
            Input::Text(text) => Box::new(Cursor::new(text.clone())),
        };
        let mut bytes = BufReader::with_capacity(1 << 16, from);
        if self.format != Format::Bson && bytes.fill_buf().map_err(unread)?.starts_with(b"\xef\xbb\xbf") {
            bytes.consume(3);
        }
        Ok(bytes)
    }

    /// Reads on from where the table starts.
    fn table(&self) -> Result<Bytes, String> {
        let mut bytes = self.bytes()?;
        for _ in 0..self.columns.skip {
            bytes.skip_until(b'\n').map_err(unread)?;
        }
        Ok(bytes)
    }

    /// What seems to separate the columns of this table.
    pub fn separator(&self) -> Result<u8, String> {
        let mut line = Vec::new();
        self.table()?.take(1 << 16).read_until(b'\n', &mut line).map_err(unread)?;
        Ok(separator_of(&line))
    }

    fn rows(&self) -> Result<Rows, String> {
        let columns = &self.columns;
        let bytes = self.table()?;
        let rows = csv::ReaderBuilder::new()
            .has_headers(false)
            .flexible(true)
            .delimiter(columns.separator)
            .quote(columns.quote)
            .from_reader(bytes);
        let mut rows = Rows { rows, skipped: columns.skip, names: Vec::new() };
        if columns.named {
            let (_, names) = rows.next()?.ok_or("There is nothing in it.")?;
            let names = names.iter().enumerate();
            let names = names.map(|(ix, name)| match name.trim() {
                "" => format!("column{}", ix + 1),
                name => name.into(),
            });
            rows.names = names.collect();
            check_names(&rows.names)?;
        }
        Ok(rows)
    }

    pub fn open(&self) -> Result<Reader, String> {
        let from = match self.format {
            Format::Json => From::Json(Json { bytes: self.bytes()?, line: 1, place: Place::Start }),
            Format::Bson => From::Bson { bytes: self.bytes()?, read: 0 },
            Format::Csv => {
                let rows = self.rows()?;
                let kinds = &self.columns.kinds;
                let names = match self.columns.named {
                    true => rows.names.clone(),
                    false => number_names(kinds.len()),
                };
                if names.len() != kinds.len() {
                    return Err("The file has other columns now. Choose it again.".into());
                }
                let columns = names.into_iter().zip(kinds.iter().copied()).collect();
                From::Table { rows, columns, leave_out_empty: self.columns.leave_out_empty }
            }
        };
        Ok(Reader { from, as_text: 0, first_as_text: None })
    }

    /// Reads the first `most`, and tells what each column seems to hold.
    pub fn preview(&self, most: usize) -> Result<Preview, String> {
        let mut preview = Preview::default();
        if self.format != Format::Csv {
            let mut reader = self.open()?;
            while preview.documents.len() < most {
                match reader.next_document() {
                    Ok(Some(document)) => preview.documents.push(document),
                    Err(error) if preview.documents.is_empty() => return Err(error),
                    // `check` tells what is wrong further down.
                    _ => break,
                }
            }
            return Ok(preview);
        }
        let mut rows = self.rows()?;
        let mut sample = Vec::new();
        while sample.len() < SAMPLE.max(most) {
            match rows.next()? {
                Some((_, row)) => sample.push(row),
                None => break,
            }
        }
        let names = match self.columns.named {
            true => rows.names,
            false => number_names(sample.iter().map(|row| row.len()).max().unwrap_or(0)),
        };
        let kind = |ix| {
            let cells = sample.iter().filter_map(|row| row.get(ix)).filter(|cell| !cell.is_empty());
            let cells: Vec<_> = cells.map(|cell| (kind_of(cell), cell)).collect();
            let of = |kind| cells.iter().filter(|cell| cell.0 == kind).count();
            // Some words in between stay text, but 0150 makes others codes too.
            let is = |kind| {
                of(kind) * 10 >= cells.len().max(1) * 9
                    && cells.iter().all(|cell| cell.0 == kind || !cell.1.contains(|c: char| c.is_ascii_digit()))
            };
            KINDS.into_iter().find(|kind| is(*kind)).unwrap_or(Kind::Text)
        };
        preview.columns = names.into_iter().enumerate().map(|(ix, name)| (name, kind(ix))).collect();
        let cells = |row: &csv::StringRecord| row.iter().map(str::to_string).collect();
        preview.rows = sample.iter().take(most).map(cells).collect();
        Ok(preview)
    }

    /// Reads all of it, as long as `tell`, which gets how many there are so
    /// far, wants more.
    pub fn check(&self, tell: &dyn Fn(u64) -> bool) -> Result<Found, String> {
        let mut reader = self.open()?;
        let mut documents = 0;
        while reader.next_document()?.is_some() {
            documents += 1;
            if documents % 5000 == 0 && !tell(documents) {
                break;
            }
        }
        Ok(Found { documents, as_text: reader.as_text, first_as_text: reader.first_as_text })
    }
}

/// Adds `documents`, and to `done` what became of them.
pub(crate) async fn add(
    collection: &Collection<RawDocumentBuf>,
    documents: &[RawDocumentBuf],
    existing: Existing,
    done: &mut Done,
) -> Result<(), String> {
    let stops = existing == Existing::Stop;
    let Err(error) = collection.insert_many(documents).ordered(stops).await else {
        done.added += documents.len() as u64;
        return Ok(());
    };
    let errors = match error.kind.as_ref() {
        ErrorKind::InsertMany(InsertManyError { write_errors: Some(errors), .. }) if !errors.is_empty() => errors,
        _ => return Err(refusal("add", error)),
    };
    done.added += match stops {
        true => errors[0].index,
        false => documents.len() - errors.len(),
    } as u64;
    // Only the server knows which ids are the same: 7.0 is 7.
    for error in errors {
        let document = &documents[error.index];
        let id = document.get("_id").ok().flatten().and_then(|id| Bson::try_from(id).ok());
        let same = match &id {
            Some(id) if error.code == 11000 => {
                error.message.contains(" index: _id_ ")
                    || collection.find_one(doc! { "_id": id }).await.is_ok_and(|found| found.is_some())
            }
            _ => false,
        };
        let id = id.unwrap_or(Bson::Null);
        match existing {
            _ if !same => return Err(format!("The server refused this: {}.", error.message.trim_end_matches('.'))),
            Existing::Stop => return Err(format!("A document with the _id {id} is there already.")),
            Existing::Skip => done.skipped += 1,
            // ponytail: one after another, as the same id may come twice.
            Existing::Replace => {
                let replaced = collection.replace_one(doc! { "_id": id }, document).await;
                replaced.map_err(|error| refusal("replace", error))?;
                done.replaced += 1;
            }
        }
    }
    Ok(())
}

impl Connection {
    /// Adds all documents of `import`. What was written before it fails or is
    /// stopped stays. `confirmed` as in `update_many`, to replace documents.
    pub async fn import(
        &self,
        database: &str,
        collection: &str,
        import: &Import,
        existing: Existing,
        confirmed: bool,
        progress: Progress<'_>,
    ) -> Result<Done, String> {
        self.may_at_once(confirmed || existing != Existing::Replace)?;
        let collection = self.writable(database, collection)?;
        let import = import.clone();
        let mut reader = spawn_blocking(move || import.open()).await.map_err(unread)??;
        let mut done = Done::default();
        let mut read = 0;
        loop {
            let (batch, end);
            (reader, (batch, end)) = spawn_blocking(move || {
                let batch = reader.batch();
                (reader, batch)
            })
            .await
            .map_err(unread)?;
            let mut end = end;
            if !batch.is_empty() {
                let added = add(&collection, &batch, existing, &mut done).await;
                read += batch.len() as u64;
                progress(read);
                end = added.err().map(Err).or(end);
            }
            done.as_text = reader.as_text;
            match end {
                None => {}
                Some(Ok(())) => return Ok(done),
                Some(Err(error)) => {
                    let before = match done.added + done.replaced {
                        0 => "Nothing was imported.".into(),
                        1 => "1 document was imported before that.".into(),
                        count => format!("{count} documents were imported before that."),
                    };
                    return Err(format!("{error} {before}"));
                }
            }
        }
    }
}
