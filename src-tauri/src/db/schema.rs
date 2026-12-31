//! Collection schema analysis (M6): sample documents and infer per-field types.

use crate::limits::normalize_schema_sample;
use crate::state::LockExt;
use crate::{mock_db, require_real_client, AppState};

pub(crate) use mqlens_core::schema::sample_stage;
pub use mqlens_core::schema::{infer_schema, FieldStat, SchemaReport, TypeCount};

pub async fn analyze_schema_impl(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    sample_size: i64,
) -> Result<String, String> {
    analyze_schema_sampled(state, id, database, collection, sample_size, false).await
}

/// As `analyze_schema_impl`, choosing a random sample or the first documents.
pub async fn analyze_schema_sampled(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    sample_size: i64,
    first: bool,
) -> Result<String, String> {
    let started = std::time::Instant::now();
    let result = analyze_schema_impl_inner(state, id, database, collection, sample_size, first).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        Some(collection),
        "analyze_schema",
        crate::audit::OpClass::ReadOther,
        None,
        started,
        &format!("analyzeSchema {database}.{collection}"),
        None,
        &result,
    );
    result
}

async fn analyze_schema_impl_inner(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    sample_size: i64,
    first: bool,
) -> Result<String, String> {
    let sample_size = normalize_schema_sample(sample_size);
    let is_mock = {
        let mocks = state.mocks.lock_safe()?;
        *mocks
            .get(id)
            .ok_or_else(|| "Connection not found".to_string())?
    };

    let docs: Vec<mongodb::bson::Document> = if is_mock {
        // Mock connections can't aggregate; sample the demo data via find.
        let rows = mock_db::execute_mock_query(database, collection, "", "", sample_size, 0)?;
        let mut out = Vec::with_capacity(rows.len());
        for row in rows {
            let val: serde_json::Value =
                serde_json::from_str(&row).map_err(|e| format!("Mock doc parse error: {}", e))?;
            let doc = mongodb::bson::to_document(&val)
                .map_err(|e| format!("Mock doc conversion error: {}", e))?;
            out.push(doc);
        }
        out
    } else if let Some(conn) = state.server.remote(id)? {
        crate::server::ops::query::sample(state, &conn, database, collection, sample_size, first).await?
    } else {
        let client = require_real_client(state, id)?;
        let coll = client
            .database(database)
            .collection::<mongodb::bson::Document>(collection);
        let pipeline = vec![sample_stage(sample_size, first)];
        let mut cursor = coll
            .aggregate(pipeline)
            .with_type::<mongodb::bson::RawDocumentBuf>()
            .await
            .map_err(|e| format!("Sampling failed: {}", e))?;
        let mut out = Vec::new();
        use futures::stream::StreamExt;
        while let Some(result) = cursor.next().await {
            out.push(crate::db::stored(
                result.map_err(|e| format!("Cursor read error: {}", e))?,
            )?);
        }
        out
    };

    let report = infer_schema(&docs);
    serde_json::to_string(&report).map_err(|e| format!("Serialization error: {}", e))
}
