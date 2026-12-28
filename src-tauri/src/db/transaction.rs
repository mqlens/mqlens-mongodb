//! Multi-document transactions (#213). The UI queues operations and sends them
//! all at once: they run in one transaction that ends, committed or rolled
//! back, before this returns. Nothing is ever left open on the server.

use crate::db::documents::{json_to_bson_document, parse_update};
use crate::write_guard::{guard_writable, WriteOp};
use crate::{connection_is_mock, require_real_client, AppState};
use mongodb::bson::{doc, Document};
use mongodb::error::{Error, TRANSIENT_TRANSACTION_ERROR, UNKNOWN_TRANSACTION_COMMIT_RESULT};
use mongodb::options::UpdateModifications;
use mongodb::{Client, ClientSession, Collection};
use serde::{Deserialize, Serialize};

/// One queued write. Documents, filters and updates are Extended JSON text.
#[derive(Debug, Deserialize, Serialize)]
#[serde(tag = "type", rename_all = "camelCase")]
pub enum TransactionOp {
    Insert { database: String, collection: String, document: String },
    Update { database: String, collection: String, filter: String, update: String, many: bool },
    Delete { database: String, collection: String, filter: String, many: bool },
}

impl TransactionOp {
    fn namespace(&self) -> (&str, &str) {
        match self {
            Self::Insert { database, collection, .. }
            | Self::Update { database, collection, .. }
            | Self::Delete { database, collection, .. } => (database, collection),
        }
    }

    fn write_op(&self) -> WriteOp {
        match self {
            Self::Insert { .. } => WriteOp::Insert,
            Self::Update { many: true, .. } => WriteOp::UpdateMany,
            Self::Update { .. } => WriteOp::ReplaceOne,
            Self::Delete { many: true, .. } => WriteOp::DeleteMany,
            Self::Delete { .. } => WriteOp::DeleteOne,
        }
    }

    fn parse(&self) -> Result<Parsed, String> {
        Ok(match self {
            Self::Insert { document, .. } => Parsed::Insert(json_to_bson_document(document)?),
            Self::Update { filter, update, many, .. } => {
                Parsed::Update(json_to_bson_document(filter)?, parse_update(update)?, *many)
            }
            Self::Delete { filter, many, .. } => Parsed::Delete(json_to_bson_document(filter)?, *many),
        })
    }
}

enum Parsed {
    Insert(Document),
    Update(Document, UpdateModifications, bool),
    Delete(Document, bool),
}

#[derive(Debug, PartialEq, Serialize)]
pub struct OpResult {
    /// Documents the filter matched; 1 for an insert.
    pub matched: u64,
    /// Documents inserted, changed or deleted.
    pub changed: u64,
}

#[derive(Debug, Serialize)]
pub struct OpFailure {
    pub index: usize,
    pub error: String,
}

#[derive(Debug, Serialize)]
pub struct TransactionResult {
    pub committed: bool,
    /// One for each operation that ran, in order.
    pub results: Vec<OpResult>,
    /// The operation that stopped the transaction. Everything was rolled back.
    pub failed: Option<OpFailure>,
}

/// Runs `ops` in one transaction. `commit` false tries them and rolls back.
pub async fn run_transaction_impl(
    state: &AppState,
    id: &str,
    ops: Vec<TransactionOp>,
    commit: bool,
    confirmed: bool,
) -> Result<TransactionResult, String> {
    crate::server::routes::refuse_deferred(state, "run_transaction", &[id])?;
    let started = std::time::Instant::now();
    let result = run_transaction_inner(state, id, &ops, commit, confirmed).await;
    // A rollback is not a failure of the command, but the trail must not read
    // as if the writes were kept.
    let (summary, outcome) = match &result {
        Ok(TransactionResult { failed: Some(f), .. }) => {
            ("transaction rolled back", Err(format!("Operation {}: {}", f.index + 1, f.error)))
        }
        Ok(TransactionResult { committed: true, .. }) => ("transaction committed", Ok(ops.len() as u64)),
        Ok(_) => ("transaction tested and rolled back", Ok(0)),
        Err(e) => ("transaction", Err(e.clone())),
    };
    let same = |part: fn(&TransactionOp) -> &str| {
        let first = ops.first().map(part)?;
        ops.iter().all(|op| part(op) == first).then_some(first)
    };
    crate::audit::maybe_record_result(
        state,
        Some(id),
        same(|op| op.namespace().0),
        same(|op| op.namespace().1),
        "run_transaction",
        crate::audit::OpClass::Write,
        None,
        started,
        &format!("{summary}: {} operation(s)", ops.len()),
        Some(&audit_args(&ops)),
        &outcome,
    );
    result
}

