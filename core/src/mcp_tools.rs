//! What the MCP servers of both apps tell agents, take from them and give back.
//! `fixtures/mcp-tools-golden.json` holds the tools as an agent sees them.

// The derive macro names the crate `schemars`, which rmcp only re-exports.
use rmcp::schemars;
use rmcp::schemars::JsonSchema;
use serde::{Deserialize, Serialize};

/// `connection not found` — the single uniform error for every "this
/// connection/profile isn't visible to MCP" case (unknown id, live
/// connection whose profile isn't opted in, disconnect of a
/// non-session-owned id). Never differs by reason: an agent must not be
/// able to distinguish "no such connection" from "that connection exists
/// but its profile opted out" (spec: "Non-opted profiles: uniform 'not
/// found' — no existence leak").
pub const CONNECTION_NOT_FOUND: &str = "connection not found";

/// `profile not found` — `connect`'s uniform error for an unknown or
/// non-opted-in profile id, same rationale as `CONNECTION_NOT_FOUND`.
pub const PROFILE_NOT_FOUND: &str = "profile not found";

/// `connect`'s refusal for an opted-in profile that signs in through the
/// browser (MONGODB-OIDC, #430). Names the way forward: the user connects in
/// MQLens, and the agent then finds that connection in `list_connections`.
pub const OIDC_LOGIN_REQUIRED: &str = "interactive login required in MQLens: this profile signs in through the browser (MONGODB-OIDC). Ask the user to connect it in MQLens, then use that connection from list_connections.";

/// `find`/`aggregate` output caps (Global Constraints: "result caps default
/// 50 docs / 1 MB with explicit truncation markers") — the safety net on
/// what's actually returned to the agent, independent of `find`'s own MQL
/// `limit` (below), in case individual documents are large.
pub const CAP_MAX_DOCS: usize = 50;
pub const CAP_MAX_BYTES: usize = 1_000_000;

/// `find`'s MQL `limit` bounds (plan: "limit 50 (cap 200)") — how many
/// documents are *requested* from MongoDB, distinct from `CAP_MAX_DOCS`
/// above (what's returned after capping).
pub const DEFAULT_FIND_LIMIT: i64 = 50;
pub const MAX_FIND_LIMIT: i64 = 200;

/// `schema_analysis`'s sample-size default (plan: "sample_size default 100
/// cap 1000") — `analyze_schema_impl` already enforces the cap via
/// `limits::normalize_schema_sample`; this is just the MCP-layer default
/// when the arg is omitted.
pub const DEFAULT_SCHEMA_SAMPLE: i64 = 100;

/// Cap `docs` to at most `max_docs` entries and `max_bytes` total (summed
/// UTF-8 byte length) — the spec's "result caps ... with explicit
/// truncation markers". The first document is always kept even if it alone
/// exceeds `max_bytes`, so a byte-tight cap never turns a non-empty result
/// into an empty one. Returns the capped documents plus `Some` truncation
/// note iff anything was actually dropped.
pub fn cap_results(docs: Vec<String>, max_docs: usize, max_bytes: usize) -> (Vec<String>, Option<String>) {
    let total = docs.len();
    let mut out = Vec::new();
    let mut bytes = 0usize;
    for doc in docs {
        if out.len() >= max_docs {
            break;
        }
        let len = doc.len();
        if !out.is_empty() && bytes + len > max_bytes {
            break;
        }
        bytes += len;
        out.push(doc);
    }
    let truncated = if out.len() < total {
        Some(format!(
            "truncated to {} of {} document{} ({} bytes) — narrow the filter or lower `limit`/`sampleSize` to see more",
            out.len(),
            total,
            if total == 1 { "" } else { "s" },
            bytes
        ))
    } else {
        None
    };
    (out, truncated)
}

