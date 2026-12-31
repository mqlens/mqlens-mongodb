//! Streaming .xlsx export via rust_xlsxwriter. Scalars map to native Excel
//! cell types; sub-documents/arrays serialize as JSON strings. Column widths
//! are tracked manually so auto-size works without buffering all rows twice.

use super::options::{lookup_path, XlsxAlign, XlsxOptions};
use mongodb::bson::{Bson, Document};
use rust_xlsxwriter::{ExcelDateTime, Format, FormatAlign, Workbook, Worksheet};

const MAX_AUTO_WIDTH: f64 = 60.0;

pub struct XlsxSink {
    workbook: Workbook,
    path: String,
    columns: Vec<String>,
    opts: XlsxOptions,
    next_row: u32,
    /// Max character count seen per column, for auto-size.
    widths: Vec<usize>,
    cell_format: Format,
    date_format: Format,
}

fn alignment(align: XlsxAlign) -> FormatAlign {
    match align {
        XlsxAlign::Left => FormatAlign::Left,
        XlsxAlign::Center => FormatAlign::Center,
        XlsxAlign::Right => FormatAlign::Right,
    }
}

enum Cell {
    Text(String),
    Number(f64),
    Boolean(bool),
    Date(ExcelDateTime),
}

/// Excel's numbers are doubles and its dates begin in 1900, so what would not
/// come out as stored is text.
fn cell(value: &Bson) -> Cell {
    match value {
        Bson::String(s) => Cell::Text(s.clone()),
        Bson::Int32(n) => Cell::Number((*n).into()),
        Bson::Int64(n) if (*n as f64) as i128 == i128::from(*n) => Cell::Number(*n as f64),
        Bson::Int64(n) => Cell::Text(n.to_string()),
        Bson::Double(n) => Cell::Number(*n),
        Bson::Boolean(b) => Cell::Boolean(*b),
        Bson::ObjectId(oid) => Cell::Text(oid.to_hex()),
        Bson::DateTime(dt) => {
            let millis = dt.timestamp_millis();
            match ExcelDateTime::from_timestamp(millis.div_euclid(1000)) {
                Ok(date) => Cell::Date(date),
                Err(_) => Cell::Text(dt.try_to_rfc3339_string().unwrap_or_else(|_| millis.to_string())),
            }
        }
        // Sub-documents, arrays, Decimal128, …: relaxed EJSON.
        other => Cell::Text(other.clone().into_relaxed_extjson().to_string()),
    }
}

impl XlsxSink {
    pub fn new(path: &str, columns: Vec<String>, opts: XlsxOptions) -> Result<XlsxSink, String> {
        let mut workbook = Workbook::new();
        workbook.push_worksheet(Worksheet::new());
        let align = alignment(opts.alignment);
        let cell_format = Format::new().set_align(align);
        let date_format = Format::new()
            .set_align(align)
            .set_num_format("yyyy-mm-dd hh:mm:ss");
        let mut sink = XlsxSink {
            workbook,
            path: path.to_string(),
            widths: columns.iter().map(|c| c.chars().count()).collect(),
            columns,
            opts,
            next_row: 0,
            cell_format,
            date_format,
        };
        if sink.opts.include_headers {
            let mut header = Format::new().set_align(align);
            if sink.opts.bold_headers {
                header = header.set_bold();
            }
            let ws = sink
                .workbook
                .worksheet_from_index(0)
                .map_err(|e| format!("Excel write error: {}", e))?;
            for (col, name) in sink.columns.iter().enumerate() {
                ws.write_string_with_format(0, col as u16, name, &header)
                    .map_err(|e| format!("Excel write error: {}", e))?;
            }
            sink.next_row = 1;
        }
        Ok(sink)
    }

    fn worksheet(&mut self) -> Result<&mut Worksheet, String> {
        self.workbook
            .worksheet_from_index(0)
            .map_err(|e| format!("Excel write error: {}", e))
    }

    pub fn write_row(&mut self, doc: &Document) -> Result<(), String> {
        let row = self.next_row;
        let ws = self
            .workbook
            .worksheet_from_index(0)
            .map_err(|e| format!("Excel write error: {}", e))?;
        for (idx, path) in self.columns.iter().enumerate() {
            let col = idx as u16;
            let (cells, dates) = (&self.cell_format, &self.date_format);
            let (width, written) = match lookup_path(doc, path) {
                None | Some(Bson::Null) => continue,
                Some(value) => match cell(value) {
                    Cell::Text(s) => {
                        let written = ws.write_string_with_format(row, col, &s, cells);
                        (s.chars().count(), written)
                    }
                    Cell::Number(n) => (n.to_string().len(), ws.write_number_with_format(row, col, n, cells)),
                    Cell::Boolean(b) => (5, ws.write_boolean_with_format(row, col, b, cells)),
                    Cell::Date(date) => (19, ws.write_datetime_with_format(row, col, &date, dates)),
                },
            };
            written.map_err(|e| format!("Excel write error: {}", e))?;
            self.widths[idx] = self.widths[idx].max(width);
        }
        self.next_row = row + 1;
        Ok(())
    }

    pub fn finish(mut self) -> Result<(), String> {
        if self.opts.auto_size {
            let widths = self.widths.clone();
            let ws = self.worksheet()?;
            for (idx, chars) in widths.iter().enumerate() {
                let w = ((*chars as f64) + 2.0).min(MAX_AUTO_WIDTH);
                ws.set_column_width(idx as u16, w)
                    .map_err(|e| format!("Excel write error: {}", e))?;
            }
        }
        self.workbook
            .save(&self.path)
            .map_err(|e| format!("Failed to write Excel file: {}", e))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::export::options::XlsxOptions;
    use mongodb::bson::{doc, DateTime};

    #[test]
    fn what_excel_cannot_hold_is_written_as_text() {
        let long_ago = Bson::DateTime(DateTime::parse_rfc3339_str("0001-01-01T00:00:00Z").unwrap());
        let text = |value: Bson| match cell(&value) {
            Cell::Text(text) => Some(text),
            _ => None,
        };
        assert_eq!(text(Bson::Int64(9_007_199_254_740_993)).as_deref(), Some("9007199254740993"));
        assert_eq!(text(long_ago).as_deref(), Some("0001-01-01T00:00:00Z"));
        assert_eq!(text(Bson::Int64(-5)), None);
        assert_eq!(text(Bson::DateTime(DateTime::from_millis(0))), None);
    }

    #[test]
    fn writes_a_valid_xlsx_file_with_rows() {
        let path = std::env::temp_dir().join(format!(
            "mqlens-xlsx-test-{}-{}.xlsx",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_string_lossy().to_string();
        let mut opts = XlsxOptions::default();
        opts.bold_headers = true;
        opts.auto_size = true;

        let mut sink = XlsxSink::new(
            &path_str,
            vec![
                "name".into(),
                "n".into(),
                "ok".into(),
                "when".into(),
                "addr.city".into(),
            ],
            opts,
        )
        .unwrap();
        sink.write_row(&doc! {"name": "Alice", "n": 42i64, "ok": true,
        "when": DateTime::from_millis(0),
        "addr": {"city": "Pune"}})
            .unwrap();
        sink.write_row(&doc! {"name": "Bob"}).unwrap();
        sink.finish().unwrap();

        let bytes = std::fs::read(&path).expect("file exists");
        assert!(bytes.len() > 500, "non-trivial file");
        assert_eq!(&bytes[..2], b"PK", "xlsx is a zip container");
        let _ = std::fs::remove_file(&path);
    }
}
