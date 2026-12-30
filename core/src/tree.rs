//! A document's fields, one level at a time.

use crate::connect::cell;
use mongodb::bson::{Bson, Document};

#[derive(Debug, Clone, PartialEq)]
pub struct Field {
    pub name: String,
    pub value: String,
    pub kind: &'static str,
    /// Whether there is anything below it.
    pub nested: bool,
}

/// The fields below `path`, which counts its way down from the top.
pub fn fields(document: &Document, path: &[usize]) -> Vec<Field> {
    let Some((first, rest)) = path.split_first() else {
        return document.iter().map(|(name, value)| field(name.clone(), value)).collect();
    };
    let below = rest.iter().try_fold(document.values().nth(*first), |value, ix| {
        Some(match value? {
            Bson::Document(inner) => inner.values().nth(*ix),
            Bson::Array(items) => items.get(*ix),
            _ => None,
        })
    });
    match below.flatten() {
        Some(Bson::Document(inner)) => fields(inner, &[]),
        Some(Bson::Array(items)) => items.iter().enumerate().map(|(ix, value)| field(ix.to_string(), value)).collect(),
        _ => Vec::new(),
    }
}

fn field(name: String, value: &Bson) -> Field {
    let nested = match value {
        Bson::Document(inner) => !inner.is_empty(),
        Bson::Array(items) => !items.is_empty(),
        _ => false,
    };
    Field { name, value: cell(value), kind: kind(value), nested }
}

pub(crate) fn kind(value: &Bson) -> &'static str {
    match value {
        Bson::String(_) => "String",
        Bson::ObjectId(_) => "ObjectId",
        Bson::DateTime(_) => "Date",
        Bson::Document(_) => "Object",
        Bson::Array(_) => "Array",
        Bson::Int32(_) => "Int32",
        Bson::Int64(_) => "Int64",
        Bson::Double(_) => "Double",
        Bson::Decimal128(_) => "Decimal128",
        Bson::Boolean(_) => "Boolean",
        Bson::Null => "Null",
        Bson::Binary(_) => "Binary",
        Bson::RegularExpression(_) => "Regex",
        Bson::Timestamp(_) => "Timestamp",
        Bson::JavaScriptCode(_) | Bson::JavaScriptCodeWithScope(_) => "Code",
        Bson::Symbol(_) => "Symbol",
        Bson::Undefined => "Undefined",
        Bson::MinKey => "MinKey",
        Bson::MaxKey => "MaxKey",
        Bson::DbPointer(_) => "DBPointer",
    }
}
