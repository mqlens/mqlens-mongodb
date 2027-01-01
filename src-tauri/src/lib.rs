use mongodb::{options::ClientOptions, Client};
use serde::Serialize;
use serde_json;
use std::process::Stdio;
use std::sync::Arc;
use std::time::{Duration, Instant};
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt};
use tokio::process::{Child, Command as TokioCommand};
use tokio::sync::{mpsc, Mutex as AsyncMutex};
use uuid::Uuid;

pub mod limits;
pub mod ai;
pub mod ai_providers;
pub mod audit;
#[cfg(test)]
mod command_coverage;
pub mod change_streams;
pub mod chats;
pub mod connections;
pub mod discover;
mod driver_client;
mod db;
pub mod durable;
pub mod mcp;
pub mod mcp_tools;
pub(crate) mod mock_db;
pub mod monitoring;
pub mod path_env;
pub mod queries;
pub(crate) mod server;
pub mod ssh_tunnel;
mod namespace_guard;
mod state;
pub mod toolsetup;
pub mod updater;
mod vault;
#[cfg_attr(not(target_os = "macos"), allow(dead_code))]
mod app_menu;
mod window;
mod windows;
mod workspace;
mod write_guard;
pub mod biometric;
pub mod oidc;
pub mod oidc_login;
pub mod oidc_cache;
pub use db::aggregate::{
    execute_aggregate_collated, execute_aggregate_impl, explain_aggregate_query_collated,
    explain_aggregate_query_impl,
};
pub use db::ddl::{
    create_collection_impl, create_view_impl, drop_collection_impl, drop_database_impl,
    rename_collection_impl, rename_database_impl, DatabaseRenameResult, CollectionValidation,
    get_collection_options_impl, set_validator_impl,
};
pub use db::documents::{
    delete_document_impl, delete_many_collated, delete_many_impl, import_documents_impl, insert_document_impl,
    json_to_bson_document, parse_json_array_docs, update_document_impl, update_many_collated, update_many_impl,
    ImportResult,
};
pub use db::export::{
    format_current_docs_impl, preview_export_impl, sample_export_fields_impl,
    start_collection_export_impl, start_filtered_export_impl,
};
pub use db::gridfs::{
    delete_gridfs_file_impl, download_gridfs_file_impl, list_gridfs_files_impl,
    upload_gridfs_file_impl, GridFsFileInfo, GridFsTransferProgress,
};
pub use db::import::{preview_import_impl, start_import_task_impl};
pub use db::mongotools::{
    browse_dump_folder_impl, resolve_conn_uri, start_dump_task_impl, start_restore_task_impl,
    DumpTree, ToolInfo, ToolsStatus,
};
pub use db::metadata::{
    create_index_impl, delete_index_impl, list_collections_impl, list_databases_impl,
    list_indexes_impl,
};
pub use db::stats::{db_stats_impl, coll_stats_impl, index_stats_impl};
pub use db::query::{
    count_documents_collated, count_documents_impl, execute_mql_query_collated,
    execute_mql_query_impl, explain_mql_query_collated, explain_mql_query_impl,
};
pub use db::schema::{analyze_schema_impl, infer_schema, FieldStat, SchemaReport, TypeCount};
pub use db::users::{
    create_role_impl, create_user_impl, drop_role_impl, drop_user_impl, grant_roles_impl,
    list_custom_roles_impl, list_roles_impl, list_users_impl, revoke_roles_impl, update_role_impl,
    update_user_impl, CustomRole, MongoUser, Privilege, RoleInfo, RoleSpec,
};
pub use db::version::get_mongodb_version_impl;
pub use db::copy::{preflight_copy_impl, start_collection_copy_impl, start_database_copy_impl, CopyTargetRef};
pub use biometric::{decode_and_verify_key, encode_key, BiometricStatus};
pub use state::{AppState, ConnectionEntry, ConnectionMeta, ConnectionsChangedPayload, LockExt};
pub use window::target_window_size;
#[cfg(test)]
mod tests;
#[cfg(test)]
mod integration_tests;

/// Connect + server-selection timeout for the main (non-test) connection path.
const MAIN_CONNECT_TIMEOUT_SECS: u64 = 10;

/// Apply the main-path connect/server-selection timeouts to client options,
/// filling in the 10s default only where the URI did not already specify one
/// (so user-supplied `connectTimeoutMS`/`serverSelectionTimeoutMS` win).
pub fn apply_main_timeouts(opts: &mut mongodb::options::ClientOptions) {
    if opts.connect_timeout.is_none() {
        opts.connect_timeout = Some(std::time::Duration::from_secs(MAIN_CONNECT_TIMEOUT_SECS));
    }
    if opts.server_selection_timeout.is_none() {
        opts.server_selection_timeout =
            Some(std::time::Duration::from_secs(MAIN_CONNECT_TIMEOUT_SECS));
    }
}

/// Sample this app's CPU% and resident memory — the main process plus descendant
/// processes (WebView/renderer helpers). CPU is a delta since the previous sample.
pub fn resource_usage_impl(state: &AppState) -> ResourceUsage {
    use crate::limits::RESOURCE_TREE_REFRESH_SECS;
    use std::collections::HashSet;

    let pid = match sysinfo::get_current_pid() {
        Ok(pid) => pid,
        Err(_) => {
            return ResourceUsage {
                cpu_percent: 0.0,
                memory_bytes: 0,
            }
        }
    };
    let mut sys = state.sys.lock().unwrap_or_else(|p| p.into_inner());

    let rebuild_tree = {
        let pids = state.resource_pids.lock().unwrap_or_else(|p| p.into_inner());
        let tree_at = state.resource_tree_at.lock().unwrap_or_else(|p| p.into_inner());
        pids.is_empty() || tree_at.elapsed().as_secs() >= RESOURCE_TREE_REFRESH_SECS
    };

    // Only memory + CPU are read below. The default refresh kind would also
    // collect disk usage, exe paths, and (Linux) one entry per THREAD via
    // with_tasks — and with remove_dead_processes=false the retained System
    // kept every process/thread that ever existed, growing RSS without bound
    // on busy hosts (issue #165). Refresh minimally and always purge the dead.
    let refresh_kind = sysinfo::ProcessRefreshKind::nothing().with_memory().with_cpu();

    if rebuild_tree {
        sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::All, true, refresh_kind);
        let mut tree: HashSet<sysinfo::Pid> = HashSet::new();
        tree.insert(pid);
        loop {
            let mut added = false;
            for (cpid, proc_) in sys.processes() {
                if !tree.contains(cpid) {
                    if let Some(parent) = proc_.parent() {
                        if tree.contains(&parent) {
                            tree.insert(*cpid);
                            added = true;
                        }
                    }
                }
            }
            if !added {
                break;
            }
        }
        *state.resource_pids.lock().unwrap_or_else(|p| p.into_inner()) =
            tree.iter().copied().collect();
        *state
            .resource_tree_at
            .lock()
            .unwrap_or_else(|p| p.into_inner()) = Instant::now();
    } else {
        let pids = state.resource_pids.lock().unwrap_or_else(|p| p.into_inner());
        if !pids.is_empty() {
            sys.refresh_processes_specifics(sysinfo::ProcessesToUpdate::Some(&pids), true, refresh_kind);
        }
    }

    let pids = state.resource_pids.lock().unwrap_or_else(|p| p.into_inner());
    let mut memory_bytes: u64 = 0;
    let mut cpu_percent: f32 = 0.0;
    for p in pids.iter() {
        if let Some(proc_) = sys.process(*p) {
            memory_bytes += proc_.memory();
            cpu_percent += proc_.cpu_usage();
        }
    }
    ResourceUsage {
        cpu_percent,
        memory_bytes,
    }
}

#[derive(Clone)]
enum MongoshStream {
    Stdout,
    Stderr,
}

struct MongoshLine {
    stream: MongoshStream,
    text: String,
}

pub struct MongoshSession {
    pub connection_id: String,
    stdin: AsyncMutex<Box<dyn AsyncWrite + Send + Unpin>>,
    output: AsyncMutex<mpsc::UnboundedReceiver<MongoshLine>>,
    child: AsyncMutex<MongoshProcess>,
    command_lock: AsyncMutex<()>,
    /// The markers of the command before this one. A line ending in one of
    /// them is that command's echo arriving late — after its caller gave up
    /// on it — and not this command's output. Matched exactly: a script that
    /// prints something merely resembling a marker is printing output.
    stale_markers: AsyncMutex<Vec<String>>,
}

/// What a session's mongosh runs as: a child of this app, or a shell on the
/// MQLens Server the connection goes through.
enum MongoshProcess {
    Local(Child),
    Remote(server::ops::shell::RemoteShell),
}

impl MongoshSession {
    /// A session over a shell's pipes, its output read as lines.
    fn new<O, E>(
        connection_id: &str,
        stdin: Box<dyn AsyncWrite + Send + Unpin>,
        stdout: O,
        stderr: E,
        process: MongoshProcess,
    ) -> Self
    where
        O: AsyncRead + Unpin + Send + 'static,
        E: AsyncRead + Unpin + Send + 'static,
    {
        let (sender, receiver) = mpsc::unbounded_channel();
        spawn_mongosh_reader(stdout, MongoshStream::Stdout, sender.clone());
        spawn_mongosh_reader(stderr, MongoshStream::Stderr, sender);
        MongoshSession {
            connection_id: connection_id.to_string(),
            stdin: AsyncMutex::new(stdin),
            output: AsyncMutex::new(receiver),
            child: AsyncMutex::new(process),
            command_lock: AsyncMutex::new(()),
            stale_markers: AsyncMutex::new(Vec::new()),
        }
    }

    /// Why the shell ended, when it said: a server shell's stream error.
    async fn failure(&self) -> Option<String> {
        match &*self.child.lock().await {
            MongoshProcess::Remote(shell) => shell.failure(),
            MongoshProcess::Local(_) => None,
        }
    }

    /// `error`, for a shell that has gone, with the reason it gave if any.
    async fn closed(&self, error: String) -> String {
        match self.failure().await {
            Some(reason) => format!("mongosh session closed: {reason}"),
            None => error,
        }
    }
}

#[derive(Serialize, Clone)]
pub struct ResourceUsage {
    // Process CPU usage as reported by the OS (can exceed 100% across cores).
    pub cpu_percent: f32,
    // Resident set size of this process, in bytes.
    pub memory_bytes: u64,
}

#[derive(Serialize, Clone)]
pub struct AgentDetection {
    pub id: String,
    pub binary: String,
    pub available: bool,
    pub version: String,
}

#[derive(Serialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CopyFailure {
    pub collection: String,
    pub error: String,
}

#[derive(Serialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct CopySummary {
    pub collections_copied: u64,
    pub documents_copied: u64,
    pub documents_skipped: u64,
    pub indexes_created: u64,
    pub skipped: Vec<String>,
    pub failed: Vec<CopyFailure>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TaskInfo {
    pub id: String,
    pub kind: String,
    pub label: String,
    pub status: String,
    pub processed: u64,
    pub total: Option<u64>,
    pub message: String,
    pub path: Option<String>,
    pub error: Option<String>,
    pub created_at_ms: u64,
    pub finished_at_ms: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub sub_label: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items_processed: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub items_total: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub summary: Option<CopySummary>,
}

/// Probe each local agent's binary with `--version` (short, blocking). NotFound -> not available.
pub fn detect_local_agents_impl() -> Vec<AgentDetection> {
    let agents = [
        ("claude-code", "claude"),
        ("codex", "codex"),
        ("cursor", "cursor-agent"),
        ("antigravity", "antigravity"),
    ];
    agents
        .iter()
        .map(|(id, binary)| {
            let result = std::process::Command::new(binary).arg("--version").output();
            match result {
                Ok(out) => {
                    let text = if !out.stdout.is_empty() {
                        String::from_utf8_lossy(&out.stdout)
                    } else {
                        String::from_utf8_lossy(&out.stderr)
                    };
                    let version = text.lines().next().unwrap_or("").trim().to_string();
                    AgentDetection {
                        id: id.to_string(),
                        binary: binary.to_string(),
                        available: true,
                        version,
                    }
                }
                Err(_) => AgentDetection {
                    id: id.to_string(),
                    binary: binary.to_string(),
                    available: false,
                    version: String::new(),
                },
            }
        })
        .collect()
}

#[tauri::command]
async fn detect_local_agents() -> Result<Vec<AgentDetection>, String> {
    Ok(detect_local_agents_impl())
}

#[derive(Serialize, Clone)]
pub struct CollectionInfo {
    pub name: String,
    // "collection" | "view" | "timeseries" — lets the UI separate views/buckets/system.
    #[serde(rename = "type")]
    pub collection_type: String,
}

#[derive(Serialize, Clone, Default)]
pub struct IndexInfo {
    pub name: String,
    // The real key pattern serialized as a JSON string, preserving field order and
    // direction/type values (1, -1, "2dsphere", "text", "hashed", ...).
    pub keys: String,
    pub unique: bool,
    pub sparse: bool,
    // Left out when absent, so a plain index's payload stays as it was.
    #[serde(rename = "expireAfterSeconds", skip_serializing_if = "Option::is_none")]
    pub expire_after_seconds: Option<i64>,
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub hidden: bool,
    // The filter as a JSON string, written as `keys` is.
    #[serde(rename = "partialFilterExpression", skip_serializing_if = "Option::is_none")]
    pub partial_filter_expression: Option<String>,
    // The whole index document as relaxed Extended JSON, every option in it:
    // what a rebuild recreates. A server before API version 5 sends none.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub spec: Option<String>,
}

#[derive(Serialize, Debug)]
pub struct MongoshCommandOutput {
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

#[derive(Serialize)]
pub struct MongoshSessionInfo {
    pub session_id: String,
    pub stdout: Vec<String>,
    pub stderr: Vec<String>,
}

/// Prefix of every completion marker this process has ever printed into a
/// session. Any line carrying it that is not the marker being waited for was
/// left behind by an earlier command and must not be shown as output.
const MONGOSH_MARKER_PREFIX: &str = "__MQLENS_DONE_";

/// Is this newline-less tail mongosh's prompt?
///
/// Asked only of a chunk's tail — bytes with no newline after them. That is
/// the framing that identifies a prompt: mongosh writes it and then waits for
/// input on the same line, so it is the one thing the process writes without
/// a newline. A script's output is newline-terminated, so it never ends a
/// chunk this way except mid-line, and the shape check below is only there to
/// keep a half-received output line from being taken for a prompt.
///
/// Nothing else is ever judged by shape. A complete line is output, whatever
/// it looks like: `print("ready> ")` and `print("test> hello")` both come
/// through untouched. And a prompt the OS delivered in the same read as the
/// output before it is left glued on — rare, cosmetic, and the only safe
/// choice, since prompt bytes and identical script bytes cannot be told apart
/// once they share a line. The completion protocol does not need them told
/// apart: it matches its markers by suffix (see `marker_line_kind`).
pub(crate) fn tail_is_mongosh_prompt(tail: &str) -> bool {
    tail == "| " || (tail.len() <= 200 && tail.ends_with("> ") && tail.trim_end() != ">")
}

/// Take every complete output line out of `buf`.
///
/// A line reader on mongosh's stdout was subtly wrong: the REPL writes its
/// prompt with no newline after it, so a `lines()` reader never saw the prompt
/// as a line. It sat in the buffer until the NEXT output arrived and was glued
/// to the front of it — the console showed `test> hello` — and a prompt with
/// nothing after it, which is exactly what a REPL waiting for input produces,
/// was never delivered at all.
///
/// Whatever is left in `buf` afterwards has no newline yet. It may be a prompt
/// or the front of an output line the pipe split; `absorb_mongosh_chunk` is
/// where that is decided, and only once the next bytes say which. `\r\n` is
/// folded to `\n`; partial UTF-8 stays until the rest of it arrives.
pub(crate) fn take_mongosh_lines(buf: &mut Vec<u8>) -> Vec<String> {
    let mut lines = Vec::new();
    while let Some(end) = buf.iter().position(|&b| b == b'\n') {
        let raw: Vec<u8> = buf.drain(..=end).collect();
        let mut text = String::from_utf8_lossy(&raw[..raw.len() - 1]).into_owned();
        if text.ends_with('\r') {
            text.pop();
        }
        lines.push(text);
    }
    lines
}

/// Add a chunk from the pipe to `pending` and return the complete lines.
///
/// The decision about a prompt-shaped tail is made HERE, on the next chunk,
/// and not when the tail arrives. `AsyncRead::read` returns whatever the pipe
/// has, at any boundary; `print("ready> ")` can be delivered as `ready> ` and
/// then `\n`, and judged on its own the first part is indistinguishable from a
/// prompt. The next bytes settle it: if they begin with the newline, the tail
/// was the front of an output line and is kept; if they begin with anything
/// else, nothing continues a line that way except the REPL writing what comes
/// after a prompt, so the tail was a prompt and is dropped.
///
/// What this cannot tell apart, stated plainly: an output line the pipe split
/// immediately after a `> ` in the middle of it — `foo> ` then `bar\n`. That
/// needs a boundary at exactly that point and text following it that is not a
/// newline; it is strictly narrower than the case above, and there is no
/// framing that resolves it, because the bytes are identical to a prompt
/// followed by output. The completion protocol does not depend on either
/// reading — markers are matched by suffix — so it costs a line of output in
/// a rare case, never a hang.
pub(crate) fn absorb_mongosh_chunk(pending: &mut Vec<u8>, chunk: &[u8]) -> Vec<String> {
    // A chunk that opens with a line ending — `\n`, or the `\r` of a `\r\n` —
    // is finishing the pending line, so what is pending was output, however
    // prompt-shaped. Only output that starts something new proves the pending
    // text was a prompt.
    if !matches!(chunk.first(), Some(b'\n') | Some(b'\r')) {
        if let Ok(tail) = std::str::from_utf8(pending) {
            if tail_is_mongosh_prompt(tail) {
                pending.clear();
            }
        }
    }
    pending.extend_from_slice(chunk);
    let lines = take_mongosh_lines(pending);
    // A line still unterminated is bounded as it grows: output that never
    // writes a newline must not grow memory, nor make every chunk rescan it
    // (PR #522 review). The head is what `push_mongosh_line` would keep; the
    // tail is kept too, because the REPL echoes a command's completion marker
    // at the END of whatever line it lands on, and markers match by suffix.
    let head = crate::limits::MAX_MONGOSH_LINE_CHARS * 4;
    let tail = 1024;
    if pending.len() > head + tail {
        pending.drain(head..pending.len() - tail);
    }
    lines
}

fn spawn_mongosh_reader<R>(
    reader: R,
    stream: MongoshStream,
    sender: mpsc::UnboundedSender<MongoshLine>,
) where
    R: AsyncRead + Unpin + Send + 'static,
{
    tokio::spawn(async move {
        let mut reader = reader;
        let mut pending = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let read = match reader.read(&mut chunk).await {
                Ok(0) | Err(_) => break,
                Ok(n) => n,
            };
            for text in absorb_mongosh_chunk(&mut pending, &chunk[..read]) {
                let _ = sender.send(MongoshLine {
                    stream: stream.clone(),
                    text,
                });
            }
        }
        // Whatever the process wrote last without a newline still belongs to
        // someone — unless it is the prompt the REPL was showing when it died,
        // which is nobody's output. The channel closing right after is what
        // tells the reader the session ended.
        let leftover = String::from_utf8_lossy(&pending).into_owned();
        if !leftover.is_empty() && !tail_is_mongosh_prompt(&leftover) {
            let _ = sender.send(MongoshLine { stream, text: leftover });
        }
    });
}

/// Does this line end in one of the previous command's markers?
///
/// Exact markers, matched by suffix — the same rule as for the live ones. A
/// prefix match would have swallowed any output that happened to contain the
/// reserved-looking text, `printjson({ status: "__MQLENS_DONE_pending" })`
/// included; only the two UUID markers an earlier command actually sent can
/// be its echo arriving late.
pub(crate) fn is_stale_marker_line(line: &str, stale: &[String]) -> bool {
    let text = line.trim_end();
    stale.iter().any(|m| text.ends_with(m.as_str()))
}

async fn drain_mongosh_output(session: &MongoshSession) -> MongoshCommandOutput {
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let stale = session.stale_markers.lock().await.clone();
    let mut output = session.output.lock().await;

    loop {
        match tokio::time::timeout(Duration::from_millis(25), output.recv()).await {
            Ok(Some(line)) => {
                // The previous command's markers are not output, here any more
                // than during a command.
                if is_stale_marker_line(&line.text, &stale) {
                    continue;
                }
                match line.stream {
                    MongoshStream::Stdout => push_mongosh_line(&mut stdout, line.text),
                    MongoshStream::Stderr => push_mongosh_line(&mut stderr, line.text),
                }
            }
            _ => break,
        }
    }

    MongoshCommandOutput { stdout, stderr }
}

/// How a command's turn at the REPL ended, read off the marker lines.
///
/// The three outcomes are distinguishable only because of what follows the
/// command on stdin: its own marker, then `.break`, then a second marker.
/// `.break` is the REPL's own command to abandon a half-typed statement — a
/// no-op when nothing is open, so it costs nothing on the happy path — and the
/// second marker prints in every case, which is what makes the first marker's
/// absence meaningful rather than merely silence.
#[derive(Debug, PartialEq)]
pub(crate) enum MongoshCommandEnd {
    /// The marker printed: the script ran to the end, whatever it printed.
    Completed,
    /// The marker never printed and no error mentioned it: an unclosed brace or
    /// bracket left the REPL reading our marker as more of the script, and
    /// `.break` threw the whole thing away. Nothing ran.
    Incomplete,
    /// The marker was swallowed into a statement that then failed to parse. The
    /// REPL reported the SyntaxError itself — it just never got to print.
    SyntaxError,
}