/// The operations for the activity log, their texts as JSON rather than as
/// strings: masking looks for a password field, and one inside an escaped
/// string does not read as one. Text that is not JSON never ran, and is left out.
fn audit_args(ops: &[TransactionOp]) -> String {
    let mut list = serde_json::json!(ops);
    for op in list.as_array_mut().into_iter().flatten() {
        for text in ["document", "filter", "update"] {
            if let Some(value) = op.get_mut(text) {
                *value = value.as_str().and_then(|raw| serde_json::from_str(raw).ok()).unwrap_or_default();
            }
        }
    }
    list.to_string()
}

async fn run_transaction_inner(
    state: &AppState,
    id: &str,
    ops: &[TransactionOp],
    commit: bool,
    confirmed: bool,
) -> Result<TransactionResult, String> {
    guard_writable(state, id, WriteOp::Insert, true)?;
    for op in ops {
        // A test is rolled back, so it has nothing to confirm.
        guard_writable(state, id, op.write_op(), confirmed || !commit)?;
    }
    if ops.is_empty() {
        return Err("Add at least one operation first".into());
    }
    let parsed = ops
        .iter()
        .enumerate()
        .map(|(i, op)| op.parse().map_err(|e| format!("Operation {}: {e}", i + 1)))
        .collect::<Result<Vec<_>, _>>()?;
    if connection_is_mock(state, id)? {
        return Err("Transactions are not supported on mock connections".into());
    }
    let client = require_real_client(state, id)?;
    let _writes = ops
        .iter()
        .map(|op| {
            let (database, collection) = op.namespace();
            crate::namespace_guard::begin_document_write(state, id, database, collection)
        })
        .collect::<Result<Vec<_>, _>>()?;
    let hello = client
        .database("admin")
        .run_command(doc! { "hello": 1 })
        .await
        .map_err(|e| format!("hello failed: {e}"))?;
    if crate::monitoring::classify_topology(&hello) == "standalone" {
        return Err("Transactions need a replica set or a sharded cluster. This is a standalone server.".into());
    }

    let failed = |e: Error| format!("Could not start a transaction: {e}");
    let mut session = client.start_session().await.map_err(failed)?;
    session.start_transaction().await.map_err(failed)?;
    let mut results = Vec::with_capacity(ops.len());
    for (index, (op, parsed)) in ops.iter().zip(parsed).enumerate() {
        match run_op(&client, &mut session, op, parsed).await {
            Ok(result) => results.push(result),
            Err(e) => {
                // Dropping the session would end it too; this does it now.
                let _ = session.abort_transaction().await;
                let mut error = e.to_string();
                if e.contains_label(TRANSIENT_TRANSACTION_ERROR) {
                    error.push_str(" Nothing was changed. This can pass if you run it again.");
                }
                return Ok(TransactionResult { committed: false, results, failed: Some(OpFailure { index, error }) });
            }
        }
    }
    if commit {
        commit_transaction(&mut session).await?;
    } else {
        // The server drops an abandoned transaction by itself, so a failed abort
        // changes nothing about the outcome.
        let _ = session.abort_transaction().await;
    }
    Ok(TransactionResult { committed: commit, results, failed: None })
}

async fn run_op(
    client: &Client,
    session: &mut ClientSession,
    op: &TransactionOp,
    parsed: Parsed,
) -> Result<OpResult, Error> {
    let (database, collection) = op.namespace();
    let coll: Collection<Document> = client.database(database).collection(collection);
    Ok(match parsed {
        Parsed::Insert(document) => {
            coll.insert_one(document).session(session).await?;
            OpResult { matched: 1, changed: 1 }
        }
        Parsed::Update(filter, update, many) => {
            let done = if many {
                coll.update_many(filter, update).session(session).await?
            } else {
                coll.update_one(filter, update).session(session).await?
            };
            OpResult { matched: done.matched_count, changed: done.modified_count }
        }
        Parsed::Delete(filter, many) => {
            let done = if many {
                coll.delete_many(filter).session(session).await?
            } else {
                coll.delete_one(filter).session(session).await?
            };
            OpResult { matched: done.deleted_count, changed: done.deleted_count }
        }
    })
}

