//! Aggregation pipelines: execute and explain. Real-connection-only.

use crate::db::collation::{add_collation, collation_for};
use crate::limits::MAX_AGGREGATE_RESULTS;
use crate::state::LockExt;
use crate::write_guard::{guard_writable, stage_is_disallowed, WriteOp};
use crate::AppState;
use mongodb::action::Action;

/// #188 security review Fix 1 (CRITICAL): `$out`/`$merge` stages write the
/// pipeline's output into a collection — `$out` replaces it outright,
/// `$merge` upserts into it — so this runs the same "drop"-shaped risk as
/// `drop_collection` on a safeguarded connection, yet unlike every other
/// mutating `_impl` it wasn't guarded at all (the MCP `aggregate` tool
/// rejects `$out`/`$merge` outright via the same [`stage_is_disallowed`];
/// the UI path historically ran the pipeline verbatim). Only guard when a
/// write stage is actually present — a pure-read aggregation must keep
/// working on a `read_only` connection, which is why the check runs on the
/// already-parsed `stages_val` up front rather than blanket-guarding every
/// call with `WriteOp::Drop`.
pub async fn execute_aggregate_impl(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    pipeline: &str,
    confirmed: bool,
) -> Result<Vec<String>, String> {
    execute_aggregate_collated(state, id, database, collection, pipeline, confirmed, None).await
}

/// [`execute_aggregate_impl`], comparing strings as `collation` (JSON) does.
#[allow(clippy::too_many_arguments)]
pub async fn execute_aggregate_collated(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    pipeline: &str,
    confirmed: bool,
    collation: Option<&str>,
) -> Result<Vec<String>, String> {
    let started = std::time::Instant::now();
    let result = execute_aggregate_inner(state, id, database, collection, pipeline, confirmed, collation).await;
    let has_write_stage = serde_json::from_str::<serde_json::Value>(pipeline)
        .ok()
        .and_then(|v| v.as_array().cloned())
        .map(|stages| stages.iter().any(crate::write_guard::stage_is_disallowed))
        .unwrap_or(false);
    // A `$out`/`$merge` pipeline is a write and is recorded at every level; a
    // pure-read pipeline is the aggregation activity level B advertises, so it
    // is recorded under its own op with the read class rather than skipped.
    let (op, class, summary) = if has_write_stage {
        (
            "execute_aggregate",
            crate::audit::OpClass::Write,
            format!("aggregate {database}.{collection} ($out/$merge)"),
        )
    } else {
        (
            "execute_aggregate_read",
            crate::audit::OpClass::ReadHigh,
            format!("aggregate {database}.{collection}"),
        )
    };
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        Some(collection),
        op,
        class,
        None,
        started,
        &summary,
        Some(pipeline),
        &result,
    );
    result
}

async fn execute_aggregate_inner(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    pipeline: &str,
    confirmed: bool,
    collation: Option<&str>,
) -> Result<Vec<String>, String> {
    let collation = collation_for(state, id, collation)?;
    // Parse and validate the pipeline (a JSON array of stage documents) up front so a
    // malformed pipeline fails clearly regardless of the connection type.
    let pipeline_val: serde_json::Value = if pipeline.trim().is_empty() {
        serde_json::Value::Array(Vec::new())
    } else {
        serde_json::from_str(pipeline)
            .map_err(|e| format!("Invalid aggregation pipeline JSON: {}", e))?
    };
    let stages_val = pipeline_val
        .as_array()
        .ok_or_else(|| "Aggregation pipeline must be a JSON array of stages".to_string())?;

    // Guard BEFORE any DB work — but only when a stage actually writes.
    // `WriteOp::Drop` is the closest existing shape (it's in
    // `WriteOp::is_destructive`, so `ConfirmDestructive` demands
    // `confirmed`, and `ReadOnly` blocks unconditionally either way).
    if stages_val.iter().any(stage_is_disallowed) {
        guard_writable(state, id, WriteOp::Drop, confirmed)?;
    }

    let mut stages: Vec<mongodb::bson::Document> = Vec::with_capacity(stages_val.len());
    for stage in stages_val {
        let doc = mongodb::bson::to_document(stage)
            .map_err(|e| format!("Invalid aggregation stage: {}", e))?;
        stages.push(doc);
    }

    let is_mock = {
        let mocks = state.mocks.lock_safe()?;
        *mocks
            .get(id)
            .ok_or_else(|| "Connection not found".to_string())?
    };

    if is_mock {
        return Err("Aggregation pipelines are not supported on mock connections".to_string());
    }

    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            let writes = stages_val.iter().any(stage_is_disallowed);
            return crate::server::ops::query::aggregate(
                state, &conn, database, collection, &stages, writes,
            )
            .await;
        }
    };

    let coll = client
        .database(database)
        .collection::<mongodb::bson::Document>(collection);

    let mut cursor = coll
        .aggregate(stages)
        .optional(collation, |aggregate, c| aggregate.collation(c))
        .with_type::<mongodb::bson::RawDocumentBuf>()
        .await
        .map_err(|e| format!("Aggregation failed: {}", e))?;

    let mut results = Vec::new();
    use futures::stream::StreamExt;
    while let Some(result) = cursor.next().await {
        if results.len() >= MAX_AGGREGATE_RESULTS {
            return Err(format!(
                "Aggregation result capped at {} documents — add a $limit stage for larger pipelines",
                MAX_AGGREGATE_RESULTS
            ));
        }
        let doc = crate::db::stored(result.map_err(|e| format!("Cursor read error: {}", e))?)?;
        results.push(crate::db::ui_string(&doc)?);
    }

    Ok(results)
}