/// Where a line that carries the marker came from: the REPL echoing the marker
/// expression we sent, or a SyntaxError code frame quoting our line back.
///
/// Matched by suffix, not equality. The marker is unique and nothing but the
/// REPL's echo of it ever ends a line with it, so whatever precedes it on the
/// line is a prompt the OS delivered in the same read — `test> __MQLENS_DONE_…__`
/// — and is irrelevant. This is what keeps completion detection from ever
/// depending on prompt recognition, which is heuristic and can lag: the very
/// first prompt of a session can arrive coalesced with the marker of the `use`
/// that starts it, before anything has been seen at all.
///
/// A code frame quoting our line ends with `'`, not the marker:
///
///     > 2 | '__MQLENS_DONE_…__'
///
/// so it is a different kind. With the marker sent as a bare expression that
/// is rare — a string is valid inside most open constructs, so the REPL keeps
/// reading rather than failing — but the REPL can still produce it, and it
/// means the same thing: our line was swallowed into an unclosed statement.
pub(crate) fn marker_line_kind(line: &str, marker: &str) -> Option<MongoshCommandEnd> {
    if !line.contains(marker) {
        return None;
    }
    Some(if line.trim_end().ends_with(marker) {
        MongoshCommandEnd::Completed
    } else {
        MongoshCommandEnd::SyntaxError
    })
}

async fn run_mongosh_command_on_session(
    session: &MongoshSession,
    command: &str,
) -> Result<MongoshCommandOutput, String> {
    let _command_guard = session.command_lock.lock().await;
    run_mongosh_command_locked(session, command).await
}

/// A command on a session whose `command_lock` the caller holds.
async fn run_mongosh_command_locked(
    session: &MongoshSession,
    command: &str,
) -> Result<MongoshCommandOutput, String> {
    let marker = format!("{MONGOSH_MARKER_PREFIX}{}__", Uuid::new_v4().simple());
    let recovered = format!("{MONGOSH_MARKER_PREFIX}{}__", Uuid::new_v4().simple());

    // Whatever the previous command left behind is drained before this one
    // starts; its markers stay known for the rest of this command, in case
    // its echo arrives later still. Then this command's markers take over.
    let _ = drain_mongosh_output(session).await;
    let stale = std::mem::replace(
        &mut *session.stale_markers.lock().await,
        vec![marker.clone(), recovered.clone()],
    );

    // Sent as one write, in this order, and the order is the whole mechanism.
    //
    // The REPL reads a line at a time and only evaluates once a statement is
    // complete. Left open — an unclosed `{`, a `find(` with no `)` — it does not
    // report anything; it reads the next line as more of the same statement,
    // and the next, our marker included, and waits. Every later command the
    // user sends lands in that same buffer. That is what a "timeout" looked
    // like from the outside: twenty seconds of nothing, then an error, then a
    // shell that no longer answers anything.
    //
    // `.break` after the marker is the REPL's own escape from that state. It
    // sits in the pipe behind every line of the script and the marker, so it
    // can only ever discard a statement those lines left open — never one that
    // is merely slow, which is still evaluating and has not read it yet. And
    // when nothing is open it does nothing at all. The second marker prints
    // either way; it is the point at which we can say what happened.
    //
    // The markers are bare string expressions, not `print(...)` calls. The REPL
    // echoes the value of every expression statement itself, and that is not
    // something a script can reach: `print = () => {}` silences `print`, and
    // would have silenced both markers with it, leaving a command that could
    // only end by being stopped. The echo of a string is the bare text.
    let mut script = command.replace("\r\n", "\n");
    if !script.ends_with('\n') {
        script.push('\n');
    }
    script.push_str(&format!("'{marker}'\n.break\n'{recovered}'\n"));
    {
        let mut stdin = session.stdin.lock().await;
        if let Err(e) = stdin.write_all(script.as_bytes()).await {
            return Err(session.closed(format!("Failed to write to mongosh: {}", e)).await);
        }
        if let Err(e) = stdin.flush().await {
            return Err(session.closed(format!("Failed to flush mongosh stdin: {}", e)).await);
        }
    }

    // No deadline. A script takes as long as it takes — an index build, an
    // aggregation over a large collection, a `sleep` — and cutting it off after
    // a fixed twenty seconds did not stop it: mongosh kept running, and its
    // output, marker included, arrived during whatever the user ran next. The
    // wait ends when the REPL says the turn is over, or when the session is
    // gone, which is how the user stops a command they no longer want.
    let mut stdout = Vec::new();
    let mut stderr = Vec::new();
    let mut end = MongoshCommandEnd::Incomplete;
    let mut output = session.output.lock().await;
    loop {
        let line = match output.recv().await {
            Some(line) => line,
            None => return Err(session.closed("mongosh session closed".to_string()).await),
        };
        // Suffix, for the same reason `marker_line_kind` uses one: a prompt
        // delivered in the same read sits in front of it.
        if line.text.trim_end().ends_with(&recovered) {
            break;
        }
        match marker_line_kind(&line.text, &marker) {
            Some(MongoshCommandEnd::Completed) => {
                end = MongoshCommandEnd::Completed;
                continue;
            }
            Some(MongoshCommandEnd::SyntaxError) => {
                // Keep reading: the rest of the error is still coming.
                end = MongoshCommandEnd::SyntaxError;
                continue;
            }
            _ => {}
        }
        if is_stale_marker_line(&line.text, &stale) {
            // The previous command's echo arriving late — its caller gave up on
            // it before the REPL finished. Not this command's output.
            continue;
        }
        match line.stream {
            MongoshStream::Stdout => push_mongosh_line(&mut stdout, line.text),
            MongoshStream::Stderr => push_mongosh_line(&mut stderr, line.text),
        }
    }

    match end {
        MongoshCommandEnd::Completed => Ok(MongoshCommandOutput { stdout, stderr }),
        MongoshCommandEnd::SyntaxError => {
            // The REPL's own report, moved to stderr so it reads as the error it
            // is. The code frame quoted our marker as if it were the script's
            // last line; that line is ours, not the user's, and goes.
            let at = stdout
                .iter()
                .position(|l| l.starts_with("Uncaught"))
                .unwrap_or(stdout.len());
            let error: Vec<String> = stdout.split_off(at);
            stderr.extend(error.into_iter().filter(|l| !l.contains(&marker)));
            Ok(MongoshCommandOutput { stdout, stderr })
        }
        MongoshCommandEnd::Incomplete => {
            // Only the trailing open statement was discarded. The REPL evaluates
            // each statement as soon as it is complete, so anything before it
            // has already run — a script ending in a stray `{` after an insert
            // has done the insert. Saying "nothing ran" would invite the user to
            // run it again. The output that was produced is kept for the same
            // reason: it is the record of what did happen.
            stderr.push(
                "The last statement is incomplete: an unclosed {, [ or ( left mongosh waiting \
                 for more input, so that statement was discarded. Any complete statements \
                 before it have already run."
                    .to_string(),
            );
            Ok(MongoshCommandOutput { stdout, stderr })
        }
    }
}

/// Every line a one-shot script wrote, under the same caps as a session's.
///
/// Reading continues to EOF even once the caps are full: the surplus is
/// discarded rather than kept, but the pipe still has to be drained or the
/// child blocks writing into it and never exits (#359 review).
///
/// Read in fixed chunks rather than with `lines()`, and the line being built is
/// bounded as it grows. `lines()` materialises a whole newline-delimited run
/// before anything can cap it, so a script writing one enormous string with no
/// newline in it — `print` of a huge document, a stack trace on one line — grew
/// memory without limit before `push_mongosh_line` ever saw it (#360 review).
///
/// The bound is in bytes, at four per permitted character, which is the widest
/// UTF-8 encoding: enough that the whole allowed prefix always survives, while
/// the buffer itself can never exceed a fixed size. Bytes past it are dropped
/// until the next newline, and `push_mongosh_line` applies the character cap to
/// what is kept.
async fn read_capped_mongosh_output<R>(reader: Option<R>) -> Vec<String>
where
    R: AsyncRead + Unpin,
{
    let mut lines: Vec<String> = Vec::new();
    let Some(mut reader) = reader else { return lines };
    let max_line_bytes = crate::limits::MAX_MONGOSH_LINE_CHARS * 4;
    let mut chunk = [0u8; 8192];
    let mut pending: Vec<u8> = Vec::new();
    // True once this line has given us everything we are going to keep; the
    // rest of it is read and thrown away so the pipe keeps draining.
    let mut past_the_cap = false;
    loop {
        let read = match reader.read(&mut chunk).await {
            Ok(0) | Err(_) => break,
            Ok(n) => n,
        };
        for &byte in &chunk[..read] {
            if byte == b'\n' {
                let mut line = std::mem::take(&mut pending);
                if line.last() == Some(&b'\r') {
                    line.pop();
                }
                push_mongosh_line(&mut lines, String::from_utf8_lossy(&line).into_owned());
                past_the_cap = false;
            } else if !past_the_cap {
                pending.push(byte);
                past_the_cap = pending.len() >= max_line_bytes;
            }
        }
    }
    // Whatever the script wrote without a trailing newline is still output.
    if !pending.is_empty() {
        push_mongosh_line(&mut lines, String::from_utf8_lossy(&pending).into_owned());
    }
    lines
}

fn push_mongosh_line(lines: &mut Vec<String>, text: String) {
    use crate::limits::{MAX_MONGOSH_LINE_CHARS, MAX_MONGOSH_LINES, MAX_MONGOSH_TOTAL_CHARS};
    if lines.len() >= MAX_MONGOSH_LINES {
        return;
    }
    let trimmed: String = text.chars().take(MAX_MONGOSH_LINE_CHARS).collect();
    let total: usize = lines.iter().map(|l| l.len()).sum::<usize>() + trimmed.len();
    if total > MAX_MONGOSH_TOTAL_CHARS {
        return;
    }
    lines.push(trimmed);
}

fn get_mongosh_session(state: &AppState, session_id: &str) -> Result<Arc<MongoshSession>, String> {
    let sessions = state.mongosh_sessions.lock_safe()?;
    sessions
        .get(session_id)
        .cloned()
        .ok_or_else(|| "mongosh session not found".to_string())
}

/// Connect with no human watching — every caller except the `connect_db`
/// command, the MCP connect tool among them. An OIDC login reached here gets
/// an opener that never opens a browser.
pub async fn connect_db_impl(
    state: &AppState,
    uri: &str,
    ssh: Option<&ssh_tunnel::SshConfig>,
) -> Result<String, String> {
    connect_db_with_oidc_impl(state, uri, ssh, None, None, oidc_login::no_browser_opener()).await
}

/// Connect, running a human MONGODB-OIDC login if the URI asks for one.
///
/// `login_id` is minted by the frontend before it invokes, so it can cancel
/// or reopen the login while this call is still in flight (the connection id
/// is only minted in here, too late for that). Connect streams no phase
/// events: the browser opening is the visible signal. `oidc` carries the
/// profile's allowed hosts, which never go in the URI.
pub async fn connect_db_with_oidc_impl(
    state: &AppState,
    uri: &str,
    ssh: Option<&ssh_tunnel::SshConfig>,
    oidc: Option<&connections::OidcProfileConfig>,
    login_id: Option<String>,
    open: oidc::BrowserOpener,
) -> Result<String, String> {
    connect_db_with_login(state, uri, ssh, oidc_login::HumanLogin::interactive(oidc, login_id, open)).await
}

/// `connect_db_with_oidc_impl`, with the IdP HTTP client injectable so the
/// real-server tests can trust their TEST-ONLY CA.
pub(crate) async fn connect_db_with_login(
    state: &AppState,
    uri: &str,
    ssh: Option<&ssh_tunnel::SshConfig>,
    login: oidc_login::HumanLogin<'_>,
) -> Result<String, String> {
    let connection_id = Uuid::new_v4().to_string();
    if uri.starts_with("mongodb://mock") {
        let mut mocks = state.mocks.lock_safe()?;
        mocks.insert(connection_id.clone(), true);
        return Ok(connection_id);
    }

    // Connect streams no phases, but still records what the login reported,
    // so a failed ping is explained by the login as a locale key rather than
    // the driver's English. The registration is held to the end of the call:
    // dropping it removes the login's entry. The driver's callback keeps its
    // own handle, so reauthentication still works for the client's lifetime
    // (see `oidc_login::LoginRegistration`).
    let report = Arc::new(std::sync::Mutex::new(oidc_login::LoginReport::default()));
    let recorder = report.clone();
    let session = oidc::OidcSession::new(Arc::new(move |phase| {
        if let Ok(mut report) = recorder.lock_safe() {
            report.record(&phase);
        }
    }));
    session.set_cache(login.cache.clone());
    // Registered before the SSH tunnel and `ClientOptions::parse` (which can
    // do SRV and TXT lookups), decided from the string alone: the UI can
    // cancel the moment it has invoked, and a cancel sent during either must
    // reach this session, which the flow then honours before it ever opens
    // a browser.
    let early_login = if oidc_login::uri_requests_oidc(uri) {
        Some(oidc_login::register_login(&state.oidc_sessions, login.login_id.clone(), session.clone())?)
    } else {
        None
    };

    // Through an SSH tunnel the driver sees only 127.0.0.1, so an OIDC
    // login's real host is checked now, before anything opens. The login
    // then goes on with the profile's config minus its custom list.
    let tunnelled_config: connections::OidcProfileConfig;
    let login = if ssh.is_some_and(|cfg| cfg.enabled) && early_login.is_some() {
        tunnelled_config = oidc_login::check_real_host_before_tunnel(uri, login.config)?;
        oidc_login::HumanLogin { config: Some(&tunnelled_config), ..login }
    } else {
        login
    };

    // If an SSH tunnel is configured, open it and rewrite the URI to the local
    // forwarded port before the driver connects.
    let mut effective_uri = uri.to_string();
    let mut tunnel: Option<ssh_tunnel::SshTunnel> = None;
    if let Some(cfg) = ssh {
        if cfg.enabled {
            ssh_tunnel::validate_ssh_uri(uri)?;
            let (target_host, target_port) = ssh_tunnel::extract_target_host_port(uri);
            let t = ssh_tunnel::open_tunnel(cfg, target_host, target_port).await?;
            effective_uri = ssh_tunnel::rewrite_uri_hosts(uri, "127.0.0.1", t.local_port);
            tunnel = Some(t);
        }
    }

    let normalized_uri = connections::normalize_mongodb_uri_options(&effective_uri);
    let mut client_options = ClientOptions::parse(&normalized_uri)
        .await
        .map_err(|e| format!("Failed to parse connection URI: {}", e))?;

    client_options.app_name = Some("MQLens-Engine".to_string());
    apply_main_timeouts(&mut client_options);

    // Read before `login` is handed to the driver's callback, for the
    // embedded shell's own login (see `mongosh_uri_args`).
    let sends_id_token = login.config.is_some_and(|config| config.use_id_token);

    // `uri_requests_oidc` reads the URI the way the driver does, so the two
    // agree; should they ever not, the driver's reading still wins and the
    // login is registered here instead.
    let _login = match early_login {
        Some(registration) => {
            oidc_login::attach_human_login(&mut client_options, login, session.clone())?;
            Some(registration)
        }
        None => oidc_login::prepare_human_login(&mut client_options, &state.oidc_sessions, login, session.clone())?,
    };

    let client = driver_client::new_client(client_options)
        .map_err(|e| format!("Failed to create client: {}", e))?;

    // Verify connection by running a ping command
    let db = client.database("admin");
    db.run_command(mongodb::bson::doc! { "ping": 1 }).await.map_err(|e| {
        match report.lock_safe().ok().and_then(|report| report.ping_failure_key(&e)) {
            Some(key) => key.to_string(),
            None => format!("Database ping failed: {}", e),
        }
    })?;

    {
        let mut connections = state.connections.lock_safe()?;
        connections.insert(connection_id.clone(), client);
    }
    {
        let mut mocks = state.mocks.lock_safe()?;
        mocks.insert(connection_id.clone(), false);
    }
    {
        let mut conn_uris = state.conn_uris.lock_safe()?;
        conn_uris.insert(connection_id.clone(), normalized_uri.clone());
    }
    // Only a connection that actually logs in with MONGODB-OIDC (it holds a
    // registration), and for the shell's flag, whose profile sends the ID token.
    if _login.is_some() {
        state.conn_oidc_sessions.lock_safe()?.insert(connection_id.clone(), session);
        if sends_id_token {
            state.conn_oidc_id_token.lock_safe()?.insert(connection_id.clone());
        }
    }
    if let Some(t) = tunnel {
        let mut tunnels = state.ssh_tunnels.lock_safe()?;
        tunnels.insert(connection_id.clone(), t);
    }

    Ok(connection_id)
}

pub async fn disconnect_db_impl(state: &AppState, id: &str) -> Result<(), String> {
    let sessions_to_stop: Vec<String> = {
        let sessions = state.mongosh_sessions.lock_safe()?;
        sessions
            .iter()
            .filter_map(|(session_id, session)| {
                if session.connection_id == id {
                    Some(session_id.clone())
                } else {
                    None
                }
            })
            .collect()
    };
    for session_id in sessions_to_stop {
        let _ = stop_mongosh_session_impl(state, &session_id).await;
    }

    {
        let mut connections = state.connections.lock_safe()?;
        connections.remove(id);
    }
    {
        let mut mocks = state.mocks.lock_safe()?;
        mocks.remove(id);
    }
    {
        let mut conn_uris = state.conn_uris.lock_safe()?;
        conn_uris.remove(id);
    }
    state.conn_oidc_id_token.lock_safe()?.remove(id);
    state.conn_oidc_sessions.lock_safe()?.remove(id);
    // Tear down the SSH tunnel (if any) — dropping SshTunnel aborts its accept loop.
    {
        let mut tunnels = state.ssh_tunnels.lock_safe()?;
        if let Some(tunnel) = tunnels.remove(id) {
            tunnel.close();
        }
    }
    {
        let mut meta = state.connection_meta.lock_safe()?;
        meta.remove(id);
    }
    state.profile_claims.lock_safe()?.remove(id);
    // A connection made through an MQLens Server has no driver client to
    // drop; what makes it routable goes instead, and its tails with it: a
    // server watch, once open, streams on its own.
    // Forgotten first: a tail starting meanwhile then finds the connection
    // gone, or is installed in time for the sweep.
    let remote = state.server.remote(id)?.is_some();
    state.server.forget_remote(id)?;
    if remote {
        change_streams::stop_streams_on(state, id)?;
    }
    // A human disconnecting (Sidebar's onDisconnect -> this command) an
    // agent-opened connection must also drop it from the MCP server's own
    // `session_connections` bookkeeping (final whole-branch review fix
    // wave) — otherwise a stale id lingers there forever, and a later MCP
    // `disconnect` call for that id would pass `mcp_tools::disconnect_impl`'s
    // session-owned check and try to tear down a connection that's already
    // gone (`crate::disconnect_db_impl` above is idempotent per-map-removal,
    // so that itself wouldn't error, but the stale bookkeeping is exactly
    // the kind of drift Task 4's `session_connections` doc comment says this
    // set should never carry). `mcp_tools::disconnect_impl`'s own path
    // already prunes this set itself, so this is only reached for a
    // human-initiated disconnect of an id that happens to also be
    // session-owned; harmless (and a no-op `remove`) otherwise.
    {
        let mut control = state.mcp.lock_safe()?;
        control.session_connections.remove(id);
    }

    Ok(())
}

/// Insert/replace `id`'s connection metadata (the profile it came from plus
/// a display name) — called by the frontend once a connection succeeds.
/// `AppHandle`-free like `connect_db_impl`/`disconnect_db_impl`: the
/// `connections-changed` broadcast is the `set_connection_meta` command
/// wrapper's job, mirroring `workspace::apply_impl`/`workspace_apply`'s
/// pure-mutation/emit split.
pub fn set_connection_meta_impl(
    state: &AppState,
    id: &str,
    profile_id: &str,
    name: &str,
    via_mcp: bool,
    mode: connections::ConnectionMode,
) -> Result<(), String> {
    let mut meta = state.connection_meta.lock_safe()?;
    meta.insert(id.to_string(), ConnectionMeta { profile_id: profile_id.to_string(), name: name.to_string(), via_mcp, mode });
    Ok(())
}

/// The full current connection list for a `connections-changed` broadcast,
/// sorted by connection id — a `HashMap`'s iteration order is otherwise
/// unspecified, which would make every emitted payload's element order
/// nondeterministic between calls.
pub fn connection_list_impl(state: &AppState) -> Result<Vec<ConnectionEntry>, String> {
    let meta = state.connection_meta.lock_safe()?;
    let mut list: Vec<ConnectionEntry> = meta
        .iter()
        .map(|(id, m)| {
            Ok(ConnectionEntry {
                id: id.clone(),
                profile_id: m.profile_id.clone(),
                name: m.name.clone(),
                via_mcp: m.via_mcp,
                mode: m.mode,
                server: state.server.remote(id)?.map(|conn| conn.info()),
            })
        })
        .collect::<Result<_, String>>()?;
    list.sort_by(|a, b| a.id.cmp(&b.id));
    Ok(list)
}

