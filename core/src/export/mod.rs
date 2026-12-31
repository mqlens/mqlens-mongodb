//! Writing documents to a file.

pub mod csv;
pub mod json;
pub mod options;
pub mod xlsx;

use crate::connect::{refusal_of, Connection, Documents, Find};
use crate::files::{on_disk, replacing, Progress};
use crate::pipeline::Pipeline;
use futures::stream::StreamExt;
use mongodb::bson::{doc, Bson, Document, RawDocumentBuf};
use options::{project_document, validate_options, ExportOptions};
use std::collections::HashSet;
use std::path::Path;
use tokio::io::{AsyncWriteExt, BufWriter};

/// How many documents a sample has.
const SAMPLE: usize = 100;
/// After how many documents it tells how far it is.
const STEP: u64 = 100;
const NO_TEXT: &str = "This kind of file has no preview.";

/// Which documents to write.
#[derive(Clone, Debug)]
pub enum Source {
    /// These, which were read already.
    Documents(Vec<Document>),
    /// What the query finds after the first `skip`, and no more than `most`.
    Find {
        query: Find,
        skip: u64,
        most: Option<u64>,
    },
    Pipeline(Pipeline),
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Format {
    Json,
    /// A document on each line.
    JsonLines,
    Bson,
    Csv,
    Excel,
}

impl Format {
    fn is_table(self) -> bool {
        matches!(self, Self::Csv | Self::Excel)
    }
}

#[derive(Clone, Debug)]
pub struct Export {
    pub database: String,
    pub collection: String,
    pub source: Source,
    pub format: Format,
    pub options: ExportOptions,
}

/// The fields of `documents` in the order first seen, each followed by those
/// inside it. Left out is what a path cannot name.
pub fn fields_of(documents: &[Document]) -> Vec<String> {
    fn walk(document: &Document, parent: &str, fields: &mut Vec<String>) {
        for (name, value) in document {
            if name.is_empty() || name.contains('.') || (parent.is_empty() && name.starts_with('$')) {
                continue;
            }
            let path = format!("{parent}{name}");
            let inside = format!("{path}.");
            if !fields.contains(&path) {
                // After the others of the same parent.
                let last =
                    fields.iter().rposition(|field| !parent.is_empty() && format!("{field}.").starts_with(parent));
                fields.insert(last.map_or(fields.len(), |ix| ix + 1), path);
            }
            if let Bson::Document(inner) = value {
                walk(inner, &inside, fields);
            }
        }
    }
    let mut fields = Vec::new();
    documents.iter().for_each(|document| walk(document, "", &mut fields));
    fields
}

/// The top-level fields of documents, in the order first seen.
#[derive(Default)]
struct Columns {
    seen: HashSet<String>,
    names: Vec<String>,
}

impl Columns {
    fn add(&mut self, document: &Document) {
        for name in document.keys() {
            if !self.seen.contains(name) {
                self.seen.insert(name.clone());
                self.names.push(name.clone());
            }
        }
    }
}

/// What makes the bytes of a file from documents, but for Excel's.
struct Writer<'a> {
    format: Format,
    options: &'a ExportOptions,
    columns: Vec<String>,
}

impl Writer<'_> {
    fn head(&self) -> Result<Vec<u8>, String> {
        match self.format {
            Format::Json => Ok(b"[\n".into()),
            Format::Csv if self.options.csv.include_headers && !self.columns.is_empty() => {
                csv::csv_record(&self.columns, &self.options.csv)
            }
            _ => Ok(Vec::new()),
        }
    }

    fn document(&self, document: &Document, first: bool) -> Result<Vec<u8>, String> {
        let chosen = self.options.fields.as_ref().map(|fields| project_document(document, fields));
        let document = chosen.as_ref().unwrap_or(document);
        let json = || json::doc_to_json_string(document, self.options.json_mode);
        match self.format {
            Format::Json if first => Ok(json()?.into()),
            Format::Json => Ok(format!(",\n{}", json()?).into()),
            Format::JsonLines => Ok(format!("{}\n", json()?).into()),
            Format::Bson => mongodb::bson::to_vec(document).map_err(|e| format!("Failed to write a document: {e}")),
            Format::Csv => {
                let cell = |column: &String| csv::csv_cell_value(document, column, &self.options.csv);
                csv::csv_record(&self.columns.iter().map(cell).collect::<Vec<_>>(), &self.options.csv)
            }
            Format::Excel => Err(NO_TEXT.into()),
        }
    }

    fn tail(&self) -> &'static [u8] {
        if self.format == Format::Json {
            b"\n]\n"
        } else {
            b""
        }
    }
}

fn check(format: Format, options: &ExportOptions) -> Result<(), String> {
    validate_options(if format == Format::Csv { "csv" } else { "" }, options)
}

/// What a file with `documents` holds, if that is text.
pub fn text_of(documents: &[Document], format: Format, options: &ExportOptions) -> Result<String, String> {
    check(format, options)?;
    if matches!(format, Format::Bson | Format::Excel) {
        return Err(NO_TEXT.into());
    }
    let mut columns = Columns::default();
    documents.iter().for_each(|document| columns.add(document));
    let writer = Writer { format, options, columns: options.fields.clone().unwrap_or(columns.names) };
    let mut bytes = writer.head()?;
    for (ix, document) in documents.iter().enumerate() {
        bytes.extend(writer.document(document, ix == 0)?);
    }
    bytes.extend(writer.tail());
    String::from_utf8(bytes).map_err(|_| NO_TEXT.into())
}

