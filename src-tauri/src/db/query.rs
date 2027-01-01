//! Find-style queries: execute, count, and explain MQL filters.

use crate::db::collation::{add_collation, collation_for};
use crate::limits::normalize_query_limit;
use crate::state::LockExt;
use crate::{mock_db, AppState};
use mongodb::action::Action;

pub async fn execute_mql_query_impl(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
    sort: &str,
    projection: &str,
    limit: i64,
    skip: i64,
) -> Result<Vec<String>, String> {
    execute_mql_query_collated(state, id, database, collection, filter, sort, projection, limit, skip, None).await
}

/// [`execute_mql_query_impl`], comparing strings as `collation` (JSON) does.
#[allow(clippy::too_many_arguments)]
pub async fn execute_mql_query_collated(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
    sort: &str,
    projection: &str,
    limit: i64,
    skip: i64,
    collation: Option<&str>,
) -> Result<Vec<String>, String> {
    let started = std::time::Instant::now();
    let result = execute_mql_query_inner(state, id, database, collection, filter, sort, projection, limit, skip, collation)
    .await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        Some(collection),
        "execute_mql_query",
        crate::audit::OpClass::ReadHigh,
        None,
        started,
        &format!("find {database}.{collection}"),
        Some(filter),
        &result,
    );
    return result;
}

/// The whole document History keeps of a write, read as stored so it can be
/// written as [`crate::db::documents::history_json`] says. `as_bson` gives the
/// document's own bytes in base64 instead: text cannot tell a sub-document that
/// imitates an Extended JSON type from that type.
pub async fn read_document_impl(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
    as_bson: bool,
) -> Result<Option<String>, String> {
    let started = std::time::Instant::now();
    let result = read_document_inner(state, id, database, collection, filter, as_bson).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        Some(collection),
        "read_document",
        crate::audit::OpClass::ReadHigh,
        None,
        started,
        &format!("find {database}.{collection}"),
        Some(filter),
        &result,
    );
    result
}

async fn read_document_inner(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
    as_bson: bool,
) -> Result<Option<String>, String> {
    let is_mock = *state
        .mocks
        .lock_safe()?
        .get(id)
        .ok_or_else(|| "Connection not found".to_string())?;
    if is_mock {
        let rows = mock_db::execute_mock_query(database, collection, filter, "{}", 1, 0)?;
        return Ok(rows.into_iter().next());
    }
    let filter_val: serde_json::Value =
        serde_json::from_str(filter).map_err(|e| format!("Invalid MQL filter JSON: {}", e))?;
    let (filter_doc, _) = find_documents(&filter_val, &serde_json::Value::Null)?;
    let found = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client
            .database(database)
            .collection::<mongodb::bson::RawDocumentBuf>(collection)
            .find_one(filter_doc)
            .await
            .map_err(|e| format!("Failed to read document: {}", e))?
            .map(crate::db::stored)
            .transpose()?,
        crate::server::remote::Route::Remote(conn) => {
            let query = crate::server::ops::query::Find {
                database,
                collection,
                filter: &filter_doc,
                sort: None,
                projection: None,
                limit: 1,
                skip: 0,
            };
            crate::server::ops::query::find_documents(state, &conn, query)
                .await?
                .into_iter()
                .next()
        }
    };
    if as_bson {
        use base64::Engine as _;
        let bytes = found.map(|doc| mongodb::bson::RawDocumentBuf::from_document(&doc)).transpose().map_err(|e| e.to_string())?;
        return Ok(bytes.map(|raw| base64::engine::general_purpose::STANDARD.encode(raw.as_bytes())));
    }
    found.as_ref().map(crate::db::documents::history_json).transpose()
}