/// The arguments every mongosh launch for `connection_id` starts with: quiet
/// output, then the connection's URI. mongosh runs its own MONGODB-OIDC login
/// from that URI, which cannot carry the profile's OIDC settings; when this
/// connection's login sends MongoDB the ID token, mongosh is told to do the
/// same (`--oidcIdTokenAsAccessToken`), or MongoDB refuses the shell's login
/// exactly as it refused the access token (#430).
pub fn mongosh_uri_args(state: &AppState, connection_id: &str, uri: &str) -> Result<Vec<String>, String> {
    let mut args = vec!["--quiet".to_string()];
    if state.conn_oidc_id_token.lock_safe()?.contains(connection_id) {
        args.push("--oidcIdTokenAsAccessToken".to_string());
    }
    // The URI the connection actually connected with: it holds a password
    // asked for at connect and never saved, and an SSH tunnel's local address.
    // Mock connections have none, so they keep the one passed in. Like a saved
    // password, it is on mongosh's command line, where `ps` shows it; the
    // tools avoid that with a 0600 `--config` file (`db::mongotools`).
    let uri = db::mongotools::resolve_conn_uri(state, connection_id).unwrap_or_else(|_| uri.to_string());
    args.push(connections::normalize_mongodb_uri_options(&uri));
    Ok(args)
}

/// #188 security review Fix 2 (CRITICAL): mongosh pipes arbitrary free-form
/// commands (`db.dropDatabase()`, `db.coll.deleteMany({})`, …) straight to
/// the driver — there is no per-command `WriteOp` to gate like every other
/// mutating `_impl`, so the only place a `read_only` connection can be kept
/// safe is here, before a shell is ever spawned. `ConfirmDestructive`
/// deliberately falls through unblocked: the shell is a deliberate
/// free-form power-user tool (the mode banner already warns the user), and
/// per-command typed confirmation is impossible for arbitrary shell input —
/// this is a documented v1 limitation, not an oversight. See
/// `write_guard::connection_mode`'s doc comment for why this reads the mode
/// directly instead of going through `guard_writable`.
pub async fn start_mongosh_session_impl(
    state: &AppState,
    connection_id: &str,
    uri: &str,
    database: &str,
    mongosh_path: &str,
    // The window asking for the session, so a start still in flight when that
    // window closes can stop the child it spawned. Empty opts out.
    window_id: &str,
) -> Result<MongoshSessionInfo, String> {
    if write_guard::connection_mode(state, connection_id)? == connections::ConnectionMode::ReadOnly
    {
        return Err(write_guard::READ_ONLY_MSG.to_string());
    }

    // Through an MQLens Server, mongosh runs there; no URI or local binary.
    if let Some(conn) = state.server.remote(connection_id)? {
        let shell = server::ops::shell::open(state, &conn).await?;
        let session = MongoshSession::new(
            connection_id,
            Box::new(shell.stdin),
            shell.stdout,
            shell.stderr,
            MongoshProcess::Remote(shell.process),
        );
        return register_and_prime_session(state, session, database, window_id).await;
    }

    let is_mock = {
        let mocks = state.mocks.lock_safe()?;
        *mocks
            .get(connection_id)
            .ok_or_else(|| "Connection not found".to_string())?
    };

    if is_mock || uri.starts_with("mongodb://mock") {
        return Err("External mongosh sessions require a real MongoDB URI".to_string());
    }

    let executable = if mongosh_path.trim().is_empty() {
        "mongosh"
    } else {
        mongosh_path.trim()
    };

    let mut child = TokioCommand::new(executable)
        .args(mongosh_uri_args(state, connection_id, uri)?)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .map_err(|e| format!("Failed to start mongosh: {}", e))?;

    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "Failed to open mongosh stdin".to_string())?;
    let stdout = child
        .stdout
        .take()
        .ok_or_else(|| "Failed to open mongosh stdout".to_string())?;
    let stderr = child
        .stderr
        .take()
        .ok_or_else(|| "Failed to open mongosh stderr".to_string())?;
    let session = MongoshSession::new(
        connection_id,
        Box::new(stdin),
        stdout,
        stderr,
        MongoshProcess::Local(child),
    );
    register_and_prime_session(state, session, database, window_id).await
}

/// Makes a started shell this app's: registered where stopping and the close
/// sweeps find it, then switched to the tab's database.
async fn register_and_prime_session(
    state: &AppState,
    session: MongoshSession,
    database: &str,
    window_id: &str,
) -> Result<MongoshSessionInfo, String> {
    let session_id = Uuid::new_v4().to_string();
    let session = Arc::new(session);

    {
        let mut sessions = state.mongosh_sessions.lock_safe()?;
        sessions.insert(session_id.clone(), session.clone());
    }

    // The window that asked for this may have closed while mongosh was
    // starting. Its renderer is gone, so nothing is left to cancel the start or
    // to record the id, and the tab-state cleanup that ran on close had no id
    // to stop — this child would simply survive until the app exits.
    if window_is_closed(state, window_id)? {
        let _ = stop_mongosh_session_impl(state, &session_id).await;
        return Err(format!("window {window_id} closed while mongosh was starting"));
    }

    let startup = drain_mongosh_output(&session).await;
    if !database.trim().is_empty() {
        let _ = run_mongosh_command_on_session(&session, &format!("use {}", database.trim())).await;
    }

    // A server shell can fail as it starts; that is no session to hand back.
    if let Some(reason) = session.failure().await {
        let _ = stop_mongosh_session_impl(state, &session_id).await;
        return Err(reason);
    }

    // Rechecked, because the two awaits above can take seconds (the `use` alone
    // has a 20s ceiling) and the window can close during them. Until this
    // function returns, the id exists nowhere the close sweep can see it, and
    // the renderer that would have handled the result is gone.
    if window_is_closed(state, window_id)? {
        let _ = stop_mongosh_session_impl(state, &session_id).await;
        return Err(format!("window {window_id} closed while mongosh was starting"));
    }

    Ok(MongoshSessionInfo {
        session_id,
        stdout: startup.stdout,
        stderr: startup.stderr,
    })
}

/// The one REPL line that runs a staged script file in the session, `path`
/// being a JavaScript expression for the file.
///
/// `load()` is what `mongosh --file` runs a file with, so the script behaves as
/// it does one-shot: parsed whole, so a syntax error anywhere runs none of it,
/// and stopped at the first statement that throws. Around it:
/// - `quit()` and `exit()` end the script, as they do one-shot, and not the
///   session it shares with the tab. Thrown as an `Error`, since mongosh wraps
///   any other value and the catch could not tell it was ours.
/// - `db` is put back where it was. A script's `use` changes nothing after a
///   one-shot run, and must not move a live session out from under its tab.
/// - An unclosed brace reaches the REPL as its `Recoverable` wrapper, which it
///   prints as a parser stack dump; the SyntaxError inside is the report.
/// - The file is removed here, as a server shell's is out of this side's reach.
/// - `if (…) {}` keeps `load()`'s `true` from being echoed as output, and the
///   closing `undefined` does the same for what putting `db` back evaluates to.
pub(crate) fn mongosh_load_line(path: &str) -> String {
    format!(
        "{{ const before = db.getName(), exits = [quit, exit], ended = new Error('quit'); \
         quit = exit = () => {{ throw ended }}; try {{ if (load({path})) {{}} }} \
         catch (e) {{ if (e !== ended) throw e?.constructor?.name === 'Recoverable' ? e.err : e }} \
         finally {{ [quit, exit] = exits; \
         if (db.getName() !== before) db = db.getSiblingDB(before); \
         require('fs').rmSync({path}, {{ force: true }}) }} undefined }}"
    )
}

/// `text` as a JavaScript string literal on one REPL line. JSON leaves U+2028
/// and U+2029 bare, and mongosh's readline ends a line at them.
pub(crate) fn js_string(text: &str) -> String {
    serde_json::Value::from(text)
        .to_string()
        .replace('\u{2028}', "\\u2028")
        .replace('\u{2029}', "\\u2029")
}

/// How much of a script goes to a server shell on one REPL line. readline
/// rescans the line it is building for every character it reads, so a line
/// costs the square of its length: a 1 MiB one never finished, where this size
/// stages 1 MiB in a third of a second. Evaluating each line is the cost of
/// going much shorter: 4 KiB took three times as long.
const MONGOSH_STAGE_CHUNK: usize = 16 * 1024;

/// How many of those lines go in one command. The REPL answers each, and past a
/// command's output cap the report of a write that failed would be dropped, so
/// this leaves room for a prompt on every answer and an error after them.
const MONGOSH_STAGE_BATCH: usize = crate::limits::MAX_MONGOSH_LINES / 4;

/// A script staged in the temp dir for mongosh to read, removed when this is
/// dropped: however the run ends, including a future dropped part-way through,
/// which would skip a removal written after its `await`. Best effort: a
/// leaked temp file must never fail an otherwise good run.
struct StagedScript(std::path::PathBuf);

impl StagedScript {
    async fn write(script: &str) -> Result<Self, String> {
        let path =
            std::env::temp_dir().join(format!("mqlens-shell-{}.js", Uuid::new_v4().simple()));
        tokio::fs::write(&path, script.as_bytes())
            .await
            .map_err(|e| format!("Failed to stage the script: {}", e))?;
        Ok(Self(path))
    }
}