/// Explain an entire aggregation pipeline (M1), not just its `$match` stage.
/// Mirrors `execute_aggregate_impl`'s validation and is real-connection-only.
pub async fn explain_aggregate_query_impl(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    pipeline: &str,
) -> Result<String, String> {
    explain_aggregate_query_collated(state, id, database, collection, pipeline, None).await
}

/// [`explain_aggregate_query_impl`], comparing strings as `collation` (JSON) does.
#[allow(clippy::too_many_arguments)]
pub async fn explain_aggregate_query_collated(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    pipeline: &str,
    collation: Option<&str>,
) -> Result<String, String> {
    let started = std::time::Instant::now();
    let result = explain_aggregate_query_impl_inner(state, id, database, collection, pipeline, collation).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        Some(collection),
        "explain_aggregate_query",
        crate::audit::OpClass::ReadHigh,
        None,
        started,
        &format!("explain aggregate {database}.{collection}"),
        Some(pipeline),
        &result,
    );
    result
}

async fn explain_aggregate_query_impl_inner(
    state: &AppState,
    id: &str,
    database: &str,
    collection: &str,
    pipeline: &str,
    collation: Option<&str>,
) -> Result<String, String> {
    collation_for(state, id, collation)?;
    // Parse and validate the pipeline (a JSON array of stage documents) up front.
    let pipeline_val: serde_json::Value = if pipeline.trim().is_empty() {
        serde_json::Value::Array(Vec::new())
    } else {
        serde_json::from_str(pipeline)
            .map_err(|e| format!("Invalid aggregation pipeline JSON: {}", e))?
    };
    let stages_val = pipeline_val
        .as_array()
        .ok_or_else(|| "Aggregation pipeline must be a JSON array of stages".to_string())?;
    let mut stages: Vec<mongodb::bson::Document> = Vec::with_capacity(stages_val.len());
    for stage in stages_val {
        let doc = mongodb::bson::to_document(stage)
            .map_err(|e| format!("Invalid aggregation stage: {}", e))?;
        stages.push(doc);
    }

    let is_mock = {
        let mocks = state.mocks.lock_safe()?;
        *mocks
            .get(id)
            .ok_or_else(|| "Connection not found".to_string())?
    };

    if is_mock {
        return Err("Aggregation explain is not supported on mock connections".to_string());
    }

    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            use crate::server::ops::query::{explain, Explained};
            return explain(
                state,
                &conn,
                database,
                collection,
                Explained::Aggregate(&stages),
            )
            .await;
        }
    };

    let db = client.database(database);
    let mut aggregate = mongodb::bson::doc! {
        "aggregate": collection,
        "pipeline": stages,
        "cursor": {}
    };
    add_collation(&mut aggregate, collation)?;
    let command = mongodb::bson::doc! {
        "explain": aggregate,
        "verbosity": "executionStats"
    };

    let explain_result = db
        .run_command(command)
        .await
        .map_err(|e| format!("Explain failed: {}", e))?;

    let json_val = crate::db::ui_json(&explain_result)?;

    Ok(serde_json::to_string_pretty(&json_val).unwrap())
}