/// Re-parse each already-relaxed-EJSON document string back into a
/// `serde_json::Value` so it can be embedded (unescaped) in a JSON envelope
/// — see the module doc comment's EJSON note. Failure here would mean an
/// `_impl` seam produced non-JSON output, which never happens in practice
/// (every seam builds its strings via `serde_json::to_string`), but the
/// `Result` keeps this an explicit error instead of a panic.
pub fn parse_ejson_docs(docs: Vec<String>) -> Result<Vec<serde_json::Value>, String> {
    docs.into_iter()
        .map(|d| serde_json::from_str(&d).map_err(|e| format!("internal error: query result was not valid JSON: {e}")))
        .collect()
}

/// `cap_results` + `parse_ejson_docs` composed — the shared tail of `find`/
/// `aggregate`. Split out (rather than inlined) so the capping-then-parsing
/// wiring is unit-testable with tiny caps, independent of how much data a
/// mock/real connection happens to have available (the bundled mock demo
/// data has far fewer rows than `CAP_MAX_DOCS`, so exercising real
/// truncation end-to-end through `find_impl` isn't possible without a real
/// cluster — see this module's tests for the direct coverage instead).
pub fn cap_and_parse(docs: Vec<String>, max_docs: usize, max_bytes: usize) -> Result<(Vec<serde_json::Value>, Option<String>), String> {
    let (capped, truncated) = cap_results(docs, max_docs, max_bytes);
    Ok((parse_ejson_docs(capped)?, truncated))
}

/// `list_profiles` result element — id/name/color only. Deliberately has no
/// `uri`/`ssh` field at all (not just omitted at the call site): a
/// connection string can never leave via this struct even if a future edit
/// forgets to filter it out, matching `ConnectionMeta`/`ConnectionEntry`'s
/// own "no uri field to leak" guarantee (see `state.rs`).
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ProfileSummary {
    pub id: String,
    pub name: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub color_tag: Option<String>,
}

/// `connect` tool args.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct ConnectArgs {
    /// Id of an MCP-opted-in profile, as returned by `list_profiles`.
    pub profile_id: String,
}

/// `list_databases` args.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct ConnectionIdArgs {
    /// Id returned by `connect` or `list_connections`.
    pub connection_id: String,
}

/// `list_collections` args.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct DatabaseArgs {
    pub connection_id: String,
    pub database: String,
}

/// `list_indexes`/`schema_analysis` args shape (also reused as the base for
/// `find`/`aggregate`/`explain`, which add their own fields below).
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct CollectionArgs {
    pub connection_id: String,
    pub database: String,
    pub collection: String,
}

/// One index merged with its usage stats (`list_indexes`). `size_bytes`/
/// `ops` are `None` for mock connections (no storage engine to report
/// sizes/usage from) and whenever `$indexStats`/`$collStats` fails on a
/// real one (views, very old servers) — `index_stats_impl` already degrades
/// gracefully rather than erroring for those cases.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct IndexWithStats {
    pub name: String,
    pub keys: String,
    pub unique: bool,
    pub sparse: bool,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub expire_after_seconds: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub size_bytes: Option<i64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ops: Option<i64>,
}

/// `find` args.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct FindArgs {
    /// Id returned by `connect` or `list_connections`.
    pub connection_id: String,
    pub database: String,
    pub collection: String,
    /// MQL filter as a JSON object string, e.g. `{"status":"active"}`. Omit for "match all".
    #[serde(default)]
    pub filter: Option<String>,
    /// MQL sort as a JSON object string, e.g. `{"createdAt":-1}`.
    #[serde(default)]
    pub sort: Option<String>,
    /// MQL projection as a JSON object string, e.g. `{"name":1,"_id":0}`.
    #[serde(default)]
    pub projection: Option<String>,
    /// Max documents to fetch from MongoDB. Default 50, hard cap 200. The
    /// response may be truncated further by the output size cap.
    #[serde(default)]
    pub limit: Option<i64>,
    /// Documents to skip before returning results. Default 0.
    #[serde(default)]
    pub skip: Option<i64>,
    /// Also return a total matching-document count (costs an extra query).
    #[serde(default)]
    pub include_count: Option<bool>,
}