impl Drop for StagedScript {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

/// A multi-line script on a session, run as one unit (#518).
///
/// Fed to the REPL a line at a time, a script is not one: a line opening with
/// `.` (a chained `.limit(1)`) is taken for a REPL keyword, statements after a
/// failing one still run, and a syntax error part-way through leaves the lines
/// after it to run on their own. The one-shot `--file` run avoids all that but
/// is a new process, which on MONGODB-OIDC means a new browser sign-in every
/// time. So the script is staged as a file, as the one-shot run does, and
/// `load()`ed by the session that is already signed in.
async fn run_mongosh_script_on_session(
    session: &MongoshSession,
    script: &str,
) -> Result<MongoshCommandOutput, String> {
    // One command to whatever waits on this lock, however many it takes to run.
    let _command_guard = session.command_lock.lock().await;
    let remote = matches!(*session.child.lock().await, MongoshProcess::Remote(_));
    if remote {
        return run_mongosh_script_on_server(session, script).await;
    }
    let staged = StagedScript::write(script).await?;
    let path = js_string(&staged.0.to_string_lossy());
    run_mongosh_load_line(session, &path).await
}

/// A staged script's run. The line that loads it ends in `undefined`, for which
/// the REPL prints a blank line that is no part of what the script printed.
async fn run_mongosh_load_line(
    session: &MongoshSession,
    path: &str,
) -> Result<MongoshCommandOutput, String> {
    let mut output = run_mongosh_command_locked(session, &mongosh_load_line(path)).await?;
    if output.stdout.last().is_some_and(String::is_empty) {
        output.stdout.pop();
    }
    Ok(output)
}

/// A server's mongosh cannot read this machine's temp dir, so the script is staged in
/// the server's, through the shell itself. Staging is a command of its own: what
/// it prints is the REPL's and not the script's, and a file that stopped short
/// must not run as far as it got.
async fn run_mongosh_script_on_server(
    session: &MongoshSession,
    script: &str,
) -> Result<MongoshCommandOutput, String> {
    let path = format!(
        "require('path').join(require('os').tmpdir(), 'mqlens-shell-{}.js')",
        Uuid::new_v4().simple()
    );
    let chars: Vec<char> = script.chars().collect();
    let stage: Vec<String> = chars
        .chunks(MONGOSH_STAGE_CHUNK)
        .map(|chunk| {
            let chunk: String = chunk.iter().collect();
            format!(
                "require('fs').appendFileSync({path}, {}, {{ mode: 0o600 }})",
                js_string(&chunk)
            )
        })
        .collect();
    for batch in stage.chunks(MONGOSH_STAGE_BATCH) {
        let staged = run_mongosh_command_locked(session, &batch.join("\n")).await?;
        let failure = staged
            .stdout
            .iter()
            .chain(&staged.stderr)
            .find(|line| line.contains("Uncaught"));
        if let Some(failure) = failure {
            let remove = format!("require('fs').rmSync({path}, {{ force: true }})");
            run_mongosh_command_locked(session, &remove).await?;
            return Ok(MongoshCommandOutput {
                stdout: Vec::new(),
                stderr: vec![failure.replace('\r', "")],
            });
        }
    }
    run_mongosh_load_line(session, &path).await
}

pub async fn run_mongosh_command_impl(
    state: &AppState,
    session_id: &str,
    command: &str,
) -> Result<MongoshCommandOutput, String> {
    let started = std::time::Instant::now();
    let session = get_mongosh_session(state, session_id)?;
    let connection_id = session.connection_id.clone();
    let result = if command.contains('\n') {
        run_mongosh_script_on_session(&session, command).await
    } else {
        run_mongosh_command_on_session(&session, command).await
    };
    crate::audit::maybe_record_result(
        state,
        Some(&connection_id),
        None,
        None,
        "run_mongosh_command",
        crate::audit::OpClass::Shell,
        Some("shell"),
        started,
        "mongosh",
        Some(command),
        &result,
    );
    result
}


/// Run a whole script as a one-shot `mongosh --file` program, the way a script
/// is meant to run: parsed and executed as one unit, then the process exits.
///
/// This is the counterpart to the persistent REPL session. Feeding a script to
/// the REPL a line at a time is what made big pastes unpredictable — an
/// unclosed brace left the REPL waiting, and a script that called `quit()` (as
/// diagnostic scripts routinely do) tore the session down before its completion
/// marker could return, which surfaced as "session closed". None of that
/// applies here: `--file` handles `quit()`, `use`/`show`, unclosed braces and
/// syntax errors on its own, reporting an error once and exiting non-zero.
///
/// The cost is that nothing carries over between runs. The one piece of state
/// that matters in practice, the current database, is passed in and applied
/// with a leading `use`, exactly as the REPL session does on startup, so `db`
/// still points where the tab expects. A script may `use` elsewhere itself.
///
/// A server connection has neither a URI nor a local mongosh to do that with.
/// Its script runs in the tab's shell, `session_id`, as one unit all the same.
/// A second shell per run would leave Stop nothing to end, and count against
/// the shells a server allows; only the tab's has `await_mongosh_idle`, the tab
/// sweeps and its signed-in session behind it.
pub async fn run_mongosh_script_impl(
    state: &AppState,
    connection_id: &str,
    uri: &str,
    database: &str,
    mongosh_path: &str,
    script: &str,
    session_id: Option<&str>,
) -> Result<MongoshCommandOutput, String> {
    if write_guard::connection_mode(state, connection_id)? == connections::ConnectionMode::ReadOnly
    {
        return Err(write_guard::READ_ONLY_MSG.to_string());
    }
    let audit = |started, result: &Result<MongoshCommandOutput, String>| {
        crate::audit::maybe_record_result(
            state,
            Some(connection_id),
            None,
            None,
            "run_mongosh_script",
            crate::audit::OpClass::Shell,
            Some("shell"),
            started,
            "mongosh",
            Some(script),
            result,
        );
    };

    if let Some(conn) = state.server.remote(connection_id)? {
        server::routes::require("run_mongosh_script", &conn)?;
        let session = get_mongosh_session(state, session_id.unwrap_or_default())?;
        // The guards above were for this connection, not the one it may be on.
        if session.connection_id != connection_id {
            return Err("mongosh session not found".to_string());
        }
        let started = std::time::Instant::now();
        let result = run_mongosh_script_on_session(&session, script).await;
        audit(started, &result);
        return result;
    }

    let is_mock = {
        let mocks = state.mocks.lock_safe()?;
        *mocks
            .get(connection_id)
            .ok_or_else(|| "Connection not found".to_string())?
    };
    if is_mock || uri.starts_with("mongodb://mock") {
        return Err("External mongosh sessions require a real MongoDB URI".to_string());
    }

    let executable = if mongosh_path.trim().is_empty() {
        "mongosh".to_string()
    } else {
        mongosh_path.trim().to_string()
    };
    let uri_args = mongosh_uri_args(state, connection_id, uri)?;

    // The script goes in a temp file, not an `--eval` argument: it can be large,
    // and a file sidesteps every argument-length and shell-quoting limit.
    let staged = StagedScript::write(script).await?;

    let started = std::time::Instant::now();
    let mut command = TokioCommand::new(&executable);
    command.args(uri_args);
    // mongosh colours a SyntaxError's code frame even into a pipe (seen with
    // 2.9.2 on Windows), and the console would show the raw escapes.
    command.env("NO_COLOR", "1");
    // `use <db>` only when the name is a plain one — a control character could
    // not appear in a real database name and must never reach the argument.
    let db = database.trim();
    if !db.is_empty() && !db.chars().any(|c| c.is_control()) {
        command.arg("--eval").arg(format!("use {}", db));
    }
    command.arg("--file").arg(&staged.0);

    // Streamed and capped rather than buffered whole. `Command::output()` holds
    // every byte of stdout and stderr in memory until the process exits and then
    // sends the lot over IPC, so one verbose script could exhaust the backend —
    // the persistent-session path has never had that exposure, because it puts
    // every line through `push_mongosh_line` (#359 review). The pipes are still
    // drained to EOF after the caps are reached, so the child is never blocked
    // writing into a full pipe; the surplus is simply not kept.
    let spawned = command
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn();

    let result: Result<MongoshCommandOutput, String> = match spawned {
        Ok(mut child) => {
            let out = child.stdout.take();
            let err = child.stderr.take();
            let (stdout, stderr, status) = tokio::join!(
                read_capped_mongosh_output(out),
                read_capped_mongosh_output(err),
                child.wait(),
            );
            let mut stderr = stderr;
            // A non-zero exit with nothing on stderr still has to read as a
            // failure rather than a silent, empty success.
            let failed = status.as_ref().map(|s| !s.success()).unwrap_or(true);
            if failed && stderr.is_empty() {
                let code = status
                    .as_ref()
                    .ok()
                    .and_then(|s| s.code())
                    .map(|c| c.to_string())
                    .unwrap_or_else(|| "unknown".to_string());
                push_mongosh_line(&mut stderr, format!("mongosh exited with status {}", code));
            }
            Ok(MongoshCommandOutput { stdout, stderr })
        }
        Err(e) => Err(format!("Failed to run mongosh: {}", e)),
    };
    drop(staged);

    audit(started, &result);
    result
}

/// Per-tab shell state, held backend-side so a frontend hot reload or window
/// refresh cannot lose the mapping from a tab to its running mongosh process.
///
/// Module state in the renderer did not survive either: the map came back
/// empty, the tab concluded it had no session and started a second one, and the
/// original mongosh child was orphaned with no id left to stop it. The backend
/// already owns those children, so it is the honest owner of the mapping too.
/// The payload stays opaque JSON — its shape is a frontend concern.
pub fn get_shell_tab_state_impl(
    state: &AppState,
    tab_id: &str,
) -> Result<Option<serde_json::Value>, String> {
    Ok(state.shell_tab_state.lock_safe()?.get(tab_id).cloned())
}

/// Applies a tab-state write, returning a session id the CALLER must stop when
/// the write came from a window that has already closed — see below.
pub fn set_shell_tab_state_impl(
    state: &AppState,
    tab_id: &str,
    value: serde_json::Value,
) -> Result<Option<String>, String> {
    // The shell-state lock is taken FIRST and held across the closed-window
    // check, the ownership check and the insert. Checking whether the window
    // was closed and then inserting as two steps let a write begin just before
    // `CloseRequested`, see the window as open, and land after the sweep had
    // already run — recreating an entry for a window nothing will ever clean up
    // again. The close path marks the window closed under this same lock, so
    // the two orderings are now the only ones possible: either the write lands
    // first and the sweep collects it, or the mark lands first and the write is
    // refused here. (Lock order is shell state, then closed windows —
    // everywhere, so the pair cannot deadlock.)
    let mut map = state.shell_tab_state.lock_safe()?;
    let submitted_session = value
        .get("sessionId")
        .and_then(|s| s.as_str())
        .map(|s| s.to_string());
    if let Some(writer) = value.get("windowId").and_then(|w| w.as_str()) {
        if state.closed_windows.lock_safe()?.contains(writer) {
            // Refuse it — and hand back the session it names unless the stored
            // entry already accounts for that exact id. A tab commonly holds a
            // placeholder with a null or older id, so "an entry exists" is not
            // evidence that anyone is tracking the child this write describes.
            let accounted_for = map
                .get(tab_id)
                .and_then(|v| v.get("sessionId"))
                .and_then(|s| s.as_str())
                .map(|s| Some(s.to_string()) == submitted_session)
                .unwrap_or(false);
            return Ok(if accounted_for { None } else { submitted_session });
        }
    }
    let recorded_owner = map
        .get(tab_id)
        .and_then(|v| v.get("windowId"))
        .and_then(|w| w.as_str())
        .map(|w| w.to_string());
    let writer = value
        .get("windowId")
        .and_then(|w| w.as_str())
        .map(|w| w.to_string());

    // A write from a renderer that no longer owns this tab is DROPPED, not
    // merged. The mirror is fire-and-forget, so a window whose tab has moved
    // can still have one in flight; it carries a whole snapshot taken before
    // the move, and applying it would put back that window as owner and
    // overwrite whatever the new owner has since recorded — its transcript, its
    // database, even a session id that is no longer live.
    //
    // A write that names no window at all is trusted and keeps the recorded
    // owner: that is how a caller with nothing to say about ownership behaves,
    // and it must not be able to lose its own data.
    if let (Some(owner), Some(writer)) = (recorded_owner.as_deref(), writer.as_deref()) {
        if writer != owner {
            return Ok(None);
        }
    }
    let mut value = value;
    if let (Some(owner), None) = (recorded_owner, writer) {
        if let Some(obj) = value.as_object_mut() {
            obj.insert("windowId".to_string(), serde_json::Value::String(owner));
        }
    }
    map.insert(tab_id.to_string(), value);
    Ok(None)
}

/// Forget a tab's state. Deliberately does NOT stop its mongosh session: the
/// frontend stops that explicitly, which keeps "this tab closed" and "restart
/// this session" distinguishable.
pub fn clear_shell_tab_state_impl(state: &AppState, tab_id: &str) -> Result<(), String> {
    state.shell_tab_state.lock_safe()?.remove(tab_id);
    Ok(())
}

/// Remove a tab's state and return whatever it held, under one lock.
///
/// Closing a tab has to read the session id and forget the state, and doing
/// that as two commands is a race the frontend cannot win: an inactive tab's id
/// exists only here, so a clear that overtakes the read leaves the mongosh
/// child running with nothing left pointing at it.
pub fn take_shell_tab_state_impl(
    state: &AppState,
    tab_id: &str,
) -> Result<Option<serde_json::Value>, String> {
    Ok(state.shell_tab_state.lock_safe()?.remove(tab_id))
}

/// Take a tab's state only while `window_id` still owns it.
///
/// The close sweep enumerates a window's tabs and then takes them one by one;
/// a destination can claim a moved tab in between, and an unconditional take
/// would remove state that now belongs to the other window and stop its child.
/// Checking the owner and removing has to be the same locked operation — making
/// only the take atomic leaves the enumeration-to-take gap open.
pub fn take_shell_tab_state_if_owned(
    state: &AppState,
    tab_id: &str,
    window_id: &str,
) -> Result<Option<serde_json::Value>, String> {
    let mut map = state.shell_tab_state.lock_safe()?;
    let owned = map
        .get(tab_id)
        .and_then(|v| v.get("windowId"))
        .and_then(|w| w.as_str())
        .is_some_and(|owner| owner == window_id);
    Ok(if owned { map.remove(tab_id) } else { None })
}

/// Stamp `window_id` as the owner of a tab's state and return the CURRENT
/// value, under one lock.
///
/// The renderer that hydrates a session is the one about to display it, so it
/// has to take ownership — otherwise a moved tab's entry still names the window
/// it left, hiding the child from the new owner's close sweep. Doing that as a
/// read followed by a write would race the old renderer's final write and
/// replay a stale snapshot over it, because `set_shell_tab_state` replaces the
/// whole value. Only the owner field is touched here, and the caller caches
/// what is actually stored rather than what it fetched.
pub fn claim_shell_tab_state_impl(
    state: &AppState,
    tab_id: &str,
    window_id: &str,
) -> Result<Option<serde_json::Value>, String> {
    let mut map = state.shell_tab_state.lock_safe()?;
    let Some(value) = map.get_mut(tab_id) else {
        return Ok(None);
    };
    if let Some(obj) = value.as_object_mut() {
        obj.insert(
            "windowId".to_string(),
            serde_json::Value::String(window_id.to_string()),
        );
    }
    Ok(Some(value.clone()))
}

/// Move a tab's state to a new id, for the rebind that renames a restored tab.
pub fn rename_shell_tab_state_impl(
    state: &AppState,
    old_id: &str,
    new_id: &str,
) -> Result<(), String> {
    let mut map = state.shell_tab_state.lock_safe()?;
    if let Some(value) = map.remove(old_id) {
        map.insert(new_id.to_string(), value);
    }
    Ok(())
}

/// Whether `window_id` has been closed, so work still in flight for it should
/// be abandoned rather than completed. An empty id means "no owning window
/// recorded" and is never treated as closed.
///
/// Split out from `start_mongosh_session_impl` so the decision is testable on
/// its own: the surrounding path spawns a real mongosh binary, which the mock
/// connections the suite uses cannot reach.
pub fn window_is_closed(state: &AppState, window_id: &str) -> Result<bool, String> {
    if window_id.is_empty() {
        return Ok(false);
    }
    Ok(state.closed_windows.lock_safe()?.contains(window_id))
}

/// Give up ownership of a tab, but only if `window_id` still holds it.
///
/// A renderer can start hydrating a tab and learn only afterwards that the tab
/// has moved away from it — its claim is then in flight and lands after the
/// destination's, stamping the wrong window back. It disowns itself when it
/// finds out; the tab is left with no owner, and whoever actually has it takes
/// it again on its next write. Conditional so a renderer cannot disown a tab
/// that has since been claimed by someone else.
pub fn disown_shell_tab_state_impl(
    state: &AppState,
    tab_id: &str,
    window_id: &str,
) -> Result<(), String> {
    let mut map = state.shell_tab_state.lock_safe()?;
    let Some(value) = map.get_mut(tab_id) else {
        return Ok(());
    };
    let is_ours = value
        .get("windowId")
        .and_then(|w| w.as_str())
        .is_some_and(|owner| owner == window_id);
    if is_ours {
        if let Some(obj) = value.as_object_mut() {
            obj.remove("windowId");
        }
    }
    Ok(())
}

/// The tab ids whose stored shell state was written by `window_id`.
///
/// Ownership is read from the state the renderer stamped, not from the
/// workspace's tab list: the workspace stores PROFILE-space ids while these
/// keys are LIVE-space, so a shell tab that has been rebound to a connection is
/// filed under an id the workspace never mentions.
pub fn shell_tab_ids_for_window(state: &AppState, window_id: &str) -> Result<Vec<String>, String> {
    Ok(state
        .shell_tab_state
        .lock_safe()?
        .iter()
        .filter(|(_, value)| value.get("windowId").and_then(|w| w.as_str()) == Some(window_id))
        .map(|(tab_id, _)| tab_id.clone())
        .collect())
}

pub async fn stop_mongosh_session_impl(state: &AppState, session_id: &str) -> Result<(), String> {
    let session = {
        let mut sessions = state.mongosh_sessions.lock_safe()?;
        sessions.remove(session_id)
    };

    if let Some(session) = session {
        match &mut *session.child.lock().await {
            MongoshProcess::Local(child) => {
                let _ = child.kill().await;
                let _ = child.wait().await;
            }
            MongoshProcess::Remote(shell) => shell.stop(),
        }
    }

    Ok(())
}

pub(crate) fn require_real_client(state: &AppState, id: &str) -> Result<Client, String> {
    // A connection made through an MQLens Server has no driver client: its
    // commands run on the server through an adapter, or not at all.
    if state.server.remote(id)?.is_some() {
        return Err(server::remote::NOT_SERVED.to_string());
    }
    let connections = state.connections.lock_safe()?;
    connections
        .get(id)
        .cloned()
        .ok_or_else(|| "Connection client not found".to_string())
}

pub(crate) fn connection_is_mock(state: &AppState, id: &str) -> Result<bool, String> {
    let mocks = state.mocks.lock_safe()?;
    mocks
        .get(id)
        .copied()
        .ok_or_else(|| "Connection not found".to_string())
}

// Tauri Command wrappers (kept private to module to avoid reimport collisions)
/// `oidc` and `login_id` are optional so an older frontend that omits them
/// still connects; without a `login_id` an OIDC login cannot be cancelled
/// from the UI, though the driver's five-minute deadline still bounds it.
///
/// `saved_uri` is sent when connecting `profile_id` as it is saved, and holds
/// the profile for this connection (#371). It is absent when trying out edited
/// settings: that connection is not the profile's yet, and holding it would
/// refuse the very save it leads to.
#[tauri::command]
async fn connect_db(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    uri: String,
    ssh: Option<ssh_tunnel::SshConfig>,
    oidc: Option<connections::OidcProfileConfig>,
    login_id: Option<String>,
    profile_id: Option<String>,
    saved_uri: Option<String>,
) -> Result<String, String> {
    let claim = match (profile_id.as_deref(), saved_uri.as_deref()) {
        (Some(id), Some(saved)) => {
            Some(claim_saved_profile(&state, &connections::get_profiles_enc_path(&app_handle), id, saved, ssh.as_ref())?)
        }
        _ => None,
    };
    let cache = if oidc.as_ref().is_some_and(|c| c.remember_login) && oidc_login::uri_requests_oidc(&uri) {
        match profile_id.as_deref() {
            Some(id) => {
                let path = connections::get_profiles_enc_path(&app_handle);
                let meta = connections::get_vault_meta_path(&app_handle);
                let key = state.vault_key.clone();
                let cache_uri = uri.clone();
                let config = oidc.clone();
                let cache_ssh = ssh.clone();
                let id = id.to_string();
                server::session::blocking(move || oidc_cache::TokenCache::open(path, meta, key, &id, &cache_uri, config.as_ref(), cache_ssh.as_ref())).await?
            }
            None => None,
        }
    } else { None };
    let mut login = oidc_login::HumanLogin::interactive(oidc.as_ref(), login_id, oidc_login::system_browser_opener());
    login.cache = cache;
    let id = connect_db_with_login(&state, &uri, ssh.as_ref(), login).await?;
    if let Some(claim) = claim {
        claim.hand_to(&id)?;
    }
    Ok(id)
}

/// Forget the saved refresh token. In-memory connections stay signed in;
/// the generation change prevents their callbacks from saving it again.
#[tauri::command]
async fn forget_oidc_login(app_handle: tauri::AppHandle, state: tauri::State<'_, AppState>, profile_id: String) -> Result<(), String> {
    let meta = connections::get_vault_meta_path(&app_handle);
    let (_lock, key) = lock_vault_and_get_key_async(&state, &meta).await?;
    oidc_cache::forget(&connections::get_profiles_enc_path(&app_handle), &key, &profile_id)
}

/// Cancel a browser login whose connect or test is still in flight (#430).
#[tauri::command]
fn cancel_oidc_login(state: tauri::State<'_, AppState>, login_id: String) -> Result<(), String> {
    oidc_login::cancel_oidc_login_impl(&state, &login_id)
}

/// "Open browser again" for a login in flight, reusing its URL (#430).
#[tauri::command]
fn reopen_oidc_login(state: tauri::State<'_, AppState>, login_id: String) -> Result<(), String> {
    oidc_login::reopen_oidc_login_impl(&state, &login_id, &oidc_login::system_browser_opener())
}

/// Find mongodump/mongorestore: configured dir, managed install, then PATH.
/// Probing spawns `--version` children and can wait out a briefly busy
/// binary, so it runs off the async runtime.
#[tauri::command]
async fn detect_mongo_tools(
    app_handle: tauri::AppHandle,
    configured_dir: Option<String>,
) -> Result<ToolsStatus, String> {
    use tauri::Manager;
    // app_data_dir() can fail in headless/test environments; treat that as
    // "no managed dir" rather than failing detection outright.
    let app_data_dir = app_handle.path().app_data_dir().ok();
    tokio::task::spawn_blocking(move || {
        let managed_dir = app_data_dir
            .as_deref()
            .and_then(|dir| toolsetup::find_pinned_tool("database-tools").ok().map(|tool| toolsetup::managed_bin_dir(dir, tool)));
        db::mongotools::detect_mongo_tools(configured_dir.as_deref(), managed_dir.as_deref())
    })
    .await
    .map_err(|e| format!("mongo tools detection failed: {}", e))
}

/// Find a working mongosh for the shell's guided-setup card: configured path,
/// managed install, PATH, then well-known install locations. Probing spawns
/// several `--version` children, so it runs off the async runtime.
#[tauri::command]
async fn detect_mongosh_binary(
    app_handle: tauri::AppHandle,
    configured: String,
) -> Result<Option<toolsetup::MongoshDetection>, String> {
    use tauri::Manager;
    let app_data_dir = app_handle.path().app_data_dir().ok();
    tokio::task::spawn_blocking(move || {
        toolsetup::detect_mongosh(&configured, app_data_dir.as_deref(), &[])
    })
    .await
    .map_err(|e| format!("mongosh detection failed: {}", e))
}

#[tauri::command]
async fn start_dump_task(
    state: tauri::State<'_, AppState>,
    id: String,
    tool_path: String,
    options: db::mongotools::DumpOptions,
) -> Result<TaskInfo, String> {
    start_dump_task_impl(&state, &id, &tool_path, options).await
}

#[tauri::command]
async fn start_restore_task(
    state: tauri::State<'_, AppState>,
    id: String,
    tool_path: String,
    options: db::mongotools::RestoreOptions,
) -> Result<TaskInfo, String> {
    start_restore_task_impl(&state, &id, &tool_path, options).await
}

#[tauri::command]
async fn start_tool_install_task(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    tools: Vec<String>,
    force: bool,
) -> Result<TaskInfo, String> {
    use tauri::Manager;
    let app_data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))?;
    toolsetup::start_tool_install_task_impl(&state, app_data_dir, tools, force, None).await
}

#[tauri::command]
async fn managed_tools_status(app_handle: tauri::AppHandle) -> Result<Vec<toolsetup::ManagedToolStatus>, String> {
    use tauri::Manager;
    let app_data_dir = app_handle
        .path()
        .app_data_dir()
        .map_err(|e| format!("Failed to resolve app data directory: {e}"))?;
    Ok(toolsetup::managed_tools_status(&app_data_dir))
}

#[tauri::command]
async fn browse_dump_folder(path: String) -> Result<DumpTree, String> {
    browse_dump_folder_impl(&path).await
}

#[tauri::command]
async fn preview_dump_command(
    state: tauri::State<'_, AppState>,
    id: String,
    tool_path: String,
    options: db::mongotools::DumpOptions,
) -> Result<String, String> {
    let uri = resolve_conn_uri(&state, &id)?;
    let tunneled = state.ssh_tunnels.lock_safe()?.contains_key(&id);
    let mut args = db::mongotools::build_dump_args(&options)?;
    let prepared_uri = db::mongotools::prepare_tool_uri(&uri, tunneled);
    let (prepared_uri, tls_flags) = db::mongotools::extract_unsupported_tls_params(&prepared_uri);
    args.extend(tls_flags);
    Ok(db::mongotools::preview_tool_command(
        &tool_path,
        &db::mongotools::redact_uri_password(&prepared_uri),
        &args,
    ))
}

#[tauri::command]
async fn preview_restore_command(
    state: tauri::State<'_, AppState>,
    id: String,
    tool_path: String,
    options: db::mongotools::RestoreOptions,
) -> Result<String, String> {
    let uri = resolve_conn_uri(&state, &id)?;
    let tunneled = state.ssh_tunnels.lock_safe()?.contains_key(&id);
    let mut args = db::mongotools::build_restore_args(&options)?;
    let prepared_uri = db::mongotools::prepare_tool_uri(&uri, tunneled);
    let (prepared_uri, tls_flags) = db::mongotools::extract_unsupported_tls_params(&prepared_uri);
    args.extend(tls_flags);
    Ok(db::mongotools::preview_tool_command(
        &tool_path,
        &db::mongotools::redact_uri_password(&prepared_uri),
        &args,
    ))
}

#[tauri::command]
async fn get_resource_usage(state: tauri::State<'_, AppState>) -> Result<ResourceUsage, String> {
    Ok(resource_usage_impl(&state))
}

/// The provider presets the settings form can prefill from.
///
/// Served from Rust rather than duplicated in TypeScript: the endpoints are also
/// what the request adapters build URLs from, and two copies of a base URL is one
/// copy too many.
#[tauri::command]
fn ai_provider_presets() -> Vec<serde_json::Value> {
    ai_providers::PRESETS
        .iter()
        .map(|p| {
            serde_json::json!({
                "id": p.id,
                "name": p.name,
                "kind": p.kind,
                "baseUrl": p.base_url,
                "model": p.model,
                "command": p.command,
                "modelsCommand": p.models_command,
                "needsKey": p.needs_key,
            })
        })
        .collect()
}

/// The instructions MQLens's MCP server gives an agent.
///
/// Exposed so Settings can show and copy them: a user pointing an external client
/// (opencode, Claude Desktop, a local CLI) at MQLens gets the same guidance the
/// embedded server sends, instead of having to write a system prompt themselves.
#[tauri::command]
fn mcp_agent_instructions() -> &'static str {
    mcp::AGENT_INSTRUCTIONS
}

/// List a provider's models, refusing first to put its key on the wire in clear
/// text.
///
/// Shared by both listing commands. The check lived in one of them and not the
/// other, which is how a provider saved with a key and a non-loopback `http://`
/// endpoint still reached the network — automatically, from the chat panel, before
/// the user sent anything. A test pins the number of callers so a third cannot be
/// added without coming through here.
async fn list_models_for_provider(
    provider: &ai_providers::AiProvider,
) -> Result<Vec<String>, String> {
    match provider.kind {
        ai_providers::ProviderKind::LocalCli => ai::list_models_cli(&provider.models_command).await,
        kind => {
            // Before the request, not at Save: listing runs on its own 600 ms after
            // a key is typed, and for a saved provider on merely opening the panel,
            // so Save is far too late to be the first check.
            provider.check_transport()?;
            ai::list_models_http(
                kind,
                &provider.models_endpoint()?,
                &provider.api_key,
                &provider.name,
            )
            .await
        }
    }
}

/// The models a provider offers, for the settings form to pick from.
///
/// HTTP kinds are asked over `GET .../models` with the configured key; a CLI is
/// asked by running its `models_command`. Either way a failure is reported with
/// the provider named, and the form keeps the model field typeable, so this can
/// only ever help.
#[tauri::command]
async fn list_ai_models(provider: ai_providers::AiProvider) -> Result<Vec<String>, String> {
    list_models_for_provider(&provider).await
}

/// Check a provider's configuration without sending a prompt to it.
#[tauri::command]
fn validate_ai_provider(provider: ai_providers::AiProvider) -> Result<String, String> {
    provider.validate()?;
    match provider.kind {
        ai_providers::ProviderKind::LocalCli => Ok(provider.command.clone()),
        _ => provider.endpoint(),
    }
}

/// Marks which conversation's agent is running, and clears it however the run
/// ends.
struct RequesterGuard<'a> {
    state: &'a AppState,
    entry: Option<String>,
}

impl<'a> RequesterGuard<'a> {
    /// Records the run under the conversation that started it.
    ///
    /// Both or neither: with no conversation there is no address to put a write
    /// to, and recording the run alone would make it the single live requester
    /// while giving `confirm_write` nothing to emit. Leaving the list empty
    /// instead falls through to the unaddressed case, where any window may
    /// answer — the same place two concurrent runs land, and safe for the same
    /// reason. In practice only the panel calls this and it sends both; a
    /// frontend that sends neither simply gets unaddressed prompts.
    fn set(
        state: &'a AppState,
        requester: Option<String>,
        conversation: Option<String>,
    ) -> Self {
        let run = requester.filter(|r| !r.is_empty());
        let conversation = conversation.filter(|c| !c.is_empty());
        let entry = match (run, conversation) {
            (Some(run), Some(conversation)) => {
                if let Ok(mut live) = state.mcp_helper_requesters.lock() {
                    live.push(crate::state::HelperRun {
                        run: run.clone(),
                        conversation,
                    });
                }
                Some(run)
            }
            _ => None,
        };
        Self { state, entry }
    }
}

impl Drop for RequesterGuard<'_> {
    fn drop(&mut self) {
        // Only this run's entry. Clearing the list would strand a panel whose run
        // is still going, unable to confirm anything for the rest of its life.
        let Some(id) = self.entry.as_ref() else { return };
        // By run, not by conversation: two runs in one conversation would
        // otherwise let the first to finish retire the other's entry.
        if let Ok(mut live) = self.state.mcp_helper_requesters.lock() {
            if let Some(pos) = live.iter().position(|r| &r.run == id) {
                live.remove(pos);
            }
        }
    }
}