impl Connection {
    async fn documents(&self, export: &Export, most: Option<u64>) -> Result<Documents, String> {
        let failed = |e| refusal_of("read", "the documents", e);
        // Asked for only where documents come from the server.
        let collection = || {
            let database = self.client()?.database(&export.database);
            Ok::<_, String>(database.collection::<RawDocumentBuf>(&export.collection))
        };
        let found = match &export.source {
            Source::Documents(documents) => {
                return Ok(futures::stream::iter(documents.clone().into_iter().map(Ok)).boxed());
            }
            Source::Find { query, skip, most: wanted } => {
                let mut shown = query.fields.clone();
                if let Some(fields) = export.options.fields.as_ref().filter(|_| shown.is_empty()) {
                    // Whole fields, so nothing else needs to come over.
                    shown.extend(
                        fields
                            .iter()
                            .flat_map(|field| field.split('.').next())
                            .map(|name| (name.into(), Bson::Int32(1))),
                    );
                    if !shown.contains_key("_id") {
                        shown.insert("_id", 0);
                    }
                }
                let most = wanted.into_iter().copied().chain(most).min();
                // To the server, none is no limit.
                if most == Some(0) {
                    return Ok(futures::stream::empty().boxed());
                }
                if let Some(shared) = self.shared() {
                    let (database, collection) = (&export.database, &export.collection);
                    return shared.find(database, collection, &query.filter, &query.sort, &shown, *skip, most).await;
                }
                let collection = collection()?;
                let find = collection.find(query.filter.clone()).sort(query.sort.clone()).projection(shown).skip(*skip);
                match most {
                    Some(most) => find.limit(i64::try_from(most).unwrap_or(i64::MAX)).await,
                    None => find.await,
                }
            }
            Source::Pipeline(pipeline) => {
                if pipeline.writes().is_some() {
                    return Err("This pipeline writes its results, so there is nothing to export.".into());
                }
                let mut stages = pipeline.0.clone();
                stages.extend(most.map(|most| doc! { "$limit": most as i64 }));
                if let Some(shared) = self.shared() {
                    return shared.aggregate(&export.database, &export.collection, stages).await;
                }
                collection()?.aggregate(stages).with_type().await
            }
        };
        // Read as raw documents, as in `first_of`.
        let read = move |raw: Result<RawDocumentBuf, _>| {
            Document::try_from(raw.map_err(failed)?.as_ref()).map_err(|e| format!("Failed to read documents: {e}"))
        };
        Ok(found.map_err(failed)?.map(read).boxed())
    }

    /// The first documents of an export, with all their fields.
    pub async fn export_sample(&self, export: &Export) -> Result<Vec<Document>, String> {
        let whole = Export { options: ExportOptions::default(), ..export.clone() };
        let mut found = self.documents(&whole, Some(SAMPLE as u64)).await?.take(SAMPLE);
        let mut documents = Vec::new();
        while let Some(document) = found.next().await {
            documents.push(document?);
        }
        Ok(documents)
    }

    /// Writes documents to the file at `path`, which stays as it was until all
    /// are there, and gives how many there are.
    pub async fn export(&self, export: &Export, path: &Path, progress: Progress<'_>) -> Result<u64, String> {
        let Export { format, options, .. } = export;
        check(*format, options)?;
        let (file, temporary) = replacing(path)?;
        let mut columns = Columns::default();
        if let Some(fields) = &options.fields {
            columns.names = fields.clone();
        } else if format.is_table() {
            // The last document may have a field that no other has.
            let mut found = self.documents(export, None).await?;
            while let Some(document) = found.next().await {
                columns.add(&document?);
            }
        }
        let columns = columns.names;
        let mut found = self.documents(export, None).await?;
        let mut count = 0;
        let tell = |count| {
            if count % STEP == 0 {
                progress(count);
            }
        };
        let temporary = if *format == Format::Excel {
            drop(file);
            let written = temporary.to_string_lossy().into_owned();
            let mut sheet = xlsx::XlsxSink::new(&written, columns, options.xlsx.clone())?;
            while let Some(document) = found.next().await {
                sheet.write_row(&document?)?;
                count += 1;
                tell(count);
            }
            // The file goes with it, so stopping meanwhile leaves nothing.
            let saved = tokio::task::spawn_blocking(move || sheet.finish().map(|()| temporary));
            saved.await.map_err(|e| format!("Failed to write the file: {e}"))??
        } else {
            let writer = Writer { format: *format, options, columns };
            let mut file = BufWriter::new(file);
            let failed = |e| on_disk(path, e);
            file.write_all(&writer.head()?).await.map_err(failed)?;
            while let Some(document) = found.next().await {
                file.write_all(&writer.document(&document?, count == 0)?).await.map_err(failed)?;
                count += 1;
                tell(count);
            }
            file.write_all(writer.tail()).await.map_err(failed)?;
            file.flush().await.map_err(failed)?;
            temporary
        };
        progress(count);
        temporary.persist(path).map_err(|e| on_disk(path, e.error))?;
        Ok(count)
    }
}