/// `find` result envelope.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct FindResult {
    pub documents: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub count: Option<u64>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<String>,
}

/// `""`/whitespace-only -> `"{}"`; anything else passed through as-is —
/// shared by `find`/`explain`'s optional filter/sort/projection args, all
/// of which mean "empty object" the same way.
pub fn non_empty_or_empty_object(s: Option<String>) -> String {
    s.filter(|s| !s.trim().is_empty()).unwrap_or_else(|| "{}".to_string())
}

/// Call-log summary for `find` — namespace + filter size, never the filter's
/// actual contents (same policy `insert_one_summary`/`update_many_summary`/
/// `delete_many_summary`/`create_index_summary` already follow below; `find`
/// previously built its summary inline in `mcp.rs` by interpolating the raw
/// filter JSON text straight into the log, which is exactly the leak those
/// other summaries are careful to avoid). `filter` is already a JSON object
/// *string* (or absent, meaning "match all") — unlike the write tools' typed
/// `serde_json::Value` args, so this measures its byte length directly
/// rather than via `json_byte_len`.
pub fn find_summary(database: &str, collection: &str, filter: Option<&str>) -> String {
    format!("{database}.{collection} find filter_bytes={}", filter.unwrap_or("{}").len())
}

/// Default 50, hard cap 200 (plan: "limit 50 (cap 200)"); a non-positive
/// request falls back to the default rather than being clamped to 1, same
/// shape as `limits::normalize_query_limit`. Pulled out as a pure function
/// so the exact boundary behavior is unit-testable without a connection.
pub fn normalize_find_limit(requested: Option<i64>) -> i64 {
    let requested = requested.unwrap_or(DEFAULT_FIND_LIMIT);
    if requested <= 0 {
        DEFAULT_FIND_LIMIT
    } else {
        requested.min(MAX_FIND_LIMIT)
    }
}

/// `aggregate` args. `pipeline` is a JSON array of stage objects in the
/// schema (not a pre-serialized string) — schemars gives agents a real
/// array-of-objects shape to fill in; this module serializes it back to a
/// string once, for the existing `execute_aggregate_impl(..., pipeline:
/// &str)` seam.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct AggregateArgs {
    pub connection_id: String,
    pub database: String,
    pub collection: String,
    /// Aggregation pipeline as an array of stage objects, e.g.
    /// `[{"$match": {"status": "active"}}, {"$limit": 10}]`. Stages whose
    /// sole key is `$out` or `$merge` are rejected.
    pub pipeline: Vec<serde_json::Value>,
}

/// `aggregate` result envelope.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct AggregateResult {
    pub documents: Vec<serde_json::Value>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub truncated: Option<String>,
}

/// `explain` args — either `find_filter` (find-style explain) or `pipeline`
/// (aggregate-style explain); `pipeline`, if present, wins.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct ExplainArgs {
    pub connection_id: String,
    pub database: String,
    pub collection: String,
    /// MQL filter as a JSON object string (find-style explain). Ignored if `pipeline` is set.
    #[serde(default)]
    pub find_filter: Option<String>,
    /// Aggregation pipeline as an array of stage objects (aggregate-style explain).
    #[serde(default)]
    pub pipeline: Option<Vec<serde_json::Value>>,
}

/// `schema_analysis` args.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct SchemaAnalysisArgs {
    pub connection_id: String,
    pub database: String,
    pub collection: String,
    /// Documents to sample. Default 100, hard cap 1000.
    #[serde(default)]
    pub sample_size: Option<i64>,
}

/// The `_confirm` gate's exact rejection message, identical across every
/// destructive tool (`insert_one`, `update_many`, `delete_many`,
/// `create_index`) — an agent can pattern-match on it once rather than per
/// tool.
pub const CONFIRM_REQUIRED: &str = "Destructive operation blocked: call again with _confirm: true after restating exactly what will be modified.";