#[tauri::command]
async fn generate_mql_query(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    prompt: String,
    collection: String,
    fields: Vec<String>,
    // The tab's own namespace. An agent told to inspect the collection has to
    // know *which* one: two connections can hold same-named collections, and
    // sampling the wrong environment produces a query that looks right and was
    // built from someone else's data.
    database: Option<String>,
    #[allow(non_snake_case)] connectionName: Option<String>,
    // The id as well as the name: two profiles may share a display name, and the
    // MCP tools take an id, so the agent can use this one directly.
    #[allow(non_snake_case)] connectionId: Option<String>,
    // Identifies this run, so its own entry can be retired when it ends.
    #[allow(non_snake_case)] requesterId: Option<String>,
    // The conversation that asked, which is what a write its agent requests is
    // addressed to. Not the run: a tab can move to another window mid-run, and a
    // run id means nothing to the webview it moves to.
    #[allow(non_snake_case)] conversationId: Option<String>,
    #[allow(non_snake_case)] history: Option<Vec<ai::ChatTurn>>,
    target: Option<String>,
    images: Option<Vec<ai::ImageAttachment>>,
    // Per-conversation override from the panel's picker; `None` uses the
    // settings default. Only the id crosses from the frontend — the key is
    // looked up here.
    #[allow(non_snake_case)] providerId: Option<String>,
    model: Option<String>,
) -> Result<ai::AiReply, String> {
    let mut settings = {
        let key = state.require_key()?;
        connections::load_settings_encrypted(
            &connections::get_settings_enc_path(&app_handle),
            &key,
        )?
    };
    if let Some(id) = providerId.as_deref().map(str::trim).filter(|s| !s.is_empty()) {
        settings.ai_provider = id.to_string();
    }
    let model_override = model.as_deref().map(str::trim).filter(|s| !s.is_empty());
    let images = images.unwrap_or_default();
    ai::validate_images(&images)?;

    if prompt.trim().is_empty() {
        return Err("Describe the query you want in plain language.".to_string());
    }

    let history = history.unwrap_or_default();

    // Build the system prompt once, with any user custom instructions appended.
    // The shell assistant can emit JS scripts; the editor assistant cannot.
    let base_system = if target.as_deref() == Some("shell") {
        ai::mql_shell_system_prompt(&collection, &fields)
    } else {
        ai::mql_system_prompt(&collection, &fields)
    };
    let system = ai::apply_custom_instructions(&base_system, &settings.ai_custom_instructions);

    // Gemini keeps a dedicated arm: its request and response shapes are neither
    // OpenAI's nor Anthropic's, so it is the one provider that cannot be
    // described as "an endpoint speaking a known format".
    if settings.ai_provider.trim() == "gemini" {
        let model = model_override
            .map(str::to_string)
            .unwrap_or_else(|| {
                if settings.gemini_model.trim().is_empty() {
                    "gemini-1.5-flash".to_string()
                } else {
                    settings.gemini_model.clone()
                }
            });
        return ai::generate_gemini(&settings.gemini_api_key, &model, &system, &history, &prompt, &images)
            .await;
    }

    // Everything else — the built-ins and anything the user added — is resolved
    // to one shape and dispatched on its wire format.
    let mut provider = connections::resolve_ai_provider(&settings)?;
    if let Some(m) = model_override {
        provider.model = m.to_string();
    }
    provider.validate()?;
    match provider.kind {
        ai_providers::ProviderKind::OpenAiCompatible => {
            ai::generate_openai_compatible(
                &provider.endpoint()?,
                &provider.api_key,
                &provider.model,
                &provider.name,
                &system,
                &history,
                &prompt,
                &images,
            )
            .await
        }
        ai_providers::ProviderKind::AnthropicCompatible => {
            ai::generate_anthropic_compatible(
                &provider.endpoint()?,
                &provider.api_key,
                &provider.model,
                &provider.name,
                &system,
                &history,
                &prompt,
                &images,
            )
            .await
        }
        ai_providers::ProviderKind::LocalCli => {
            if !images.is_empty() {
                // There is no standard way to hand an image to a command-line
                // agent, and silently dropping it would answer a question the
                // user did not ask.
                return Err(format!(
                    "{} is a local command and cannot receive images. Pick an HTTP provider for this question.",
                    provider.name
                ));
            }
            // Only a local agent can reach MQLens's own MCP server; an HTTP
            // provider is asked for one completion and calls nothing.
            // The helper token and path, never the ones an external client uses:
            // a write asked for on this route has to be confirmed by the user.
            let mcp = mcp::helper_access(&state).map(|(port, token)| ai::McpEndpoint {
                port,
                token,
                path: mcp::helper_path().to_string(),
            });
            // Available means *reachable by this command*, not merely running. A
            // command without {mcp_config} is handed no config, so telling its
            // agent the tools are there invites it to imply it checked something
            // it never could — which is the failure this note exists to prevent.
            // Three states. "The server is off" and "I did not hand this command a
            // config" are different facts, and a user who followed the
            // `claude mcp add` flow in Settings has an agent that reaches `mqlens`
            // without `{mcp_config}` — telling it the server is off would talk it
            // out of an inspection it could actually do.
            let reach = if mcp.is_none() {
                ai::McpReach::Off
            } else if provider.command.contains("{mcp_config}") {
                ai::McpReach::Injected
            } else {
                ai::McpReach::Unknown
            };
            let system = format!(
                "{}{}",
                system,
                ai::mcp_availability_note(
                    reach,
                    connectionName.as_deref(),
                    connectionId.as_deref(),
                    database.as_deref(),
                    &collection,
                )
            );
            let one_prompt = ai::combined_prompt(&system, &history, &prompt);
            // Set for the length of the run and cleared after, so a write arriving
            // between runs is refused rather than offered to whoever is looking.
            // A guard, not a plain assignment: an early return would otherwise
            // leave a stale panel owning confirmations it never asked for.
            let _requester =
                RequesterGuard::set(&state, requesterId.clone(), conversationId.clone());
            ai::generate_local(
                &provider.command,
                &one_prompt,
                &provider.model,
                mcp.as_ref(),
            )
            .await
        }
    }
}