async fn execute_mql_query_inner(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
    sort: &str,
    projection: &str,
    limit: i64,
    skip: i64,
    collation: Option<&str>,
) -> Result<Vec<String>, String> {
    let collation = collation_for(state, id, collation)?;
    // Validate projection JSON up front (applies on the real path; mock ignores fields).
    let projection_doc: Option<mongodb::bson::Document> =
        if projection.trim().is_empty() || projection.trim() == "{}" {
            None
        } else {
            let val: serde_json::Value = serde_json::from_str(projection)
                .map_err(|e| format!("Invalid MQL projection JSON: {}", e))?;
            Some(
                mongodb::bson::to_document(&val)
                    .map_err(|e| format!("BSON conversion error: {}", e))?,
            )
        };

    let is_mock = {
        let mocks = state.mocks.lock_safe()?;
        *mocks
            .get(id)
            .ok_or_else(|| "Connection not found".to_string())?
    };

    if is_mock {
        return mock_db::execute_mock_query(
            database,
            collection,
            filter,
            sort,
            normalize_query_limit(limit),
            skip,
        );
    }

    let filter_val: serde_json::Value = if filter.trim().is_empty() {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(filter).map_err(|e| format!("Invalid MQL filter JSON: {}", e))?
    };

    let sort_val: serde_json::Value = if sort.trim().is_empty() {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(sort).map_err(|e| format!("Invalid MQL sort JSON: {}", e))?
    };

    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            let (filter_doc, sort_doc) = find_documents(&filter_val, &sort_val)?;
            let query = crate::server::ops::query::Find {
                database,
                collection,
                filter: &filter_doc,
                sort: sort_doc.as_ref(),
                projection: projection_doc.as_ref(),
                limit: normalize_query_limit(limit),
                skip,
            };
            return crate::server::ops::query::find(state, &conn, query).await;
        }
    };

    let db = client.database(database);
    let coll = db.collection::<mongodb::bson::RawDocumentBuf>(collection);

    let (filter_doc, sort_doc) = find_documents(&filter_val, &sort_val)?;

    let effective_limit = normalize_query_limit(limit);
    let mut find_builder = coll.find(filter_doc);
    if let Some(sort) = sort_doc {
        find_builder = find_builder.sort(sort);
    }
    if let Some(projection) = projection_doc {
        find_builder = find_builder.projection(projection);
    }
    find_builder = find_builder
        .limit(effective_limit)
        .optional(collation, |find, c| find.collation(c));
    if skip > 0 {
        find_builder = find_builder.skip(skip as u64);
    }

    let mut cursor = find_builder
        .await
        .map_err(|e| format!("Query failed: {}", e))?;

    let mut results = Vec::new();
    use futures::stream::StreamExt;
    while let Some(result) = cursor.next().await {
        let doc = crate::db::stored(result.map_err(|e| format!("Cursor read error: {}", e))?)?;
        results.push(crate::db::ui_string(&doc)?);
    }

    Ok(results)
}

/// The filter and sort a find sends, as BSON. An empty sort is none.
fn find_documents(
    filter_val: &serde_json::Value,
    sort_val: &serde_json::Value,
) -> Result<(mongodb::bson::Document, Option<mongodb::bson::Document>), String> {
    // Convert filter serde_json::Value to BSON Document
    let filter_doc = mongodb::bson::to_document(filter_val)
        .map_err(|e| format!("BSON conversion error: {}", e))?;

    // Convert sort serde_json::Value to BSON Document
    let sort_doc: Option<mongodb::bson::Document> =
        if sort_val.is_object() && !sort_val.as_object().unwrap().is_empty() {
            let doc = mongodb::bson::to_document(sort_val)
                .map_err(|e| format!("BSON conversion error: {}", e))?;
            Some(doc)
        } else {
            None
        };
    Ok((filter_doc, sort_doc))
}

pub async fn count_documents_impl(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
) -> Result<u64, String> {
    count_documents_collated(state, id, database, collection, filter, None).await
}

/// [`count_documents_impl`], comparing strings as `collation` (JSON) does.
#[allow(clippy::too_many_arguments)]
pub async fn count_documents_collated(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
    collation: Option<&str>,
) -> Result<u64, String> {
    let started = std::time::Instant::now();
    let result = count_documents_impl_inner(state, id, database, collection, filter, collation).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        Some(collection),
        "count_documents",
        crate::audit::OpClass::ReadHigh,
        None,
        started,
        &format!("count {database}.{collection}"),
        Some(filter),
        &result,
    );
    result
}