/// Shared `_confirm` gate for every destructive tool. Every write-tool impl
/// below calls this *after* `require_mcp_connection` — authorization (does
/// this connection/profile exist and remain opted in?) must be resolved
/// before confirmation, so a non-opted connection id always gets the
/// uniform `CONNECTION_NOT_FOUND` even when `_confirm` is false, never a
/// hint that the operation would otherwise have proceeded.
///
/// `op_desc` names the calling tool for readers of this function and is
/// asserted non-empty in debug builds; it is deliberately NOT interpolated
/// into the returned message — every rejection must be byte-for-byte the
/// same string regardless of which tool or operation triggered it.
pub fn require_confirm(confirm: bool, op_desc: &str) -> Result<(), String> {
    debug_assert!(!op_desc.trim().is_empty(), "op_desc should name the calling tool/operation");
    if confirm {
        Ok(())
    } else {
        Err(CONFIRM_REQUIRED.to_string())
    }
}

/// Byte length of `value` once serialized to JSON — the building block for
/// call-log summaries that mention *size* without ever including
/// document/filter contents (spec: "NEVER document/filter contents beyond
/// the 200-char truncation").
pub fn json_byte_len(value: &serde_json::Value) -> usize {
    serde_json::to_string(value).map(|s| s.len()).unwrap_or(0)
}

/// Best-effort: embed `s` as parsed JSON if it happens to already be valid
/// JSON text (every real-connection id string from `insert_document_impl`
/// is — it's built via `Bson::into_relaxed_extjson().to_string()`), else
/// fall back to embedding it as a JSON string literal (the mock path's
/// literal `"mock-inserted-id"` is not itself valid JSON text — it has no
/// surrounding quotes). Keeps `insert_one`'s result valid JSON either way
/// without re-implementing `insert_document_impl`'s id-rendering.
pub fn embed_json_or_string(s: String) -> serde_json::Value {
    serde_json::from_str(&s).unwrap_or(serde_json::Value::String(s))
}

/// `insert_one` args.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct InsertOneArgs {
    /// Id returned by `connect` or `list_connections`.
    pub connection_id: String,
    pub database: String,
    pub collection: String,
    /// The document to insert, as a JSON object.
    pub document: serde_json::Value,
    /// Must be `true`. Before setting this, restate to the user exactly
    /// what will be inserted (the namespace and a summary of the document)
    /// and get their go-ahead — the call is rejected until then.
    pub _confirm: bool,
}

/// `insert_one` result envelope.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct InsertOneResult {
    pub inserted_id: serde_json::Value,
}

/// Call-log summary for `insert_one` — namespace + document size, never the
/// document's actual contents.
pub fn insert_one_summary(database: &str, collection: &str, document: &serde_json::Value, confirmed: bool) -> String {
    format!("{database}.{collection} insert_one document_bytes={} confirmed={confirmed}", json_byte_len(document))
}

/// `update_many` args.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct UpdateManyArgs {
    pub connection_id: String,
    pub database: String,
    pub collection: String,
    /// MQL filter selecting documents to update, as a JSON object.
    pub filter: serde_json::Value,
    /// Update document using operators (e.g. `{"$set": {"field": "value"}}`).
    /// Bare replacement documents are rejected.
    pub update: serde_json::Value,
    /// Must be `true`; see `insert_one`'s `_confirm` doc.
    pub _confirm: bool,
}

/// `update_many` result envelope. `matched_count` isn't available: the
/// underlying `update_many_impl` seam (`db/documents.rs`) only returns
/// `modified_count` — this tool consumes that seam verbatim rather than
/// duplicating the driver call to recover the matched count too.
#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct UpdateManyResult {
    pub modified_count: u64,
}