/// The providers the chat panel can pick from, keys withheld.
///
/// Built-ins and user-added providers in one list, each with its kind so the
/// panel can disable image paste for a local command, and with the settings
/// default flagged so the picker starts on it.
#[tauri::command]
async fn ai_provider_options(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<serde_json::Value>, String> {
    let settings = {
        let key = state.require_key()?;
        connections::load_settings_encrypted(&connections::get_settings_enc_path(&app_handle), &key)?
    };
    let default_id = settings.ai_provider.trim().to_string();
    // `usesModel` tells the panel whether a model choice reaches the request: an
    // HTTP provider always sends one, a local command only if its template slots
    // `{model}` in. Without it the panel would offer a model field that does
    // nothing for the built-in agents.
    // `canListModels` tells the panel whether asking for a model list can work at
    // all. Without it the composer offered a "Load models" button for a CLI with
    // no listing command — every built-in agent, whose `models_command` is always
    // empty, and any custom CLI that left the documented-optional field blank. The
    // click ran an empty command, failed, and said nothing.
    let entry = |id: &str,
                 name: &str,
                 kind: &str,
                 model: &str,
                 uses_model: bool,
                 can_list_models: bool| {
        serde_json::json!({
            "id": id, "name": name, "kind": kind, "model": model,
            "isDefault": id == default_id, "usesModel": uses_model,
            "canListModels": can_list_models
        })
    };
    let agent_uses_model = |agent: &str| {
        connections::resolve_local_command(&settings, agent).contains("{model}")
    };
    let mut out = vec![
        entry("anthropic", "Anthropic (Claude)", "anthropic-compatible", &settings.anthropic_model, true, true),
        entry("openai", "OpenAI (ChatGPT)", "openai-compatible", &settings.openai_model, true, true),
        // Gemini is listed here for selection only: `list_ai_models_for` refuses it
        // outright, so claiming otherwise would offer a button that cannot work.
        entry("gemini", "Google Gemini", "gemini", &settings.gemini_model, true, false),
    ];
    for agent in ["claude-code", "codex", "cursor", "antigravity"] {
        let label = match agent {
            "claude-code" => "Claude Code (local)",
            "codex" => "Codex (local)",
            "cursor" => "Cursor (local)",
            _ => "Antigravity (local)",
        };
        // A built-in agent's `models_command` is always empty (see
        // `resolve_ai_provider`), so listing can never work for one.
        out.push(entry(agent, label, "local-cli", "", agent_uses_model(agent), false));
    }
    for p in &settings.ai_providers {
        let kind = serde_json::to_value(p.kind)
            .ok()
            .and_then(|v| v.as_str().map(str::to_string))
            .unwrap_or_default();
        let uses_model = p.kind != ai_providers::ProviderKind::LocalCli || p.command.contains("{model}");
        let can_list_models = if p.kind == ai_providers::ProviderKind::LocalCli {
            !p.models_command.trim().is_empty()
        } else {
            true
        };
        out.push(entry(&p.id, &p.name, &kind, &p.model, uses_model, can_list_models));
    }
    Ok(out)
}

/// Models for a provider named by id, resolved here so the key never leaves Rust.
#[tauri::command]
async fn list_ai_models_for(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    #[allow(non_snake_case)] providerId: String,
) -> Result<Vec<String>, String> {
    let mut settings = {
        let key = state.require_key()?;
        connections::load_settings_encrypted(&connections::get_settings_enc_path(&app_handle), &key)?
    };
    if providerId.trim() == "gemini" {
        return Err("Gemini's model list is not fetched here; type a model name.".to_string());
    }
    settings.ai_provider = providerId;
    let provider = connections::resolve_ai_provider(&settings)?;
    list_models_for_provider(&provider).await
}

#[tauri::command]
async fn get_mongodb_version(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<String, String> {
    get_mongodb_version_impl(&state, &id).await
}

#[tauri::command]
async fn start_mongosh_session(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    connection_id: String,
    uri: String,
    database: String,
    mongosh_path: String,
    window_id: Option<String>,
) -> Result<MongoshSessionInfo, String> {
    use tauri::Manager;
    let app_data_dir = app_handle.path().app_data_dir().ok();
    let resolved_path = toolsetup::resolve_mongosh_executable(&mongosh_path, app_data_dir.as_deref());
    start_mongosh_session_impl(
        &state,
        &connection_id,
        &uri,
        &database,
        &resolved_path,
        window_id.as_deref().unwrap_or_default(),
    )
    .await
}

#[tauri::command]
async fn run_mongosh_command(
    state: tauri::State<'_, AppState>,
    session_id: String,
    command: String,
) -> Result<MongoshCommandOutput, String> {
    run_mongosh_command_impl(&state, &session_id, &command).await
}

/// Resolves once `session_id` is not running a command.
///
/// A shell that reopens — a window refresh, a tab moved to another window —
/// can find a command recorded as running whose caller is gone, and nothing
/// else would ever tell it when that command ends. The command holds
/// `command_lock` for as long as it runs, so waiting on that lock is the
/// honest signal. Stopping the session ends the command and releases the lock,
/// so this resolves then too.
#[tauri::command]
async fn await_mongosh_idle(
    state: tauri::State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    let session = get_mongosh_session(&state, &session_id)?;
    let _idle = session.command_lock.lock().await;
    Ok(())
}

#[tauri::command]
async fn run_mongosh_script(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    connection_id: String,
    uri: String,
    database: String,
    mongosh_path: String,
    script: String,
    session_id: Option<String>,
) -> Result<MongoshCommandOutput, String> {
    use tauri::Manager;
    // Exactly as `start_mongosh_session` does. An app-managed mongosh is not
    // necessarily on PATH, so falling back to the bare name meant a warm
    // session started from the managed binary while every multi-line script
    // failed with "Failed to run mongosh" (#359 review).
    let app_data_dir = app_handle.path().app_data_dir().ok();
    let resolved_path = toolsetup::resolve_mongosh_executable(&mongosh_path, app_data_dir.as_deref());
    run_mongosh_script_impl(
        &state,
        &connection_id,
        &uri,
        &database,
        &resolved_path,
        &script,
        session_id.as_deref(),
    )
    .await
}

#[tauri::command]
fn get_shell_tab_state(
    state: tauri::State<'_, AppState>,
    tab_id: String,
) -> Result<Option<serde_json::Value>, String> {
    get_shell_tab_state_impl(&state, &tab_id)
}

#[tauri::command]
async fn set_shell_tab_state(
    state: tauri::State<'_, AppState>,
    tab_id: String,
    value: serde_json::Value,
) -> Result<(), String> {
    if let Some(orphan) = set_shell_tab_state_impl(&state, &tab_id, value)? {
        let _ = stop_mongosh_session_impl(&state, &orphan).await;
    }
    Ok(())
}

#[tauri::command]
fn clear_shell_tab_state(state: tauri::State<'_, AppState>, tab_id: String) -> Result<(), String> {
    clear_shell_tab_state_impl(&state, &tab_id)
}

#[tauri::command]
fn claim_shell_tab_state(
    state: tauri::State<'_, AppState>,
    tab_id: String,
    window_id: String,
) -> Result<Option<serde_json::Value>, String> {
    claim_shell_tab_state_impl(&state, &tab_id, &window_id)
}

#[tauri::command]
fn disown_shell_tab_state(
    state: tauri::State<'_, AppState>,
    tab_id: String,
    window_id: String,
) -> Result<(), String> {
    disown_shell_tab_state_impl(&state, &tab_id, &window_id)
}

/// Close a tab's shell for good: take its state and stop the child it named,
/// so the read and the removal cannot be reordered against each other.
#[tauri::command]
async fn close_shell_tab_session(
    state: tauri::State<'_, AppState>,
    tab_id: String,
) -> Result<(), String> {
    let session_id = take_shell_tab_state_impl(&state, &tab_id)?.and_then(|v| {
        v.get("sessionId")
            .and_then(|s| s.as_str())
            .map(|s| s.to_string())
    });
    if let Some(session_id) = session_id {
        let _ = stop_mongosh_session_impl(&state, &session_id).await;
    }
    Ok(())
}

#[tauri::command]
fn rename_shell_tab_state(
    state: tauri::State<'_, AppState>,
    old_id: String,
    new_id: String,
) -> Result<(), String> {
    rename_shell_tab_state_impl(&state, &old_id, &new_id)
}

#[tauri::command]
async fn stop_mongosh_session(
    state: tauri::State<'_, AppState>,
    session_id: String,
) -> Result<(), String> {
    stop_mongosh_session_impl(&state, &session_id).await
}

#[tauri::command]
async fn disconnect_db(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    use tauri::Emitter;
    disconnect_db_impl(&state, &id).await?;
    let connections = connection_list_impl(&state)?;
    // Broadcast is best-effort: a window that misses this event picks up
    // current connection metadata the next time it connects or calls
    // `set_connection_meta` itself.
    let _ = app_handle.emit("connections-changed", ConnectionsChangedPayload { connections });
    Ok(())
}

/// `connection_list` command: thin wrapper over `connection_list_impl`
/// (final whole-branch review, Fix 2). Unlike `disconnect_db`/
/// `set_connection_meta`, this never broadcasts — it's a plain read, called
/// once by App.tsx's boot effect (after `workspace_get` resolves) so a
/// freshly spawned window sees every connection already live in the session
/// immediately, instead of rendering a `ReconnectBanner` for a
/// restored-but-actually-live profile and inviting a duplicate `connect_db`.
#[tauri::command]
async fn connection_list(state: tauri::State<'_, AppState>) -> Result<Vec<ConnectionEntry>, String> {
    connection_list_impl(&state)
}

#[tauri::command]
async fn set_connection_meta(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
    profile_id: String,
    name: String,
    mode: connections::ConnectionMode,
) -> Result<(), String> {
    use tauri::Emitter;
    // Frontend-initiated (sidebar/Connection Manager/quick-connect) -- never
    // an MCP agent connection, which flows through `mcp_tools::connect_impl`
    // instead and passes `via_mcp: true` directly. `mode` is the profile's
    // `connection_mode` at the moment it was connected (#188) -- the
    // frontend has the profile it just connected with, so it supplies this
    // rather than the backend re-reading the (encrypted) profile store.
    // #188 security review Fix 5: this command is renderer-callable with an
    // ARBITRARY `mode` -- a hostile/compromised renderer could call it
    // directly and claim `Normal` for a connection it knows is production.
    // That's a trust edge consistent with this feature's accepted model
    // (see write_guard.rs's module doc: "an opt-in production safeguard,
    // not a security boundary against a hostile local user"), not a gap
    // introduced by this fix wave.
    set_connection_meta_impl(&state, &id, &profile_id, &name, false, mode)?;
    let connections = connection_list_impl(&state)?;
    // Broadcast is best-effort: a window that misses this event picks up
    // current connection metadata the next time it connects or calls
    // `set_connection_meta` itself.
    let _ = app_handle.emit("connections-changed", ConnectionsChangedPayload { connections });
    Ok(())
}

#[tauri::command]
async fn list_databases(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<Vec<String>, String> {
    list_databases_impl(&state, &id).await
}

#[tauri::command]
async fn list_collections(
    state: tauri::State<'_, AppState>,
    id: String,
    db: String,
) -> Result<Vec<CollectionInfo>, String> {
    list_collections_impl(&state, &id, &db).await
}

#[tauri::command]
async fn list_indexes(
    state: tauri::State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
) -> Result<Vec<IndexInfo>, String> {
    list_indexes_impl(&state, &id, &db, &collection).await
}

#[tauri::command]
async fn db_stats(
    state: tauri::State<'_, AppState>,
    id: String,
    db: String,
) -> Result<db::stats::DbStatsUi, String> {
    db::stats::db_stats_impl(&state, &id, &db).await
}

#[tauri::command]
async fn coll_stats(
    state: tauri::State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
) -> Result<db::stats::CollStatsUi, String> {
    db::stats::coll_stats_impl(&state, &id, &db, &collection).await
}

#[tauri::command]
async fn index_stats(
    state: tauri::State<'_, AppState>,
    id: String,
    db: String,
    collection: String,
) -> Result<Vec<db::stats::IndexStatUi>, String> {
    db::stats::index_stats_impl(&state, &id, &db, &collection).await
}

// ── Cluster monitoring ────────────────────────────────────────────────────────

#[tauri::command]
async fn server_status(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<monitoring::ServerStatus, String> {
    monitoring::server_status_impl(&state, &id).await
}

#[tauri::command]
async fn current_ops(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<Vec<monitoring::CurrentOp>, String> {
    monitoring::current_ops_impl(&state, &id).await
}

#[tauri::command]
async fn repl_set_status(
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<monitoring::ReplSetStatus, String> {
    monitoring::repl_set_status_impl(&state, &id).await
}

#[tauri::command]
async fn kill_op(
    state: tauri::State<'_, AppState>,
    id: String,
    opid: monitoring::OpId,
) -> Result<(), String> {
    monitoring::kill_op_impl(&state, &id, opid).await
}

#[tauri::command]
async fn get_profiling_status(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
) -> Result<monitoring::ProfilingStatus, String> {
    monitoring::profiling_status_impl(&state, &id, &database).await
}

#[tauri::command]
async fn set_profiling_level(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    level: i32,
    slow_ms: i32,
) -> Result<monitoring::ProfilingStatus, String> {
    monitoring::set_profiling_level_impl(&state, &id, &database, level, slow_ms).await
}

#[tauri::command]
async fn read_profile(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    limit: i64,
) -> Result<Vec<monitoring::ProfileEntry>, String> {
    monitoring::read_profile_impl(&state, &id, &database, limit).await
}

// ── User & role management ────────────────────────────────────────────────────

#[tauri::command]
async fn list_users(
    state: tauri::State<'_, AppState>,
    id: String,
    database: Option<String>,
) -> Result<Vec<MongoUser>, String> {
    list_users_impl(&state, &id, database.as_deref()).await
}

#[tauri::command]
async fn create_user(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    username: String,
    password: String,
    roles: Vec<RoleSpec>,
) -> Result<(), String> {
    create_user_impl(&state, &id, &database, &username, &password, &roles).await
}

#[tauri::command]
async fn update_user(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    username: String,
    password: Option<String>,
    roles: Option<Vec<RoleSpec>>,
) -> Result<(), String> {
    update_user_impl(&state, &id, &database, &username, password.as_deref(), roles.as_deref()).await
}

#[tauri::command]
async fn drop_user(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    username: String,
) -> Result<(), String> {
    drop_user_impl(&state, &id, &database, &username).await
}

#[tauri::command]
async fn list_roles(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
) -> Result<Vec<RoleInfo>, String> {
    list_roles_impl(&state, &id, &database).await
}

#[tauri::command]
async fn grant_roles(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    username: String,
    roles: Vec<RoleSpec>,
) -> Result<(), String> {
    grant_roles_impl(&state, &id, &database, &username, &roles).await
}

#[tauri::command]
async fn revoke_roles(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    username: String,
    roles: Vec<RoleSpec>,
) -> Result<(), String> {
    revoke_roles_impl(&state, &id, &database, &username, &roles).await
}

#[tauri::command]
async fn list_custom_roles(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
) -> Result<Vec<CustomRole>, String> {
    list_custom_roles_impl(&state, &id, &database).await
}

#[tauri::command]
async fn create_role(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    role: String,
    privileges: Vec<Privilege>,
    roles: Vec<RoleSpec>,
) -> Result<(), String> {
    create_role_impl(&state, &id, &database, &role, &privileges, &roles).await
}

#[tauri::command]
async fn update_role(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    role: String,
    privileges: Vec<Privilege>,
    roles: Vec<RoleSpec>,
) -> Result<(), String> {
    update_role_impl(&state, &id, &database, &role, &privileges, &roles).await
}

#[tauri::command]
async fn drop_role(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    role: String,
) -> Result<(), String> {
    drop_role_impl(&state, &id, &database, &role).await
}

#[tauri::command]
async fn execute_mql_query(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    filter: String,
    sort: String,
    projection: Option<String>,
    limit: i64,
    skip: i64,
    collation: Option<String>,
) -> Result<Vec<String>, String> {
    execute_mql_query_collated(
        &state,
        &id,
        &database,
        &collection,
        &filter,
        &sort,
        projection.as_deref().unwrap_or("{}"),
        limit,
        skip,
        collation.as_deref(),
    )
    .await
}

/// The whole document a filter (an `_id`) matches, whatever projection a tab
/// shows: the before-image a collection's History keeps of a write. Its own
/// command so it is never mistaken for the grid's find.
#[tauri::command]
async fn read_document(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    filter: String,
    as_bson: Option<bool>,
) -> Result<Option<String>, String> {
    crate::db::query::read_document_impl(&state, &id, &database, &collection, &filter, as_bson.unwrap_or(false)).await
}

#[tauri::command]
async fn count_documents(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    filter: String,
    collation: Option<String>,
) -> Result<u64, String> {
    count_documents_collated(&state, &id, &database, &collection, &filter, collation.as_deref()).await
}

#[tauri::command]
async fn start_collection_export(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    format: String,
    path: String,
    options: Option<crate::db::export::options::ExportOptions>,
) -> Result<TaskInfo, String> {
    start_collection_export_impl(&state, &id, &database, &collection, &format, &path, options)
        .await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn start_filtered_export(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    format: String,
    path: String,
    filter: String,
    sort: String,
    projection: String,
    pipeline: String,
    skip: Option<u64>,
    limit: Option<i64>,
    options: Option<crate::db::export::options::ExportOptions>,
) -> Result<TaskInfo, String> {
    start_filtered_export_impl(
        &state,
        &id,
        &database,
        &collection,
        &format,
        &path,
        &filter,
        &sort,
        &projection,
        &pipeline,
        skip,
        limit,
        options,
    )
    .await
}

#[tauri::command]
async fn sample_export_fields(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    filter: String,
    pipeline: String,
    collation: Option<String>,
) -> Result<Vec<String>, String> {
    sample_export_fields_impl(&state, &id, &database, &collection, &filter, &pipeline, collation.as_deref()).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn preview_export(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    format: String,
    filter: String,
    sort: String,
    projection: String,
    pipeline: String,
    options: Option<crate::db::export::options::ExportOptions>,
) -> Result<String, String> {
    preview_export_impl(
        &state,
        &id,
        &database,
        &collection,
        &format,
        &filter,
        &sort,
        &projection,
        &pipeline,
        options,
    )
    .await
}

#[tauri::command]
async fn format_current_docs(
    docs: Vec<serde_json::Value>,
    format: String,
    options: Option<crate::db::export::options::ExportOptions>,
    path: Option<String>,
) -> Result<Option<String>, String> {
    format_current_docs_impl(docs, &format, options, path).await
}

#[tauri::command]
async fn list_export_tasks(state: tauri::State<'_, AppState>) -> Result<Vec<TaskInfo>, String> {
    let mut tasks: Vec<TaskInfo> = state.tasks.lock_safe()?.values().cloned().collect();
    tasks.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    Ok(tasks)
}

#[tauri::command]
async fn clear_finished_export_tasks(
    state: tauri::State<'_, AppState>,
) -> Result<Vec<TaskInfo>, String> {
    state
        .tasks
        .lock()
        .unwrap()
        .retain(|_, task| task.status == "running");
    let mut tasks: Vec<TaskInfo> = state.tasks.lock_safe()?.values().cloned().collect();
    tasks.sort_by(|a, b| b.created_at_ms.cmp(&a.created_at_ms));
    Ok(tasks)
}

#[tauri::command]
async fn cancel_task(state: tauri::State<'_, AppState>, id: String) -> Result<(), String> {
    state.cancel_or_ack(&id)
}

#[tauri::command]
async fn preflight_copy(
    state: tauri::State<'_, AppState>,
    source_id: String,
    source_db: String,
    source_collections: Vec<String>,
    targets: Vec<CopyTargetRef>,
) -> Result<db::copy::PreflightResult, String> {
    preflight_copy_impl(&state, &source_id, &source_db, source_collections, targets).await
}

#[tauri::command]
async fn start_compare(
    state: tauri::State<'_, AppState>,
    request: db::compare::CompareRequest,
) -> Result<TaskInfo, String> {
    db::compare::start_compare_impl(&state, request).await
}

#[tauri::command]
async fn get_comparison(
    state: tauri::State<'_, AppState>,
    task_id: String,
    kind: db::compare::DiffKind,
    skip: usize,
    limit: usize,
) -> Result<db::compare::ComparisonPage, String> {
    db::compare::get_comparison_impl(&state, &task_id, kind, skip, limit)
}

#[tauri::command]
async fn start_sync(
    state: tauri::State<'_, AppState>,
    task_id: String,
    choice: db::compare::SyncChoice,
    confirmed: Option<bool>,
) -> Result<TaskInfo, String> {
    db::compare::start_sync_impl(&state, &task_id, choice, confirmed.unwrap_or(false)).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn start_collection_copy(
    state: tauri::State<'_, AppState>,
    source_id: String,
    source_db: String,
    source_collection: String,
    target_id: String,
    target_db: String,
    target_collection: String,
    filter: Option<String>,
    include_indexes: bool,
    conflict_mode: String,
) -> Result<TaskInfo, String> {
    start_collection_copy_impl(
        &state, &source_id, &source_db, &source_collection,
        &target_id, &target_db, &target_collection,
        filter, include_indexes, conflict_mode,
    ).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn start_database_copy(
    state: tauri::State<'_, AppState>,
    source_id: String,
    source_db: String,
    target_id: String,
    target_db: String,
    collections: Option<Vec<String>>,
    include_indexes: bool,
    include_views: bool,
    conflict_mode: String,
) -> Result<TaskInfo, String> {
    start_database_copy_impl(
        &state, &source_id, &source_db, &target_id, &target_db,
        collections, include_indexes, include_views, conflict_mode,
    ).await
}

#[tauri::command]
async fn execute_aggregate(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    pipeline: String,
    // `Option<bool>` (see `delete_many`'s comment): missing key -> `false`.
    // #188 review Fix 1: only matters when `pipeline` carries a $out/$merge
    // stage — see `execute_aggregate_impl`'s doc comment.
    confirmed: Option<bool>,
    collation: Option<String>,
) -> Result<Vec<String>, String> {
    execute_aggregate_collated(&state, &id, &database, &collection, &pipeline, confirmed.unwrap_or(false), collation.as_deref()).await
}

#[tauri::command]
async fn create_collection(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
) -> Result<(), String> {
    create_collection_impl(&state, &id, &database, &collection).await
}

#[tauri::command]
async fn create_view(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    view_name: String,
    source_collection: String,
    pipeline: String,
) -> Result<(), String> {
    create_view_impl(
        &state,
        &id,
        &database,
        &view_name,
        &source_collection,
        &pipeline,
    )
    .await
}

#[tauri::command]
async fn drop_collection(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    // `Option<bool>` (see `delete_many`'s comment): missing key -> `false`.
    confirmed: Option<bool>,
) -> Result<(), String> {
    drop_collection_impl(&state, &id, &database, &collection, confirmed.unwrap_or(false)).await
}

#[tauri::command]
async fn rename_collection(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    from: String,
    to: String,
    confirmed: Option<bool>,
) -> Result<(), String> {
    rename_collection_impl(&state, &id, &database, &from, &to, confirmed.unwrap_or(false)).await
}

#[tauri::command]
async fn get_collection_options(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
) -> Result<CollectionValidation, String> {
    get_collection_options_impl(&state, &id, &database, &collection).await
}

#[tauri::command]
async fn set_validator(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    validator: String,
    validation_level: String,
    validation_action: String,
) -> Result<(), String> {
    set_validator_impl(
        &state,
        &id,
        &database,
        &collection,
        &validator,
        &validation_level,
        &validation_action,
    )
    .await
}

#[tauri::command]
async fn drop_database(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    confirmed: Option<bool>,
) -> Result<(), String> {
    drop_database_impl(&state, &id, &database, confirmed.unwrap_or(false)).await
}

#[tauri::command]
async fn rename_database(
    state: tauri::State<'_, AppState>,
    id: String,
    from: String,
    to: String,
    drop_source: bool,
    confirmed: Option<bool>,
) -> Result<DatabaseRenameResult, String> {
    rename_database_impl(&state, &id, &from, &to, drop_source, confirmed.unwrap_or(false)).await
}

#[tauri::command]
async fn explain_mql_query(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    filter: String,
    collation: Option<String>,
) -> Result<String, String> {
    explain_mql_query_collated(&state, &id, &database, &collection, &filter, collation.as_deref()).await
}

#[tauri::command]
async fn explain_aggregate_query(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    pipeline: String,
    collation: Option<String>,
) -> Result<String, String> {
    explain_aggregate_query_collated(&state, &id, &database, &collection, &pipeline, collation.as_deref()).await
}

#[tauri::command]
async fn analyze_schema(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    sample_size: i64,
    first: Option<bool>,
) -> Result<String, String> {
    db::schema::analyze_schema_sampled(&state, &id, &database, &collection, sample_size, first.unwrap_or(false)).await
}

/// No `state` param: preview only exercises the pure template engine
/// (`parse_template` + `generate_doc`), never a connection.
#[tauri::command]
async fn preview_generated_documents(
    template: String,
    count: Option<u8>,
    seed: Option<u64>,
) -> Result<Vec<String>, String> {
    db::generate::preview_generated_documents_impl(&template, count, seed)
}

#[tauri::command]
async fn infer_generate_template(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    sample_size: Option<i64>,
) -> Result<String, String> {
    db::generate::infer_generate_template_impl(&state, &id, &database, &collection, sample_size)
        .await
}

#[tauri::command]
async fn create_index(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    spec: String,
    commit_quorum: Option<String>,
) -> Result<(), String> {
    db::metadata::create_index_spec_impl(
        &state,
        &id,
        &database,
        &collection,
        &spec,
        commit_quorum.as_deref(),
    )
    .await
}

#[tauri::command]
async fn set_index_expiry(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    index_name: String,
    expire_after_seconds: i64,
) -> Result<(), String> {
    db::metadata::set_index_expiry_impl(
        &state,
        &id,
        &database,
        &collection,
        &index_name,
        expire_after_seconds,
    )
    .await
}

#[tauri::command]
async fn set_index_option(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    index_name: String,
    option: db::metadata::IndexOption,
    value: bool,
) -> Result<(), String> {
    db::metadata::set_index_option_impl(
        &state,
        &id,
        &database,
        &collection,
        &index_name,
        option,
        value,
    )
    .await
}

#[tauri::command]
async fn delete_index(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    index_name: String,
) -> Result<(), String> {
    delete_index_impl(&state, &id, &database, &collection, &index_name).await
}

#[tauri::command]
async fn delete_document(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    filter: String,
) -> Result<db::documents::DocumentWrite, String> {
    db::documents::delete_document_with_before_impl(&state, &id, &database, &collection, &filter).await
}

#[tauri::command]
async fn run_transaction(
    state: tauri::State<'_, AppState>,
    id: String,
    ops: Vec<db::transaction::TransactionOp>,
    commit: bool,
    confirmed: Option<bool>,
) -> Result<db::transaction::TransactionResult, String> {
    db::transaction::run_transaction_impl(&state, &id, ops, commit, confirmed.unwrap_or(false)).await
}

#[tauri::command]
async fn delete_many(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    filter: String,
    // `Option<bool>` (not a raw `#[serde(default)]` attribute — Tauri's
    // per-parameter command args don't support serde field attributes,
    // only `Deserialize`-derived struct fields do; see mcp_tools.rs's
    // `_confirm` for that pattern) so an omitted key defaults to `false`
    // rather than the IPC layer rejecting the call outright.
    confirmed: Option<bool>,
    collation: Option<String>,
) -> Result<u64, String> {
    delete_many_collated(&state, &id, &database, &collection, &filter, confirmed.unwrap_or(false), collation.as_deref()).await
}

#[tauri::command]
async fn update_many(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    filter: String,
    update: String,
    confirmed: Option<bool>,
    collation: Option<String>,
) -> Result<u64, String> {
    update_many_collated(&state, &id, &database, &collection, &filter, &update, confirmed.unwrap_or(false), collation.as_deref()).await
}

#[tauri::command]
async fn list_gridfs_files(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    bucket: String,
) -> Result<String, String> {
    list_gridfs_files_impl(&state, &id, &database, &bucket).await
}

#[tauri::command]
async fn download_gridfs_file(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    bucket: String,
    file_id: String,
    dest_path: String,
    total_bytes: Option<u64>,
    on_progress: tauri::ipc::Channel<GridFsTransferProgress>,
) -> Result<u64, String> {
    let emit = |update: GridFsTransferProgress| {
        let _ = on_progress.send(update);
    };
    download_gridfs_file_impl(
        &state,
        &id,
        &database,
        &bucket,
        &file_id,
        &dest_path,
        total_bytes,
        Some(&emit),
    )
    .await
}

#[tauri::command]
async fn upload_gridfs_file(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    bucket: String,
    source_path: String,
    filename: Option<String>,
    metadata_json: Option<String>,
    content_type: Option<String>,
    on_progress: tauri::ipc::Channel<GridFsTransferProgress>,
) -> Result<String, String> {
    let emit = |update: GridFsTransferProgress| {
        let _ = on_progress.send(update);
    };
    upload_gridfs_file_impl(
        &state,
        &id,
        &database,
        &bucket,
        &source_path,
        filename.as_deref(),
        metadata_json.as_deref(),
        content_type.as_deref(),
        Some(&emit),
    )
    .await
}

#[tauri::command]
async fn delete_gridfs_file(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    bucket: String,
    file_id: String,
) -> Result<(), String> {
    delete_gridfs_file_impl(&state, &id, &database, &bucket, &file_id).await
}

#[tauri::command]
async fn insert_document(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    document: String,
) -> Result<String, String> {
    insert_document_impl(&state, &id, &database, &collection, &document).await
}

#[tauri::command]
async fn preview_import(
    source: crate::db::import::ImportSourceArg,
    format: String,
    csv_options: Option<crate::db::documents::CsvImportOptions>,
    limit: Option<usize>,
) -> Result<crate::db::import::ImportPreview, String> {
    preview_import_impl(source, &format, csv_options, limit.unwrap_or(20)).await
}

#[tauri::command]
#[allow(clippy::too_many_arguments)]
async fn start_import_task(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    source: crate::db::import::ImportSourceArg,
    format: String,
    csv_options: Option<crate::db::documents::CsvImportOptions>,
    mode: String,
) -> Result<TaskInfo, String> {
    start_import_task_impl(
        &state,
        &id,
        &database,
        &collection,
        source,
        &format,
        csv_options,
        &mode,
    )
    .await
}

#[tauri::command]
async fn start_generate_task(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    template: String,
    count: u32,
    seed: Option<u64>,
) -> Result<TaskInfo, String> {
    db::generate::start_generate_task_impl(
        &state,
        &id,
        &database,
        &collection,
        &template,
        count,
        seed,
    )
    .await
}

#[tauri::command]
/// Save an edited document as a field-level update (#275).
///
/// Takes the document as it was loaded *and* as it was edited, rather than one
/// replacement: the grid may be showing a projection, and replacing the stored
/// document with a partial view deleted every field the projection left out.
#[allow(clippy::too_many_arguments)]
async fn update_document(
    state: tauri::State<'_, AppState>,
    id: String,
    database: String,
    collection: String,
    filter: String,
    original: String,
    edited: String,
    // The find projection the row came back under, so the backend knows which
    // parts of `original` are complete: `{"address": 1}` includes the whole
    // sub-document while `{"address.city": 1}` does not, and a removal has to
    // tell those apart. `None` means the shape cannot be known — the rows came
    // from an aggregation — and nothing is then assumed complete.
    projection: Option<String>,
) -> Result<db::documents::DocumentWrite, String> {
    db::documents::update_document_with_before_impl(
        &state,
        &id,
        &database,
        &collection,
        &filter,
        &original,
        &edited,
        projection.as_deref(),
    )
    .await
}

#[tauri::command]
async fn load_connection_profiles(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<connections::ConnectionProfile>, String> {
    let key = state.require_key()?;
    connections::load_profiles_encrypted(&connections::get_profiles_enc_path(&app_handle), &key)
}

/// Whether saving `incoming` over an existing profile would move its server
/// (uri or ssh) while a live connection still depends on the old one.
///
/// The connection editor cannot make connect-and-save atomic across windows
/// (#371): another window can hold a live connection to this profile while the
/// save is in flight, and overwriting the server out from under it would leave
/// that session — and its restored tabs on the next launch — pointing at a
/// different database than the profile now names. Only a server change matters;
/// renaming, recolouring or changing the connection mode of a live profile is
/// harmless and stays allowed.
/// A mongodb URI reduced to a form two equivalent URIs share, for deciding
/// whether a save actually moves the server.
///
/// `normalize_mongodb_uri_options` folds equivalent option spellings
/// (`ssl`→`tls`, …) but keeps option ORDER, so a profile imported or saved with
/// its query options in a different order than the editor's `buildUri` emits
/// would otherwise read as a server change on a rename-only edit (#384 review).
/// Sorting the query options removes that false difference. Host order and
/// other deeper equivalences are deliberately not canonicalized here — this
/// stays a conservative comparison whose worst case is asking the user to
/// disconnect before a metadata edit, never missing a real server change.
fn canonical_connection_uri(uri: &str) -> String {
    let normalized = connections::normalize_mongodb_uri_options(uri);
    let (base, rest) = match normalized.split_once('?') {
        None => return normalized,
        Some(parts) => parts,
    };
    let (query, fragment) = match rest.split_once('#') {
        Some((q, f)) => (q, Some(f)),
        None => (rest, None),
    };
    // Lower-case the option KEY (MongoDB option names are case-insensitive, and
    // the normalizer only lower-cases the ones it rewrites, so `TLS` vs `tls`
    // would otherwise read as different — #384 review). Values are left as-is,
    // since option values (tag sets, file paths) are case-sensitive.
    let canonical_param = |p: &str| match p.split_once('=') {
        Some((k, v)) => format!("{}={}", k.to_ascii_lowercase(), v),
        None => p.to_ascii_lowercase(),
    };
    let key_of = |p: &str| p.split_once('=').map(|(k, _)| k).unwrap_or(p).to_string();
    // Sort by key only, and stably. Sorting the whole `key=value` string would
    // reorder repeated `readPreferenceTags`, whose URI order MongoDB honors as
    // ordered read-routing fallbacks — so a change to that order on a live
    // profile would wrongly canonicalize as unchanged and slip past the guard
    // (#384 review). A stable sort by key canonicalizes the order of distinct
    // options while preserving the relative order of any repeated one.
    let mut params: Vec<String> = query
        .split('&')
        .filter(|p| !p.is_empty())
        .map(canonical_param)
        .collect();
    params.sort_by(|a, b| key_of(a).cmp(&key_of(b)));
    let mut out = format!("{base}?{}", params.join("&"));
    if let Some(f) = fragment {
        out.push('#');
        out.push_str(f);
    }
    out
}

/// The SSH tunnel as it actually affects routing: a disabled config reaches the
/// server exactly as no config does, because `connect_db` gates the tunnel on
/// `enabled` (see `establish` in connections.rs). Comparing the raw
/// `Option<SshConfig>` would read `Some(disabled)` vs `None` as a server change
/// and refuse a rename- or color-only edit on a live profile whose stored SSH is
/// present but turned off (#384 review).
fn effective_ssh(
    ssh: Option<&crate::ssh_tunnel::SshConfig>,
) -> Option<&crate::ssh_tunnel::SshConfig> {
    ssh.filter(|c| c.enabled)
}

/// A hold on a saved profile, from before its server is read until the
/// connection made with it is gone (#371). While one exists, `store_profile`
/// will not move that profile to another server. Dropping it lets go, so a
/// connect that fails or is abandoned never leaves the profile stuck.
pub(crate) struct ProfileClaim<'a> {
    state: &'a AppState,
    key: String,
    profile_id: String,
}

impl<'a> ProfileClaim<'a> {
    pub(crate) fn take(state: &'a AppState, profile_id: &str) -> Result<Self, String> {
        let claim = Self { state, key: Uuid::new_v4().to_string(), profile_id: profile_id.to_string() };
        state.profile_claims.lock_safe()?.insert(claim.key.clone(), claim.profile_id.clone());
        Ok(claim)
    }

    /// Keep holding the profile as `connection_id`, until `disconnect_db_impl`.
    pub(crate) fn hand_to(self, connection_id: &str) -> Result<(), String> {
        self.state.profile_claims.lock_safe()?.insert(connection_id.to_string(), self.profile_id.clone());
        Ok(())
    }
}

impl Drop for ProfileClaim<'_> {
    fn drop(&mut self) {
        if let Ok(mut claims) = self.state.profile_claims.lock_safe() {
            claims.remove(&self.key);
        }
    }
}

/// Hold a profile the frontend is about to connect with, refusing if its
/// server is no longer the one the frontend read. That closes the other order
/// of the same race: a save that finished just before this connect began would
/// otherwise leave it opening the old server under the new profile.
///
/// `saved_uri` is the URI as stored, not the one to connect with, which may
/// carry a password the user was asked for.
pub(crate) fn claim_saved_profile<'a>(
    state: &'a AppState,
    path: &std::path::Path,
    profile_id: &str,
    saved_uri: &str,
    ssh: Option<&ssh_tunnel::SshConfig>,
) -> Result<ProfileClaim<'a>, String> {
    let claim = ProfileClaim::take(state, profile_id)?;
    // With the vault locked there is nothing to compare, and nothing can be
    // saved either.
    let key = *state.vault_key.lock_safe()?;
    if let Some(key) = key {
        let profiles = connections::load_profiles_encrypted(path, &key)?;
        if profiles.iter().any(|p| p.id == profile_id && server_differs(p, saved_uri, ssh)) {
            return Err(
                "This connection was changed in another window. Check its settings, then connect again.".to_string(),
            );
        }
    }
    Ok(claim)
}

/// Whether `uri` and `ssh` reach a different server than `profile` does.
fn server_differs(
    profile: &connections::ConnectionProfile,
    uri: &str,
    ssh: Option<&ssh_tunnel::SshConfig>,
) -> bool {
    canonical_connection_uri(&profile.uri) != canonical_connection_uri(uri)
        || effective_ssh(profile.ssh.as_ref()) != effective_ssh(ssh)
}

fn would_retarget_live_profile(
    existing: &connections::ConnectionProfile,
    incoming: &connections::ConnectionProfile,
    meta: &std::collections::HashMap<String, ConnectionMeta>,
) -> bool {
    server_differs(existing, &incoming.uri, incoming.ssh.as_ref()) && meta.values().any(|m| m.profile_id == incoming.id)
}

#[tauri::command]
async fn save_connection_profile(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    mut profile: connections::ConnectionProfile,
    connection_id: Option<String>,
) -> Result<(), String> {
    let started = Instant::now();
    let profile_id = profile.id.clone();
    let profile_name = profile.name.clone();
    let result = save_connection_profile_inner(&app_handle, &state, &mut profile, connection_id.as_deref()).await;
    audit::maybe_record_result(
        &state,
        Some(&profile_id),
        None,
        None,
        "save_connection_profile",
        audit::OpClass::Write,
        Some("ui"),
        started,
        &format!("save connection profile {profile_name}"),
        None,
        &result,
    );
    result
}

async fn save_connection_profile_inner(
    app_handle: &tauri::AppHandle,
    state: &AppState,
    profile: &mut connections::ConnectionProfile,
    connection_id: Option<&str>,
) -> Result<(), String> {
    let meta_path = connections::get_vault_meta_path(app_handle);
    let (_vault_lock, key) = lock_vault_and_get_key_async(state, &meta_path).await?;
    store_profile(state, &connections::get_profiles_enc_path(app_handle), &key, profile, connection_id)
}

/// Write `profile` to the store, refusing to move the server of one that is
/// live or being connected (#371 / #383 review).
///
/// The claims stay locked until the file is written. A connect takes its claim
/// before it reads the profile, so it either gets in first and is seen here, or
/// waits and reads what this wrote.
///
/// `connection_id` is the connection these settings were tried on, if any. It
/// becomes the profile's with this write, and holds it from here on.
pub(crate) fn store_profile(
    state: &AppState,
    path: &std::path::Path,
    key: &[u8; 32],
    profile: &mut connections::ConnectionProfile,
    connection_id: Option<&str>,
) -> Result<(), String> {
    let mut claims = state.profile_claims.lock_safe()?;
    let mut profiles = connections::load_profiles_encrypted(path, key)?;
    profile.uri = connections::normalize_mongodb_uri_options(&profile.uri);
    if let Some(pos) = profiles.iter().position(|p| p.id == profile.id) {
        let claimed = claims.values().any(|id| *id == profile.id)
            && server_differs(&profiles[pos], &profile.uri, profile.ssh.as_ref());
        let meta = state.connection_meta.lock_safe()?;
        if claimed || would_retarget_live_profile(&profiles[pos], profile, &meta) {
            return Err(
                "This connection is open in another window. Close it there before changing its server, so that session isn't left pointing at the old one."
                    .to_string(),
            );
        }
        profiles[pos] = profile.clone();
    } else {
        profiles.push(profile.clone());
    }
    connections::save_profiles_encrypted(path, key, &profiles)?;
    if let Some(id) = connection_id {
        claims.insert(id.to_string(), profile.id.clone());
    }
    Ok(())
}

#[tauri::command]
async fn delete_connection_profile(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<(), String> {
    let meta_path = connections::get_vault_meta_path(&app_handle);
    let (_vault_lock, key) = lock_vault_and_get_key_async(&state, &meta_path).await?;
    let path = connections::get_profiles_enc_path(&app_handle);
    let mut profiles = connections::load_profiles_encrypted(&path, &key)?;
    profiles.retain(|p| p.id != id);
    connections::save_profiles_encrypted(&path, &key, &profiles)
}

#[tauri::command]
async fn server_account_list(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<Vec<server::accounts::ServerAccountView>, String> {
    let path = connections::get_server_accounts_path(&app_handle);
    server::commands::account_list_impl(&state, &path)
}

#[tauri::command]
async fn server_account_save(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    account: server::accounts::ServerAccountInput,
) -> Result<server::accounts::ServerAccountView, String> {
    let started = Instant::now();
    let summary = format!("save MQLens Server account {}", account.name.trim());
    let path = connections::get_server_accounts_path(&app_handle);
    let result = server::commands::account_save_impl(&state, &path, account).await;
    audit::maybe_record_result(
        &state,
        None,
        None,
        None,
        "server_account_save",
        audit::OpClass::Write,
        Some("ui"),
        started,
        &summary,
        None,
        &result,
    );
    result
}

#[tauri::command]
async fn server_account_delete(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    id: String,
) -> Result<server::commands::AccountDeleteResult, String> {
    let started = Instant::now();
    let path = connections::get_server_accounts_path(&app_handle);
    let result = server::commands::account_delete_impl(&state, &path, &id).await;
    audit::maybe_record_result(
        &state,
        None,
        None,
        None,
        "server_account_delete",
        audit::OpClass::Write,
        Some("ui"),
        started,
        &format!("delete MQLens Server account {id}"),
        None,
        &result,
    );
    result
}

#[tauri::command]
async fn server_sign_in(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    account_id: String,
    password: String,
) -> Result<server::accounts::ServerAccountView, String> {
    let started = Instant::now();
    let path = connections::get_server_accounts_path(&app_handle);
    let result = server::commands::sign_in_impl(&state, &path, &account_id, password).await;
    audit::maybe_record_result(
        &state,
        None,
        None,
        None,
        "server_sign_in",
        audit::OpClass::Write,
        Some("ui"),
        started,
        &format!("sign in to MQLens Server account {account_id}"),
        None,
        &result,
    );
    result
}

#[tauri::command]
async fn server_oidc_providers(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    account_id: String,
) -> Result<Vec<server::commands::OidcProviderView>, String> {
    let path = connections::get_server_accounts_path(&app_handle);
    server::commands::oidc_providers_impl(&state, &path, &account_id).await
}

#[tauri::command]
async fn server_oidc_sign_in(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    account_id: String,
    provider_id: String,
    login_id: Option<String>,
) -> Result<server::accounts::ServerAccountView, String> {
    let started = Instant::now();
    let path = connections::get_server_accounts_path(&app_handle);
    let result = server::commands::oidc_sign_in_impl(
        &state,
        &path,
        &account_id,
        &provider_id,
        login_id,
        &oidc_login::system_browser_opener(),
        server::commands::OIDC_SIGN_IN_TIMEOUT,
    )
    .await;
    audit::maybe_record_result(
        &state,
        None,
        None,
        None,
        "server_oidc_sign_in",
        audit::OpClass::Write,
        Some("ui"),
        started,
        &format!("sign in to MQLens Server account {account_id} through an identity provider"),
        None,
        &result,
    );
    result
}

#[tauri::command]
async fn server_connection_mode_set(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    account_id: String,
    remote_id: String,
    mode: connections::ConnectionMode,
) -> Result<server::accounts::ServerAccountView, String> {
    let started = Instant::now();
    let path = connections::get_server_accounts_path(&app_handle);
    let result =
        server::commands::connection_mode_set_impl(&state, &path, &account_id, &remote_id, mode)
            .await;
    audit::maybe_record_result(
        &state,
        None,
        None,
        None,
        "server_connection_mode_set",
        audit::OpClass::Write,
        Some("ui"),
        started,
        &format!("set the mode of MQLens Server connection {remote_id} to {mode:?}"),
        None,
        &result,
    );
    result
}

#[tauri::command]
async fn server_sign_out(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    account_id: String,
) -> Result<server::commands::SignOutResult, String> {
    let started = Instant::now();
    let path = connections::get_server_accounts_path(&app_handle);
    let result = server::commands::sign_out_impl(&state, &path, &account_id).await;
    audit::maybe_record_result(
        &state,
        None,
        None,
        None,
        "server_sign_out",
        audit::OpClass::Write,
        Some("ui"),
        started,
        &format!("sign out of MQLens Server account {account_id}"),
        None,
        &result,
    );
    result
}

#[tauri::command]
async fn server_list_connections(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    account_id: String,
) -> Result<Vec<server::commands::RemoteConnectionView>, String> {
    let path = connections::get_server_accounts_path(&app_handle);
    server::commands::list_connections_impl(&state, &path, &account_id).await
}

#[tauri::command]
async fn server_connect(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    account_id: String,
    remote_id: String,
) -> Result<server::commands::ServerConnectResult, String> {
    let path = connections::get_server_accounts_path(&app_handle);
    server::commands::server_connect_impl(&state, &path, &account_id, &remote_id).await
}

#[tauri::command]
async fn load_app_settings(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<connections::AppSettings, String> {
    let key = state.require_key()?;
    connections::load_settings_encrypted(&connections::get_settings_enc_path(&app_handle), &key)
}

/// Whether a settings change is one a chat panel's provider picker would show.
///
/// Every successful patch used to broadcast, so changing the interface language or
/// the theme made every open panel re-read its options — and the model-list effect
/// that follows sends a *credentialed* request to the selected provider. An
/// unrelated preference should not cause network traffic.
///
/// The fields `ai_provider_options` is built from, plus the built-in credentials.
///
/// The keys are not *in* the options payload, but they decide whether a picker can
/// load its model list at all: a panel whose first listing failed for want of a
/// key stayed stuck on an empty list until it remounted, however many times the
/// key was corrected. A key change is an AI-settings change, which is the line
/// this predicate is drawing — not "does the payload differ byte for byte".
fn ai_options_changed(
    before: &connections::AppSettings,
    after: &connections::AppSettings,
) -> bool {
    before.ai_provider != after.ai_provider
        || before.ai_providers != after.ai_providers
        || before.anthropic_model != after.anthropic_model
        || before.openai_model != after.openai_model
        || before.gemini_model != after.gemini_model
        || before.local_commands != after.local_commands
        || before.anthropic_api_key != after.anthropic_api_key
        || before.openai_api_key != after.openai_api_key
        || before.gemini_api_key != after.gemini_api_key
}

/// Change only the named fields, under the settings write lock.
///
/// The load → merge → save happens here, on one side of the IPC boundary and
/// inside one lock, so concurrent callers — the provider list, the locale, the
/// theme, the shell path — serialize and each sees the other's write.
#[tauri::command]
async fn patch_app_settings(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    patch: serde_json::Value,
) -> Result<connections::AppSettings, String> {
    let meta_path = connections::get_vault_meta_path(&app_handle);
    let (_vault_lock, key) = lock_vault_and_get_key_async(&state, &meta_path).await?;
    let path = connections::get_settings_enc_path(&app_handle);
    let _guard = state.settings_write.lock().map_err(|e| e.to_string())?;
    // The in-process mutex above orders this window's writers; this orders them
    // against a second MQLens, which would otherwise merge into the same image
    // and have one patch discarded by the other's rename.
    let _file_lock = connections::lock_settings_for_write(&path)?;
    let current = connections::load_settings_encrypted(&path, &key)?;
    let merged = connections::merge_settings_patch(&current, &patch)?;
    connections::save_settings_encrypted(&path, &key, &merged)?;
    audit::refresh_policy_from_settings(&state, &merged);
    // Every window keeps its own copy of the provider list; without this, a panel
    // in another pane or window holds a stale one, and deleting the provider it
    // has selected leaves that id selectable until the panel remounts.
    // Best-effort, like `connections-changed`: a window that misses it re-reads
    // the list on its next mount. Only when the picker would actually differ —
    // see `ai_options_changed`.
    if ai_options_changed(&current, &merged) {
        use tauri::Emitter;
        let _ = app_handle.emit("ai-providers-changed", ());
    }
    Ok(merged)
}

#[tauri::command]
async fn save_app_settings(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    settings: connections::AppSettings,
) -> Result<(), String> {
    let meta_path = connections::get_vault_meta_path(&app_handle);
    let (_vault_lock, key) = lock_vault_and_get_key_async(&state, &meta_path).await?;
    // Same locks as `patch_app_settings`, so a whole-object save cannot
    // interleave with a field patch — in this process or another one.
    let _guard = state.settings_write.lock().map_err(|e| e.to_string())?;
    let settings_path = connections::get_settings_enc_path(&app_handle);
    let _file_lock = connections::lock_settings_for_write(&settings_path)?;
    // Read first, under the same locks, only to answer "would the pickers differ".
    let before = connections::load_settings_encrypted(&settings_path, &key).ok();
    connections::save_settings_encrypted(
        &settings_path,
        &key,
        &settings,
    )?;
    audit::refresh_policy_from_settings(&state, &settings);
    // Best-effort, like `connections-changed`: a window that misses it re-reads
    // the list on its next mount. Only when the picker would actually differ —
    // and when the previous image could not be read, assume it would, since a
    // stale picker is worse than one needless refresh.
    if before.as_ref().is_none_or(|b| ai_options_changed(b, &settings)) {
        use tauri::Emitter;
        let _ = app_handle.emit("ai-providers-changed", ());
    }

    Ok(())
}

/// Take the process-shared vault lock and capture a key that still matches
/// vault.json. Callers hold the returned file through their complete write.
pub(crate) fn lock_vault_and_get_key(
    state: &AppState,
    meta_path: &std::path::Path,
) -> Result<(std::fs::File, [u8; 32]), String> {
    let lock = connections::lock_vault_for_write(meta_path)?;
    let key = state.require_key()?;
    let meta = connections::read_vault_meta(meta_path)?
        .ok_or_else(|| "vault is not initialized".to_string())?;
    if !connections::key_matches_meta(&meta, &key) {
        return Err(
            "The vault changed while this operation was waiting. Unlock it and try again."
                .to_string(),
        );
    }
    Ok((lock, key))
}

pub(crate) async fn lock_vault_and_get_key_async(
    state: &AppState,
    meta_path: &std::path::Path,
) -> Result<(std::fs::File, [u8; 32]), String> {
    let path = meta_path.to_path_buf();
    // Only the blocking file-lock acquisition moves to the worker.
    let lock = server::session::blocking(move || connections::lock_vault_for_write(&path)).await?;
    // Re-read after acquiring the cross-process lock. A reset or rotation that
    // won the race invalidates the copied key and must prevent the write.
    let key = state.require_key()?;
    let meta = connections::read_vault_meta(meta_path)?
        .ok_or_else(|| "vault is not initialized".to_string())?;
    if !connections::key_matches_meta(&meta, &key) {
        return Err(
            "The vault changed while this operation was waiting. Unlock it and try again."
                .to_string(),
        );
    }
    Ok((lock, key))
}

async fn lock_vault_operation_async(meta_path: &std::path::Path) -> Result<std::fs::File, String> {
    let path = meta_path.to_path_buf();
    server::session::blocking(move || connections::lock_vault_for_write(&path)).await
}

/// Install a key returned by biometric verification only if the same vault is
/// still present after the user completes the prompt. The guards prevent a
/// reset in this process or another process from crossing the installation.
pub(crate) async fn install_unlocked_key<'a>(
    state: &'a AppState,
    meta_path: &std::path::Path,
    key: [u8; 32],
) -> Result<(tokio::sync::MutexGuard<'a, ()>, std::fs::File), String> {
    let no_reset = state.vault_reset_lock.lock().await;
    let vault_lock = lock_vault_operation_async(meta_path).await?;
    let meta = connections::read_vault_meta(meta_path)?
        .ok_or_else(|| "vault is not initialized".to_string())?;
    if !connections::key_matches_meta(&meta, &key) {
        return Err(
            "The vault changed while biometric unlock was in progress. Unlock it again."
                .to_string(),
        );
    }
    *state.vault_key.lock_safe()? = Some(key);
    Ok((no_reset, vault_lock))
}

#[tauri::command]
async fn vault_status(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<connections::VaultStatus, String> {
    let unlocked = state.vault_key.lock_safe()?.is_some();
    if unlocked {
        return Ok(connections::VaultStatus::Unlocked);
    }
    let meta_path = connections::get_vault_meta_path(&app_handle);
    match connections::read_vault_meta(&meta_path)? {
        Some(_) => Ok(connections::VaultStatus::Locked),
        None => Ok(connections::VaultStatus::Uninitialized),
    }
}

#[tauri::command]
async fn vault_initialize(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    password: String,
) -> Result<(), String> {
    let meta_path = connections::get_vault_meta_path(&app_handle);
    let _no_reset = state.vault_reset_lock.lock().await;
    let _vault_lock = lock_vault_operation_async(&meta_path).await?;
    if connections::read_vault_meta(&meta_path)?.is_some() {
        return Err("vault already initialized".to_string());
    }
    if password.is_empty() {
        return Err("master password must not be empty".to_string());
    }
    let params = crate::vault::KdfParams::default();
    let meta = connections::build_vault_meta(&password, params)?;
    let key = connections::unlock_key(&meta, &password)?;
    connections::write_vault_meta(&meta_path, &meta)?;

    // Migrate any legacy plaintext files into the new encrypted vault.
    connections::migrate_plaintext_to_encrypted(
        &key,
        &connections::get_config_path(&app_handle),
        &connections::get_profiles_enc_path(&app_handle),
        &connections::get_settings_path(&app_handle),
        &connections::get_settings_enc_path(&app_handle),
    )?;

    *state.vault_key.lock_safe()? = Some(key);
    let _ = audit::open_on_unlock(&app_handle, &state, key);
    Ok(())
}

#[tauri::command]
async fn vault_unlock(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    password: String,
) -> Result<connections::VaultStatus, String> {
    let meta_path = connections::get_vault_meta_path(&app_handle);
    // The in-process reset guard stays live through audit/MCP restoration. The
    // file lock protects metadata/key installation and audit opening, then must
    // be released before MCP restoration, which may persist settings through
    // the same non-reentrant lock.
    let (key, _no_reset, _vault_lock) = unlock_vault_key(&state, &meta_path, &password).await?;
    let _ = audit::open_on_unlock(&app_handle, &state, key);
    drop(_vault_lock);
    // The MCP server needs the key, so this is the first moment it can come
    // back up. Best-effort by design — see `restore_on_unlock` (#350).
    mcp::restore_on_unlock(&state, app_handle).await;
    Ok(connections::VaultStatus::Unlocked)
}

/// The key step of `vault_unlock`: derives the key from `password` and
/// makes it the live vault key. Waits for a reset under way, which then leaves
/// no vault to unlock; the returned guard keeps a new one from starting.
async fn unlock_vault_key<'a>(
    state: &'a AppState,
    meta_path: &std::path::Path,
    password: &str,
) -> Result<([u8; 32], tokio::sync::MutexGuard<'a, ()>, std::fs::File), String> {
    let no_reset = state.vault_reset_lock.lock().await;
    let vault_lock = lock_vault_operation_async(meta_path).await?;
    let meta = connections::read_vault_meta(meta_path)?
        .ok_or_else(|| "vault is not initialized".to_string())?;
    let key = connections::unlock_key(&meta, password)?;
    *state.vault_key.lock_safe()? = Some(key);
    Ok((key, no_reset, vault_lock))
}

#[tauri::command]
async fn vault_lock(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let meta_path = connections::get_vault_meta_path(&app_handle);
    let _vault_lock = lock_vault_operation_async(&meta_path).await?;
    let _ = audit::close_on_lock(&state);
    *state.vault_key.lock_safe()? = None;
    // A locked vault must never leave the embedded MCP server listening —
    // it reads through `require_key`-gated seams, same precondition as
    // enabling it in the first place.
    mcp::stop_if_running(&state).await?;
    // Same for server mode: its sessions store their tokens under the key. The
    // stored tokens stay, so unlocking resumes them without signing in again.
    state.server.clear().await;
    change_streams::stop_server_streams(&state)?;
    Ok(())
}

#[tauri::command]
async fn vault_reset(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    allow_unrevoked_server_sessions: bool,
) -> Result<Option<String>, String> {
    let warning = reset_vault_files_with_policy(
        &state,
        &connections::get_server_accounts_path(&app_handle),
        [
            connections::get_profiles_enc_path(&app_handle),
            connections::get_settings_enc_path(&app_handle),
        ],
        allow_unrevoked_server_sessions,
        // History is kept under the key the reset discards, so it goes too.
        || {
            audit::reset_store(&app_handle, &state)?;
            queries::remove_write_history(&queries::app_config_dir(&app_handle))
        },
    )
    .await?;
    // A reset invalidates the old key; forget any biometric copy too.
    let _ = biometric::remove_stored_key(&app_handle);
    Ok(warning)
}

/// The file part of `vault_reset`: runs `reset_audit`, drops the key, removes
/// `files` (the vault files other than vault.json), then the MQLens Server
/// accounts file and vault.json, all under the accounts lock, and only then
/// ends the stored server sessions when the key is available. An explicit
/// forgotten-password reset may discard unreadable sessions after warning the
/// user. An unlock in this process waits for all of it.
async fn reset_vault_files(
    state: &AppState,
    server_accounts_path: &std::path::Path,
    files: [std::path::PathBuf; 2],
    reset_audit: impl FnOnce() -> Result<(), String>,
) -> Result<Option<String>, String> {
    reset_vault_files_with_policy(state, server_accounts_path, files, false, reset_audit).await
}

async fn reset_vault_files_with_policy(
    state: &AppState,
    server_accounts_path: &std::path::Path,
    files: [std::path::PathBuf; 2],
    allow_unrevoked_server_sessions: bool,
    reset_audit: impl FnOnce() -> Result<(), String>,
) -> Result<Option<String>, String> {
    let _no_unlock = state.vault_reset_lock.lock().await;
    let meta_path = server::accounts::vault_meta_path(server_accounts_path);
    // Keep the cross-process lock through file deletion and remote revocation.
    // Initialization and every file writer take this same lock.
    let _vault_lock = lock_vault_operation_async(&meta_path).await?;
    // Check the copied process key before touching the audit log. Another
    // process may have rotated the vault while this process retained its old
    // key; a reset must not erase the new vault's audit data before rejecting
    // that stale reset request.
    if let Some(key) = *state.vault_key.lock_safe()? {
        if let Ok(Some(meta)) = connections::read_vault_meta(&meta_path) {
            if !connections::key_matches_meta(&meta, &key) {
                return Err(
                    "The vault password changed while the vault was being reset. Nothing was removed; reset again."
                        .to_string(),
                );
            }
        }
    }
    // A locked vault's encrypted account file may be the only place holding
    // refresh tokens for live MQLens Server sessions. We cannot safely delete
    // it until the user unlocks and lets reset revoke those sessions. Check
    // before clearing audit data or dropping any process state.
    if state.require_key().is_err()
        && server_accounts_path.exists()
        && !allow_unrevoked_server_sessions
    {
        return Err("Unlock the vault before resetting its MQLens Server accounts.".to_string());
    }
    // Before any core vault file is removed: if the audit log cannot be
    // deleted, a replacement vault would start with a log its new key cannot
    // authenticate, so auditing would be sealed from the first unlock. Abort
    // instead, with nothing changed.
    reset_audit()?;
    // The key goes first, before anything below waits: on the accounts lock,
    // which a refresh can hold across a server call, or on servers. No window
    // can write under it from here on. If the reset stops short of vault.json,
    // unlocking again works.
    let (key, locked) = match state.vault_key.lock_safe() {
        Ok(mut key) => (key.take(), Ok(())),
        Err(e) => (None, Err(e)),
    };
    // Same precondition as `vault_lock`: no key means no MCP server.
    let stopped = mcp::stop_if_running(state).await;
    // Every file goes under the accounts file's cross-process lock, once the
    // key is confirmed as the vault's: a password change in any MQLens process
    // holds that lock through its rotation, and an account write cannot
    // recreate the accounts file under the discarded key. vault.json goes
    // last, so a reset that fails part way leaves a vault that still opens.
    let sign_outs = server::commands::reset_accounts_with_policy(
        state,
        server_accounts_path,
        key,
        files.into(),
        allow_unrevoked_server_sessions,
    )
    .await;
    // Their tokens are already deleted: these sessions are ended now or never,
    // whether or not the rest of the reset went through.
    let finished = match sign_outs {
        Ok(sign_outs) => sign_outs.finish().await,
        Err(e) => Err(e),
    };
    let warning = finished?;
    locked?;
    stopped?;
    Ok(warning)
}

#[tauri::command]
async fn vault_change_password(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    old_password: String,
    new_password: String,
) -> Result<(), String> {
    let _no_reset = state.vault_reset_lock.lock().await;
    let meta_path = connections::get_vault_meta_path(&app_handle);
    let _vault_lock = lock_vault_operation_async(&meta_path).await?;
    if new_password.is_empty() {
        return Err("new master password must not be empty".to_string());
    }
    let meta = connections::read_vault_meta(&meta_path)?
        .ok_or_else(|| "vault is not initialized".to_string())?;
    let old_key = connections::unlock_key(&meta, &old_password)?;

    let params = crate::vault::KdfParams::default();
    let new_meta = connections::build_vault_meta(&new_password, params)?;
    let new_key = connections::unlock_key(&new_meta, &new_password)?;

    let profiles_path = connections::get_profiles_enc_path(&app_handle);
    let settings_path = connections::get_settings_enc_path(&app_handle);
    let audit_log_path = connections::get_audit_log_path(&app_handle);
    let server_accounts_path = connections::get_server_accounts_path(&app_handle);

    // Held from before the accounts file is re-encrypted until the new key is
    // live: a server session storing a refreshed token in between would write
    // it under the old key, over the rotated file. Taken before the audit lock,
    // whose failure paths must reopen the audit session. Waited for off the
    // async workers: a session can hold it across a network call.
    let server_accounts_lock = server::accounts::lock_async(&server_accounts_path).await?;

    // Close the audit session so the log is not being appended to while it is
    // re-encrypted, but keep its cross-process lock: releasing it would let a
    // second instance take the log and append under the old key mid-rotation.
    // Everything fallible after this point runs inside `rotate`, so a failure
    // can reopen the session instead of leaving the app running unaudited.
    //
    // Taken even when there is no session to suspend. `rotate` rewrites the log
    // and its state sidecar either way, and without the lock an instance that
    // *does* own the log keeps appending under the old key while its next state
    // write lands on top of the rotated sidecar — leaving history that
    // authenticates against neither password. If the lock cannot be taken the
    // whole change aborts here, before any vault file is touched.
    let audit_guard = audit::hold_for_rotation(&app_handle, &state)?;
    // History is written under `_vault_lock`, held until the new key is live.
    let config_dir = queries::app_config_dir(&app_handle);

    let rotate = || -> Result<(), String> {
        // Prepare every re-encrypted payload before overwriting any vault file:
        // a failure here must not leave the files and the metadata disagreeing.
        let new_profiles =
            connections::prepare_reencrypt_file(&old_key, &new_key, &profiles_path)?;
        let new_settings =
            connections::prepare_reencrypt_file(&old_key, &new_key, &settings_path)?;
        let new_server_accounts =
            connections::prepare_reencrypt_file(&old_key, &new_key, &server_accounts_path)?;
        // Returns the log *and* its state sidecar; both are keyed and must land
        // together or the new-key log would be checked against an old-key count.
        let new_audit_files =
            connections::prepare_reencrypt_audit_log(&old_key, &new_key, &audit_log_path)?;
        // One file per collection that has History.
        let new_write_history =
            queries::prepare_reencrypt_write_history(&old_key, &new_key, &config_dir)?;

        // Commit every file together: a partial rotation leaves data under
        // the new key while the metadata still derives the old one, which no
        // password can then open.
        let mut files = vec![
            (profiles_path.clone(), new_profiles),
            (settings_path.clone(), new_settings),
            (server_accounts_path.clone(), new_server_accounts),
        ];
        files.extend(new_audit_files.into_iter().map(|(p, b)| (p, Some(b))));
        files.extend(new_write_history);
        connections::commit_vault_rotation(files, &meta_path, &new_meta)
    };

    let rotated = rotate();
    // Reopen with the retained lock either way — on failure under `old_key`,
    // which is still the live vault key because it is only swapped below.
    let reopen_key = if rotated.is_ok() { new_key } else { old_key };
    match audit_guard {
        // There was a session: hand the same lock back so it never leaves this
        // instance's hands.
        audit::AuditRotationGuard::Session(lock) => {
            let _ = audit::resume_after_rotation(&app_handle, &state, reopen_key, lock);
        }
        // There was none: release the lock first, then let the settings decide
        // whether auditing opens — the same path as any other unlock.
        audit::AuditRotationGuard::LockOnly(lock) => {
            drop(lock);
            let _ = audit::open_on_unlock(&app_handle, &state, reopen_key);
        }
    }
    rotated?;

    *state.vault_key.lock_safe()? = Some(new_key);
    drop(server_accounts_lock);
    // Approach A: a password change derives a new key; keep biometrics working transparently.
    biometric::restore_key_if_enrolled(&app_handle, &new_key);
    Ok(())
}

#[tauri::command]
async fn audit_list(
    state: tauri::State<'_, AppState>,
    filter: audit::AuditFilter,
) -> Result<Vec<audit::AuditEvent>, String> {
    let guard = state.audit.lock_safe()?;
    match guard.as_ref() {
        Some(session) => session.query(&filter),
        None => Err("vault is locked".into()),
    }
}

#[tauri::command]
async fn audit_export(
    state: tauri::State<'_, AppState>,
    filter: audit::AuditFilter,
    path: String,
) -> Result<u64, String> {
    use std::io::Write;
    let events = {
        let guard = state.audit.lock_safe()?;
        match guard.as_ref() {
            Some(session) => session.query(&filter)?,
            None => return Err("vault is locked".into()),
        }
    };
    let mut file = std::fs::File::create(&path).map_err(|e| format!("create {path}: {e}"))?;
    for ev in &events {
        let line = serde_json::to_string(ev).map_err(|e| e.to_string())?;
        writeln!(file, "{line}").map_err(|e| format!("write {path}: {e}"))?;
    }
    Ok(events.len() as u64)
}

#[tauri::command]
async fn audit_open_folder(app_handle: tauri::AppHandle) -> Result<(), String> {
    let path = connections::get_audit_log_path(&app_handle);
    let dir = path
        .parent()
        .map(|p| p.to_path_buf())
        .unwrap_or_else(|| path.clone());
    tauri_plugin_opener::open_path(&dir, None::<&str>).map_err(|e| e.to_string())?;
    Ok(())
}

/// Discard a log that failed verification, so recording can resume (#272).
///
/// There is deliberately no command to clear an intact log: retention is the
/// only thing that removes events. See `AuditSession::discard_damaged_log`.
#[tauri::command]
async fn audit_discard_damaged_log(state: tauri::State<'_, AppState>) -> Result<u64, String> {
    let guard = state.audit.lock_safe()?;
    match guard.as_ref() {
        Some(session) => session.discard_damaged_log(),
        None => Err("vault is locked".into()),
    }
}

#[tauri::command]
async fn audit_reset(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<(), String> {
    let key = state.require_key()?;
    audit::reset_store(&app_handle, &state)?;
    audit::open_on_unlock(&app_handle, &state, key)?;
    Ok(())
}

#[tauri::command]
async fn audit_dropped_count(state: tauri::State<'_, AppState>) -> Result<u64, String> {
    let guard = state.audit.lock_safe()?;
    Ok(guard.as_ref().map(|s| s.dropped_count()).unwrap_or(0))
}

/// Whether auditing is actually recording, and why not when it isn't (#272).
///
/// A corrupt or unreadable `audit.log.enc` leaves the vault unlocked and the app
/// fully usable but unaudited; the UI needs to say so rather than let the user
/// assume destructive operations are being logged.
#[derive(serde::Serialize)]
#[serde(rename_all = "camelCase")]
struct AuditStatusUi {
    active: bool,
    degraded_reason: Option<String>,
    /// Set when the on-disk log failed verification: recording has stopped and
    /// the file is being preserved as evidence.
    integrity_error: Option<String>,
    dropped_count: u64,
}

#[tauri::command]
async fn audit_status(state: tauri::State<'_, AppState>) -> Result<AuditStatusUi, String> {
    let guard = state.audit.lock_safe()?;
    let session = guard.as_ref();
    let integrity_error = session.and_then(|s| s.integrity_error());
    Ok(AuditStatusUi {
        // A sealed log is open for reading but no longer recording, so it must
        // not report itself as active auditing.
        active: session.is_some_and(|s| s.is_open()) && integrity_error.is_none(),
        degraded_reason: audit::degraded_reason(&state),
        integrity_error,
        dropped_count: session.map(|s| s.dropped_count()).unwrap_or(0),
    })
}

/// Thin wrappers over `mcp.rs`'s testable impl fns (the established
/// impl/wrapper split — see `set_connection_meta_impl`'s doc comment above)
/// so the lifecycle logic itself never touches a `tauri::State` and can be
/// unit-tested with a plain `AppState`.
#[tauri::command]
async fn mcp_get_status(state: tauri::State<'_, AppState>) -> Result<mcp::McpStatusUi, String> {
    mcp::get_status_impl(&state)
}

#[tauri::command]
async fn mcp_set_enabled(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
    enabled: bool,
    port: Option<u16>,
) -> Result<mcp::McpStatusUi, String> {
    mcp::set_enabled_impl(&state, enabled, port, Some(app_handle)).await
}

/// The user's answer to a write MQLens's own agent asked to make.
#[tauri::command]
async fn mcp_resolve_write(
    state: tauri::State<'_, AppState>,
    id: String,
    approved: bool,
) -> Result<(), String> {
    mcp::resolve_write_impl(&state, &id, approved)
}

#[tauri::command]
async fn mcp_regenerate_token(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, AppState>,
) -> Result<mcp::McpStatusUi, String> {
    mcp::regenerate_token_impl(&state, Some(&app_handle)).await
}

/// Append a frontend crash report to a log file the user can find and attach.
///
/// The app has no other logging. An uncaught render error (see
/// `TabErrorBoundary`) or a `window.onerror` / `unhandledrejection` on a
/// release build — where the webview console is disabled — otherwise leaves no
/// trace at all, which is why #379 was only ever a blank screen. This gives
/// those a durable home under the OS log dir (macOS `~/Library/Logs/<id>/`,
/// Windows `%LOCALAPPDATA%\<id>\logs\`).
///
/// Best-effort by contract: logging a crash must never raise one, so every
/// fallible step is swallowed rather than returned. The file is capped so a
/// render loop cannot fill the disk.
#[tauri::command]
fn log_frontend_error(app_handle: tauri::AppHandle, message: String) {
    use std::io::Write;
    use tauri::Manager;

    let Ok(dir) = app_handle.path().app_log_dir() else {
        return;
    };
    if std::fs::create_dir_all(&dir).is_err() {
        return;
    }
    let path = dir.join("frontend-errors.log");

    // Start fresh once the log grows past this, so an error that fires on every
    // render can never grow the file without bound.
    const MAX_LOG_BYTES: u64 = 512 * 1024;
    let truncate = std::fs::metadata(&path)
        .map(|m| m.len() > MAX_LOG_BYTES)
        .unwrap_or(false);

    let opened = std::fs::OpenOptions::new()
        .create(true)
        .write(true)
        .append(!truncate)
        .truncate(truncate)
        .open(&path);
    let Ok(mut file) = opened else {
        return;
    };

    let ts = mongodb::bson::DateTime::now()
        .try_to_rfc3339_string()
        .unwrap_or_default();
    // Bound the record itself, not just the file. The file-size check above
    // only looks at the pre-existing length, so a single oversized message
    // would sail past the cap in one write (#381 review). One crash record is
    // a message plus a stack — a few KB at most — so 64 KiB is generous.
    const MAX_RECORD_CHARS: usize = 64 * 1024;
    // One record per line; a multi-line stack is indented so it stays part of
    // its own record rather than looking like separate entries.
    let mut body = message.replace('\n', "\n    ");
    if body.chars().count() > MAX_RECORD_CHARS {
        body = body.chars().take(MAX_RECORD_CHARS).collect::<String>() + "…(truncated)";
    }
    let _ = writeln!(file, "[{ts}] {body}");
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
    // Resolve the user's real shell PATH before anything spawns child processes,
    // so the packaged app finds CLI tools (claude, codex, mongosh, …) like the
    // terminal does. Must run here on the main thread before worker threads start.
    path_env::ensure_user_path();

    let builder = tauri::Builder::default();
    #[cfg(target_os = "macos")]
    let builder = builder
        .menu(app_menu::build)
        .on_menu_event(|app, event| app_menu::handle_event(app, event.id().as_ref()));

    builder
        .plugin(tauri_plugin_opener::init())
        .plugin(tauri_plugin_dialog::init())
        .plugin(tauri_plugin_fs::init())
        .plugin(tauri_plugin_window_state::Builder::default().build())
        .plugin(tauri_plugin_biometry::init())
        .plugin(tauri_plugin_updater::Builder::new().build())
        .plugin(tauri_plugin_process::init())
        .setup(|app| {
            use tauri::Manager;
            if let Some(win) = app.get_webview_window("main") {
                // First launch (before the window-state plugin has saved anything):
                // size the window to ~85% of the current monitor and center it.
                let first_run = app
                    .path()
                    .app_config_dir()
                    .map(|d| !d.join(".window-state.json").exists())
                    .unwrap_or(true);
                if first_run {
                    if let Ok(Some(monitor)) = win.current_monitor() {
                        let (w, h) = target_window_size(
                            monitor.size().width,
                            monitor.size().height,
                            monitor.scale_factor(),
                        );
                        let _ = win.set_size(tauri::LogicalSize::new(w, h));
                        let _ = win.center();
                    }
                }
            }
            // Final whole-branch review, Fix 1 (CRITICAL): closing "main"
            // must quit the app even with a secondary `win-*` window open —
            // see `windows::wire_main_window_exit`'s doc comment for why the
            // runtime's default `ExitRequested`-on-last-window-close
            // behavior is no longer sufficient once multi-window exists.
            windows::wire_main_window_exit(app.handle());
            Ok(())
        })
        .manage(AppState::new())
        .invoke_handler(tauri::generate_handler![
            log_frontend_error,
            start_compare,
            get_comparison,
            start_sync,
            run_transaction,
            connect_db,
            cancel_oidc_login,
            forget_oidc_login,
            reopen_oidc_login,
            detect_mongo_tools,
            detect_mongosh_binary,
            start_dump_task,
            start_restore_task,
            start_tool_install_task,
            managed_tools_status,
            browse_dump_folder,
            preview_dump_command,
            preview_restore_command,
            get_resource_usage,
            generate_mql_query,
            ai_provider_presets,
            mcp_agent_instructions,
            validate_ai_provider,
            list_ai_models,
            ai_provider_options,
            list_ai_models_for,
            detect_local_agents,
            get_mongodb_version,
            start_mongosh_session,
            run_mongosh_command,
            run_mongosh_script,
            await_mongosh_idle,
            stop_mongosh_session,
            get_shell_tab_state,
            set_shell_tab_state,
            clear_shell_tab_state,
            claim_shell_tab_state,
            disown_shell_tab_state,
            close_shell_tab_session,
            rename_shell_tab_state,
            disconnect_db,
            set_connection_meta,
            connection_list,
            list_databases,
            list_collections,
            list_indexes,
            db_stats,
            coll_stats,
            index_stats,
            create_index,
            set_index_expiry,
            set_index_option,
            delete_index,
            delete_document,
            delete_many,
            update_many,
            list_gridfs_files,
            download_gridfs_file,
            upload_gridfs_file,
            delete_gridfs_file,
            insert_document,
            preview_import,
            start_import_task,
            update_document,
            execute_mql_query,
            read_document,
            execute_aggregate,
            count_documents,
            start_collection_export,
            start_filtered_export,
            sample_export_fields,
            preview_export,
            format_current_docs,
            list_export_tasks,
            clear_finished_export_tasks,
            cancel_task,
            preflight_copy,
            start_collection_copy,
            start_database_copy,
            create_collection,
            create_view,
            drop_collection,
            rename_collection,
            get_collection_options,
            set_validator,
            drop_database,
            rename_database,
            explain_mql_query,
            explain_aggregate_query,
            analyze_schema,
            preview_generated_documents,
            infer_generate_template,
            start_generate_task,
            vault_status,
            vault_initialize,
            vault_unlock,
            vault_lock,
            vault_reset,
            vault_change_password,
            mcp_get_status,
            mcp_set_enabled,
            mcp_regenerate_token,
            mcp_resolve_write,
            biometric::biometric_status,
            biometric::biometric_enable,
            biometric::biometric_unlock,
            biometric::biometric_disable,
            load_connection_profiles,
            save_connection_profile,
            delete_connection_profile,
            server_account_list,
            server_account_save,
            server_account_delete,
            server_sign_in,
            server_oidc_providers,
            server_oidc_sign_in,
            server_sign_out,
            server_connection_mode_set,
            server_list_connections,
            server_connect,
            connections::test_connection_uri,
            discover::discover_replica_set,
            discover::find_local_mongodb,
            discover::resolve_srv_seed_list,
            load_app_settings,
            save_app_settings,
            patch_app_settings,
            audit_list,
            audit_export,
            audit_open_folder,
            audit_discard_damaged_log,
            audit_reset,
            audit_dropped_count,
            audit_status,
            connections::test_mongosh_path,
            change_streams::start_change_stream,
            change_streams::poll_change_stream,
            change_streams::describe_change_stream,
            change_streams::pause_change_stream,
            change_streams::resume_change_stream,
            change_streams::stop_change_stream,
            chats::list_chats,
            chats::claim_chat,
            chats::release_chat,
            chats::release_owner_chats,
            chats::load_chat,
            chats::save_chat,
            chats::append_chat_message,
            chats::retarget_chat_scope,
            chats::delete_chat,
            chats::clear_chats,
            queries::load_collection_queries,
            queries::save_query,
            queries::delete_saved_query,
            queries::record_history,
            queries::set_default_query,
            queries::list_all_saved_queries,
            queries::load_shell_history,
            queries::record_shell_history,
            queries::load_write_history,
            queries::record_write_history,
            workspace::workspace_get,
            workspace::workspace_apply,
            windows::workspace_detach_tab,
            windows::spawn_saved_windows,
            windows::focus_window,
            windows::close_workspace_window,
            server_status,
            current_ops,
            repl_set_status,
            kill_op,
            list_users,
            create_user,
            update_user,
            drop_user,
            list_roles,
            grant_roles,
            revoke_roles,
            list_custom_roles,
            create_role,
            update_role,
            drop_role,
            get_profiling_status,
            set_profiling_level,
            read_profile,
            updater::update_check,
            updater::update_install
        ])
        .build(tauri::generate_context!())
        .expect("error while building tauri application")
        .run(|app_handle, event| {
            use tauri::Manager;
            // `AppHandle::exit` ends in process teardown that may skip Drop.
            // Seal on both exit events so the in-memory store reaches disk.
            if matches!(
                event,
                tauri::RunEvent::ExitRequested { .. } | tauri::RunEvent::Exit
            ) {
                if let Some(state) = app_handle.try_state::<AppState>() {
                    let _ = audit::close_on_lock(&state);
                }
            }
        });
}