/// Committing again is safe: a transaction commits once however often it is
/// asked to. So a commit whose reply was lost is asked for again, and if that
/// never settles the user is told that nobody knows.
async fn commit_transaction(session: &mut ClientSession) -> Result<(), String> {
    let mut tries = 0;
    loop {
        let Err(e) = session.commit_transaction().await else { return Ok(()) };
        tries += 1;
        if !e.contains_label(UNKNOWN_TRANSACTION_COMMIT_RESULT) {
            return Err(format!("The transaction was not committed, and nothing was changed: {e}"));
        }
        if tries == 3 {
            return Err(format!(
                "MongoDB did not confirm whether the transaction was committed. Check your data before running it again. {e}"
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::ConnectionMode;
    use crate::state::ConnectionMeta;
    use crate::write_guard::{CONFIRM_MSG, READ_ONLY_MSG};

    fn mock(mode: ConnectionMode) -> AppState {
        let state = AppState::new();
        state.mocks.lock().unwrap().insert("c".into(), true);
        state.connection_meta.lock().unwrap().insert(
            "c".into(),
            ConnectionMeta { profile_id: "p".into(), name: "c".into(), via_mcp: false, mode },
        );
        state
    }

    fn ops(json: serde_json::Value) -> Vec<TransactionOp> {
        serde_json::from_value(json).unwrap()
    }

    fn delete(many: bool) -> serde_json::Value {
        serde_json::json!({ "type": "delete", "database": "d", "collection": "c", "filter": "{}", "many": many })
    }

    fn update(update: &str) -> serde_json::Value {
        serde_json::json!({ "type": "update", "database": "d", "collection": "c", "filter": "{}", "update": update, "many": false })
    }

    async fn error(state: &AppState, list: serde_json::Value, commit: bool, confirmed: bool) -> String {
        run_transaction_impl(state, "c", ops(list), commit, confirmed).await.unwrap_err()
    }

    #[tokio::test]
    async fn a_read_only_connection_runs_nothing_not_even_a_test() {
        let state = mock(ConnectionMode::ReadOnly);
        for commit in [true, false] {
            assert_eq!(error(&state, serde_json::json!([delete(false)]), commit, true).await, READ_ONLY_MSG);
        }
    }

    #[tokio::test]
    async fn a_commit_that_writes_many_needs_confirming_on_a_safeguarded_connection() {
        let state = mock(ConnectionMode::ConfirmDestructive);
        let many = serde_json::json!([delete(false), delete(true)]);
        assert_eq!(error(&state, many.clone(), true, false).await, CONFIRM_MSG);
        // Confirmed, a test run, or one document at a time: past the guard.
        assert_ne!(error(&state, many.clone(), true, true).await, CONFIRM_MSG);
        assert_ne!(error(&state, many, false, false).await, CONFIRM_MSG);
        assert_ne!(error(&state, serde_json::json!([delete(false)]), true, false).await, CONFIRM_MSG);
    }

    #[tokio::test]
    async fn a_bad_operation_is_named_before_anything_is_sent() {
        let state = mock(ConnectionMode::Normal);
        let bad = error(&state, serde_json::json!([delete(false), update("{\"a\": 1}")]), true, false).await;
        assert!(bad.starts_with("Operation 2: Update must use operators"), "{bad}");
        assert_eq!(error(&state, serde_json::json!([]), true, false).await, "Add at least one operation first");
    }

    #[test]
    fn a_password_is_masked_in_the_activity_log() {
        let list = ops(serde_json::json!([
            { "type": "insert", "database": "d", "collection": "c", "document": "{\"name\":\"Ada\",\"password\":\"hunter2\"}" },
            update("{\"$set\":{\"password\":\"hunter2\"}}"),
            update("not json, hunter2"),
        ]));
        let logged = crate::audit::redact_text(&audit_args(&list));
        assert!(logged.contains("Ada"), "{logged}");
        assert!(!logged.contains("hunter2"), "{logged}");
    }

    #[tokio::test]
    async fn the_sample_connection_says_it_has_no_transactions() {
        let state = mock(ConnectionMode::Normal);
        assert_eq!(
            error(&state, serde_json::json!([delete(false)]), true, false).await,
            "Transactions are not supported on mock connections"
        );
    }
}