pub fn update_many_summary(database: &str, collection: &str, filter: &serde_json::Value, update: &serde_json::Value, confirmed: bool) -> String {
    format!(
        "{database}.{collection} update_many filter_bytes={} update_bytes={} confirmed={confirmed}",
        json_byte_len(filter),
        json_byte_len(update)
    )
}

/// `delete_many` args.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct DeleteManyArgs {
    pub connection_id: String,
    pub database: String,
    pub collection: String,
    /// MQL filter selecting documents to delete, as a JSON object.
    pub filter: serde_json::Value,
    /// Must be `true`; see `insert_one`'s `_confirm` doc.
    pub _confirm: bool,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct DeleteManyResult {
    pub deleted_count: u64,
}

pub fn delete_many_summary(database: &str, collection: &str, filter: &serde_json::Value, confirmed: bool) -> String {
    format!("{database}.{collection} delete_many filter_bytes={} confirmed={confirmed}", json_byte_len(filter))
}

/// `create_index` args.
#[derive(Deserialize, JsonSchema, Debug, Clone)]
pub struct CreateIndexArgs {
    pub connection_id: String,
    pub database: String,
    pub collection: String,
    /// Index key spec as a JSON object, e.g. `{"email": 1}` or
    /// `{"a": 1, "b": -1}`.
    pub keys: serde_json::Value,
    /// Index name. Defaults to MongoDB's own naming convention (each key's
    /// `field_direction` joined by `_`, e.g. `email_1`) when omitted.
    #[serde(default)]
    pub name: Option<String>,
    #[serde(default)]
    pub unique: Option<bool>,
    #[serde(default)]
    pub sparse: Option<bool>,
    /// Must be `true`; see `insert_one`'s `_confirm` doc.
    pub _confirm: bool,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct CreateIndexResult {
    pub name: String,
}

pub fn create_index_summary(
    database: &str,
    collection: &str,
    keys: &serde_json::Value,
    name: Option<&str>,
    unique: bool,
    sparse: bool,
    confirmed: bool,
) -> String {
    format!(
        "{database}.{collection} create_index keys_bytes={} name={} unique={unique} sparse={sparse} confirmed={confirmed}",
        json_byte_len(keys),
        name.unwrap_or("<default>")
    )
}

/// One key's `dir` rendered the way it'd appear in a MongoDB-style default
/// index name: numbers print bare (`1`, `-1`), strings print unquoted
/// (`text`, `2dsphere`), anything else falls back to its JSON rendering.
pub fn index_dir_token(dir: &serde_json::Value) -> String {
    match dir {
        serde_json::Value::String(s) => s.clone(),
        serde_json::Value::Number(n) => n.to_string(),
        other => other.to_string(),
    }
}

/// MongoDB's own default index-name convention: each key's `field_dir`
/// joined by `_` (e.g. `{"a":1,"b":-1}` -> `"a_1_b_-1"`) — mirrors the
/// frontend's `defaultIndexName` (`IndexModal.tsx`) closely enough for an
/// agent-facing default. `keys` must already be a non-empty JSON object;
/// `create_index_impl` itself would reject anything else once it tries to
/// convert `keys` to a BSON document, so failing the same way here (before
/// even reaching the impl) just fails a little earlier when there's no name
/// to fall back to.
pub fn default_index_name(keys: &serde_json::Value) -> Result<String, String> {
    let obj = keys.as_object().ok_or_else(|| "`keys` must be a JSON object, e.g. {\"field\": 1}".to_string())?;
    if obj.is_empty() {
        return Err("`keys` must have at least one field".to_string());
    }
    Ok(obj.iter().map(|(field, dir)| format!("{field}_{}", index_dir_token(dir))).collect::<Vec<_>>().join("_"))
}

/// Truncate `s` to at most `max` `char`s (never splitting a UTF-8
/// boundary), appending `…` when truncated — used to keep every
/// `mcp::log_call` summary within the spec's "≤200 chars".
pub fn truncate_summary(s: &str, max: usize) -> String {
    if s.chars().count() <= max {
        return s.to_string();
    }
    let mut out: String = s.chars().take(max.saturating_sub(1)).collect();
    out.push('…');
    out
}

/// What the server tells a client about how to work with it.
///
/// Each tool already documents itself; what a per-tool description cannot say is
/// the *order*. Agents that skip discovery invent field names, filter on paths
/// that do not exist, and get an empty result they then explain away — so this
/// spells out that the schema and the indexes are readable, and that reading them
/// first is cheaper than guessing.
///
/// Kept factual and short: it is prepended to the client's context on every
/// session, so it earns its tokens by covering the things a model gets wrong
/// unprompted — the opt-in connection model, the result caps, relaxed EJSON, and
/// the confirmation protocol on writes.
pub const AGENT_INSTRUCTIONS: &str = concat!(
    "MQLens embedded MCP server: read and query the MongoDB connections the user has explicitly ",
    "shared with agents.\n\n",

    "WORK IN THIS ORDER. Skipping to a query means guessing field names, and a filter on a field ",
    "that does not exist returns an empty result rather than an error.\n\n",

    "1. `ping` — confirms the server is reachable and your token is valid.\n",
    "2. `list_connections` for connections already live; `list_profiles` for profiles you may open. ",
    "Only profiles the user opted in (Connection Manager -> \"Expose to MCP agents\") appear, and ",
    "connection strings are never returned. If the profile you need is not listed, say so and ask ",
    "the user to opt it in — do not look for another route.\n",
    "3. `connect` with `profile_id` if it is not live yet. It returns {\"connectionId\": ...}; pass that ",
    "value as `connection_id` to every other tool. Tool arguments are snake_case; only the response ",
    "key is camelCase.\n",
    "4. `list_databases`, then `list_collections` — note the type, since a view and a timeseries ",
    "collection do not accept the same operations.\n",
    "5. `schema_analysis` before writing any filter. It samples documents and reports per-field ",
    "types, how many documents actually carry each field, and enum values for low-cardinality ",
    "fields. Use the field names and types it returns; do not assume `_id`, `createdAt` or ",
    "`userId` exist because they usually do.\n",
    "6. `list_indexes` before a query you expect to be large. It reports usage stats, so it also ",
    "tells you which indexes the workload already relies on.\n",
    "7. `find` or `aggregate` to run it.\n",
    "8. `explain` when the result is slow, large, or you are proposing a query the user will keep. ",
    "It reports executionStats: check whether an index was used rather than asserting that one was.\n\n",

    "RESULTS. Documents come back as relaxed EJSON, so an ObjectId reads as {\"$oid\": \"...\"} and ",
    "a date as {\"$date\": \"...\"}; filters you send may use the same form. `find` returns at most ",
    "50 documents or 1MB by default and `limit` itself caps at 200. A non-null `truncated` means ",
    "you are seeing part of the result: narrow the filter or aggregate server-side instead of ",
    "paging through it. Never present a truncated sample as a complete answer, and never compute ",
    "a total by counting the documents you received.\n\n",

    "WRITES. `insert_one`, `update_many`, `delete_many` and `create_index` require ",
    "`_confirm: true`, and before you send it you must tell the user the exact namespace and what ",
    "will change, then get their agreement. A connection the user marked read-only rejects writes ",
    "regardless. `aggregate` refuses $out and $merge. What reaches the user's activity ",
    "log depends on their settings: writes and shell always, reads only at the higher verbosity ",
    "levels, and nothing at all when logging is off. Do not tell the user an operation is recorded — ",
    "you cannot see their settings.\n\n",

    "WHEN SOMETHING IS MISSING. Report what you could not reach and what you would need. Do not ",
    "substitute a different collection, widen a filter to produce output, or describe a query you ",
    "did not run as though you had run it."
);