async fn count_documents_impl_inner(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
    collation: Option<&str>,
) -> Result<u64, String> {
    let collation = collation_for(state, id, collation)?;
    let is_mock = {
        let mocks = state.mocks.lock_safe()?;
        *mocks
            .get(id)
            .ok_or_else(|| "Connection not found".to_string())?
    };

    if is_mock {
        return mock_db::count_mock_documents(database, collection, filter);
    }

    let trimmed = filter.trim();
    let is_empty_filter = trimmed.is_empty() || trimmed == "{}";

    let filter_val: serde_json::Value = if is_empty_filter {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(filter).map_err(|e| format!("Invalid MQL filter JSON: {}", e))?
    };
    let filter_doc = mongodb::bson::to_document(&filter_val)
        .map_err(|e| format!("BSON conversion error: {}", e))?;

    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            return crate::server::ops::query::count(
                state,
                &conn,
                database,
                collection,
                &filter_doc,
                is_empty_filter,
            )
            .await
        }
    };

    let coll = client
        .database(database)
        .collection::<mongodb::bson::Document>(collection);

    // Empty filter: use the fast metadata estimate instead of a full scan.
    let count = if is_empty_filter {
        coll.estimated_document_count()
            .await
            .map_err(|e| format!("Failed to estimate document count: {}", e))?
    } else {
        coll.count_documents(filter_doc)
            .optional(collation, |count, c| count.collation(c))
            .await
            .map_err(|e| format!("Count failed: {}", e))?
    };
    Ok(count)
}

pub async fn explain_mql_query_impl(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
) -> Result<String, String> {
    explain_mql_query_collated(state, id, database, collection, filter, None).await
}

/// [`explain_mql_query_impl`], comparing strings as `collation` (JSON) does.
#[allow(clippy::too_many_arguments)]
pub async fn explain_mql_query_collated(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
    collation: Option<&str>,
) -> Result<String, String> {
    let started = std::time::Instant::now();
    let result = explain_mql_query_impl_inner(state, id, database, collection, filter, collation).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        Some(collection),
        "explain_mql_query",
        crate::audit::OpClass::ReadHigh,
        None,
        started,
        &format!("explain find {database}.{collection}"),
        Some(filter),
        &result,
    );
    result
}

async fn explain_mql_query_impl_inner(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    filter: &str,
    collation: Option<&str>,
) -> Result<String, String> {
    collation_for(state, id, collation)?;
    let is_mock = {
        let mocks = state.mocks.lock_safe()?;
        *mocks
            .get(id)
            .ok_or_else(|| "Connection not found".to_string())?
    };

    if is_mock {
        return Ok(mock_db::get_mock_explain(database, collection, filter));
    }

    let filter_val: serde_json::Value = if filter.trim().is_empty() {
        serde_json::Value::Object(serde_json::Map::new())
    } else {
        serde_json::from_str(filter).map_err(|e| format!("Invalid MQL filter JSON: {}", e))?
    };

    let filter_doc = mongodb::bson::to_document(&filter_val)
        .map_err(|e| format!("BSON conversion error: {}", e))?;

    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            use crate::server::ops::query::{explain, Explained};
            return explain(
                state,
                &conn,
                database,
                collection,
                Explained::Find(&filter_doc),
            )
            .await;
        }
    };
    let db = client.database(database);

    let mut find = mongodb::bson::doc! {
        "find": collection,
        "filter": filter_doc
    };
    add_collation(&mut find, collation)?;
    let command = mongodb::bson::doc! {
        "explain": find,
        "verbosity": "executionStats"
    };

    let explain_result = db
        .run_command(command)
        .await
        .map_err(|e| format!("Explain failed: {}", e))?;

    let json_val = crate::db::ui_json(&explain_result)?;

    Ok(serde_json::to_string_pretty(&json_val).unwrap())
}
