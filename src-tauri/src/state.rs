//! Shared application state and a poison-safe mutex helper.

use crate::{mcp, ssh_tunnel, workspace, IndexInfo, MongoshSession, TaskInfo};
use mongodb::Client;
use serde::Serialize;
use std::collections::{HashMap, HashSet};
use std::sync::atomic::{AtomicBool, AtomicU64};
use std::sync::{Arc, Mutex};
use std::time::Instant;

/// Metadata kept per live connection id for the `connections-changed`
/// broadcast (Phase 3 Task 3) — enough for another window to label a
/// connection in its own UI (profile it came from, display name).
/// Deliberately excludes the connection URI: event payloads go out via
/// `app_handle.emit`, and a connection string must never ride on that.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionMeta {
    pub profile_id: String,
    pub name: String,
    /// True iff this connection was opened by the embedded MCP server's
    /// `connect` tool (#98 Task 4) rather than a human via the sidebar/
    /// Connection Manager. `#[serde(default)]` keeps this readable against
    /// nothing on-disk -- `ConnectionMeta` is in-memory only (never
    /// persisted), but the default matters for any caller that constructs
    /// one from a partial literal (`..Default::default()`-style).
    #[serde(default)]
    pub via_mcp: bool,
    /// Read-only / confirm-destructive production safeguard (#188),
    /// registered at connect time from the profile's `connection_mode`. The
    /// central write guard (`write_guard::guard_writable`) reads this to
    /// decide whether a mutating command may proceed — never re-derives it
    /// from the profile, so a live connection's guard behavior can't drift
    /// out of sync with what was true when it was connected. `#[serde(default)]`
    /// for the same reason as `via_mcp`: readable against nothing on-disk,
    /// and matters for any caller that constructs one from a partial literal.
    #[serde(default)]
    pub mode: crate::connections::ConnectionMode,
}

/// One entry of the `connections-changed` payload's `connections` list —
/// `ConnectionMeta` plus the id it's keyed by in `AppState.connection_meta`
/// (the id itself isn't part of `ConnectionMeta` since it's the map key,
/// but listeners need it to tell entries apart).
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionEntry {
    pub id: String,
    pub profile_id: String,
    pub name: String,
    /// Mirrors `ConnectionMeta::via_mcp` -- surfaced to the frontend so the
    /// sidebar can badge agent-initiated connections (#98 Task 4).
    pub via_mcp: bool,
    /// Mirrors `ConnectionMeta::mode` -- surfaced to the frontend for the
    /// read-only/confirm-destructive banner and sidebar badge (#188).
    pub mode: crate::connections::ConnectionMode,
    /// Set for a connection made through an MQLens Server. Omitted otherwise,
    /// so a local entry serializes exactly as it did before server mode.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub server: Option<crate::server::remote::RemoteConnectionInfo>,
}

/// The `connections-changed` broadcast payload: the full current connection
/// list (not a diff) — simplest for a listener to reconcile against, and
/// matches `workspace-changed` carrying the full `Workspace` rather than a
/// delta.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ConnectionsChangedPayload {
    pub connections: Vec<ConnectionEntry>,
}

/// Lock a std mutex, mapping a poisoned lock to an error instead of panicking.
pub trait LockExt<T> {
    fn lock_safe(&self) -> Result<std::sync::MutexGuard<'_, T>, String>;
}
impl<T> LockExt<T> for std::sync::Mutex<T> {
    fn lock_safe(&self) -> Result<std::sync::MutexGuard<'_, T>, String> {
        self.lock().map_err(|_| "internal state lock poisoned".to_string())
    }
}

/// One in-flight local-agent run, and the conversation that started it.
///
/// The write is addressed to the *conversation*, not to the run. A run id is only
/// meaningful inside the webview that minted it, and a tab can be moved or
/// detached to another window while its agent is still going: the destination
/// panel could not recognise the run and filtered the prompt out, while the source
/// no longer mounted that tab, so no window could approve the write and it timed
/// out. A conversation id travels with the tab, so whichever window is showing it
/// is the one that gets asked.
pub struct HelperRun {
    /// Identifies this run for its own lifetime, so a guard removes only its own
    /// entry and two runs in one conversation stay distinguishable.
    pub run: String,
    /// The chat the question was asked in — the address a write is put to.
    pub conversation: String,
}

pub struct AppState {
    /// Held across every load → merge → save of the settings file. Several
    /// components write settings independently (the form, theme, locale, shell
    /// path, providers); without one lock the last writer wins with the stale
    /// copy it loaded.
    pub settings_write: Mutex<()>,
    /// Writes MQLens's own agent has asked for and the user has not answered yet,
    /// keyed by request id. The MCP tool call is parked on the receiving half
    /// until the panel sends a decision or the wait times out.
    pub mcp_write_confirms: Mutex<HashMap<String, tokio::sync::oneshot::Sender<bool>>>,
    /// The panels whose agents are running right now, one entry per run.
    ///
    /// `rmcp` gives a tool handler no view of the request, so a write cannot be
    /// traced back to a run on its own — the set of live runs is all there is. One
    /// run means the write belongs to it. None means no agent is running and the
    /// write is refused. More than one cannot be attributed, and is refused too:
    /// picking a panel would put someone else's delete in front of the wrong
    /// person, which is worse than making the agent ask in its reply.
    ///
    /// A list rather than a single slot: two panels can run at once, and a slot
    /// let the later run overwrite the earlier and then clear it on the way out,
    /// leaving the survivor unable to confirm anything.
    pub mcp_helper_requesters: Mutex<Vec<HelperRun>>,
    pub connections: Mutex<HashMap<String, Client>>,
    /// Human MONGODB-OIDC logins whose connect or test call is still in
    /// flight, keyed by the caller's login id (#430). This is how the UI
    /// cancels a login and how "Open browser again" finds its URL. An entry
    /// lives only as long as that call — see `oidc_login::LoginRegistration`.
    pub oidc_sessions: crate::oidc_login::OidcSessions,
    pub mocks: Mutex<HashMap<String, bool>>,
    pub mock_indexes: Mutex<HashMap<String, Vec<IndexInfo>>>,
    pub mongosh_sessions: Mutex<HashMap<String, Arc<MongoshSession>>>,
    /// Per-tab shell state (session id, scrollback, AI transcript), keyed by
    /// frontend tab id and stored as an opaque JSON blob.
    ///
    /// It lives here rather than in a frontend module because module state does
    /// not survive a Vite hot reload or a window refresh: the map came back
    /// empty, the tab concluded it had no session and started a second one, and
    /// the original mongosh process was orphaned with no id left to stop it.
    /// The backend already owns those processes, so it is the honest owner of
    /// the mapping to them too. Opaque JSON keeps the shape a frontend concern.
    /// Live change-stream tails, keyed by the frontend's stream id. Their
    /// buffers are polled rather than emitted — see `change_streams`.
    pub change_streams: Mutex<HashMap<String, Arc<crate::change_streams::LiveStream>>>,
    pub shell_tab_state: Mutex<HashMap<String, serde_json::Value>>,
    /// The latest collection comparisons, oldest first, for viewing and syncing.
    pub comparisons: Arc<Mutex<Vec<Arc<crate::db::compare::Comparison>>>>,
    /// Windows that have been closed, so a mongosh start still in flight for
    /// one of them can stop the child it just spawned.
    ///
    /// Closing a window destroys its renderer, which is what would otherwise
    /// have cancelled the start; and the child has no session id to record
    /// until it exists, so the tab-state cleanup that runs on close finds
    /// nothing to stop. Without this the process survives until app exit.
    /// Cleared when a window with the same label is spawned again.
    pub closed_windows: Mutex<HashSet<String>>,
    pub tasks: Arc<Mutex<HashMap<String, TaskInfo>>>,
    /// Per-task cancel flags for cancellable copy tasks (copy-only).
    pub cancels: Arc<Mutex<HashMap<String, Arc<AtomicBool>>>>,
    // Live SSH tunnels keyed by connection id; dropped on disconnect to tear down.
    pub ssh_tunnels: Mutex<HashMap<String, ssh_tunnel::SshTunnel>>,
    // Persisted across polls so CPU usage can be sampled as a delta.
    pub sys: Mutex<sysinfo::System>,
    /// PIDs in this app process tree — refreshed periodically, not every poll.
    pub resource_pids: Mutex<Vec<sysinfo::Pid>>,
    pub resource_tree_at: Mutex<Instant>,
    // In-memory vault key; None when locked or uninitialized.
    //
    // `Arc` so an MQLens Server session can read the key at the moment it stores
    // a rotated refresh token (`server::key_source`), rather than a copy taken
    // earlier that a lock or a password change has since made wrong.
    pub vault_key: Arc<Mutex<Option<[u8; 32]>>>,
    /// Held for the whole of a vault reset, and by an unlock, so an unlock
    /// cannot put back the key a reset is discarding.
    pub(crate) vault_reset_lock: tokio::sync::Mutex<()>,
    /// Signed-in MQLens Server sessions (server mode).
    pub(crate) server: crate::server::ServerRuntime,
    /// Normalized connection URI (post-SSH-tunnel rewrite) retained per real
    /// connection id, for tools that need to hand a URI to an external
    /// process (mongodump/mongorestore). Never populated for mock connections.
    pub conn_uris: Mutex<HashMap<String, String>>,
    /// Real connections whose MONGODB-OIDC login sends MongoDB the ID token
    /// (the profile's "Use ID token instead of access token", #430). The
    /// embedded shell runs its own login from the URI alone, which cannot
    /// carry that setting, so it is recorded here for mongosh's launch.
    pub conn_oidc_id_token: Mutex<HashSet<String>>,
    /// The login of each live MONGODB-OIDC connection, for the Database Tools,
    /// which cannot run a browser login of their own (#432).
    pub(crate) conn_oidc_sessions: Mutex<HashMap<String, Arc<crate::oidc::OidcSession>>>,
    /// In-memory cache of the workspace.json document. `None` until the
    /// first `workspace_get`/`workspace_apply` call populates it (see
    /// `workspace::get_impl`/`workspace::apply_impl`).
    pub workspace: Mutex<Option<workspace::Workspace>>,
    /// Monotonic generation counter for debounced workspace saves —
    /// `workspace::apply_impl` mints a new generation per real change; a
    /// spawned save only writes if its captured generation is still current,
    /// collapsing bursts of changes into a single-flight write.
    pub workspace_write_gen: Arc<AtomicU64>,
    /// Metadata for currently-live connections, keyed by connection id —
    /// broadcast to every window via `connections-changed` whenever it
    /// changes (`set_connection_meta` on connect, removed on
    /// `disconnect_db`). See `ConnectionMeta`'s doc comment for why this
    /// deliberately never holds a URI.
    /// Document writes in flight, counted per `connection/database/collection`.
    ///
    /// A rename or a drop of a namespace with an outstanding write is refused:
    /// if it landed first, the server would recreate the namespace for the
    /// write and undo it — see `namespace_guard`. Shared by every window,
    /// which is the whole point, since a renderer only ever sees its own
    /// (#326 review).
    pub namespaces: Mutex<crate::namespace_guard::NamespaceLocks>,
    pub connection_meta: Mutex<HashMap<String, ConnectionMeta>>,
    /// Saved profiles in use, as holder to profile id (#371). A connect in
    /// flight holds its profile under a key of its own, then under its
    /// connection id until `disconnect_db` — see `ProfileClaim`.
    /// `connection_meta` cannot answer this: it lists a connection only once
    /// the frontend has announced it, well after `connect_db` read the URI.
    pub profile_claims: Mutex<HashMap<String, String>>,
    /// Embedded MCP server lifecycle + settings (#98 Task 1): enablement,
    /// bound port, bearer token, rolling call log, and the live server
    /// task's handle (`None` when disabled). See `mcp::McpControl` for the
    /// enable/disable state machine and `mcp::stop_if_running` for the
    /// `vault_lock`/`vault_reset` teardown hook that guarantees a locked
    /// vault never leaves the server listening.
    ///
    /// `Arc`-wrapped (unlike this struct's other `Mutex` fields) so the
    /// spawned server task (#98 Task 2) can hold its own clone of the exact
    /// same lock `AppState` uses — reading the live bearer token at request
    /// time straight out of the one source of truth, rather than needing a
    /// full `Arc<AppState>` or a second copy of the token that could drift
    /// out of sync with a `mcp_regenerate_token` call.
    pub mcp: Arc<Mutex<mcp::McpControl>>,
    /// Open vault-backed audit session (#272). `None` while the vault is locked.
    ///
    /// `Arc` for the same reason as `mcp`: a spawned background task (import,
    /// copy, generate, restore) outlives the command that queued it and must
    /// record its own terminal outcome without holding an `&AppState`.
    pub audit: Arc<Mutex<Option<crate::audit::AuditSession>>>,
    /// Why auditing is inactive despite an unlocked vault (#272) — a corrupt or
    /// unreadable `audit.log.enc`. `Some` puts the app in an
    /// explicit degraded state the UI surfaces, so an unlogged destructive
    /// operation is never mistaken for an audited one.
    pub audit_degraded: Mutex<Option<String>>,
    /// Terminal events from background tasks that finished while the vault was
    /// locked (#272). `vault_lock` does not cancel those tasks, so without this
    /// their operations would stay recorded as `running` forever. Drained on the
    /// next unlock.
    pub audit_pending: Arc<Mutex<Vec<crate::audit::AuditEvent>>>,
    /// Bumped by a vault reset (#272). A `TaskAuditContext` captures the value
    /// current when its task was queued and refuses to record or park once it
    /// no longer matches, so a task outlasting the vault it belonged to cannot
    /// write into the next vault's history.
    pub audit_generation: Arc<AtomicU64>,
}

impl AppState {
    pub fn new() -> Self {
        Self {
            connections: Mutex::new(HashMap::new()),
            oidc_sessions: Mutex::new(HashMap::new()),
            mocks: Mutex::new(HashMap::new()),
            mock_indexes: Mutex::new(HashMap::new()),
            mongosh_sessions: Mutex::new(HashMap::new()),
            change_streams: Mutex::new(HashMap::new()),
            comparisons: Arc::new(Mutex::new(Vec::new())),
            shell_tab_state: Mutex::new(HashMap::new()),
            closed_windows: Mutex::new(HashSet::new()),
            tasks: Arc::new(Mutex::new(HashMap::new())),
            cancels: Arc::new(Mutex::new(HashMap::new())),
            ssh_tunnels: Mutex::new(HashMap::new()),
            // Only fails on an OS sysinfo has no backend for, and MQLens ships on none.
            sys: Mutex::new(sysinfo::System::new().expect("sysinfo supports this OS")),
            resource_pids: Mutex::new(Vec::new()),
            resource_tree_at: Mutex::new(Instant::now()),
            vault_key: Arc::new(Mutex::new(None)),
            vault_reset_lock: tokio::sync::Mutex::new(()),
            server: Default::default(),
            conn_uris: Mutex::new(HashMap::new()),
            conn_oidc_id_token: Mutex::new(HashSet::new()),
            conn_oidc_sessions: Mutex::new(HashMap::new()),
            workspace: Mutex::new(None),
            workspace_write_gen: Arc::new(AtomicU64::new(0)),
            namespaces: Mutex::new(Default::default()),
            connection_meta: Mutex::new(HashMap::new()),
            profile_claims: Mutex::new(HashMap::new()),
            mcp: Arc::new(Mutex::new(mcp::McpControl::new())),
            audit: Arc::new(Mutex::new(None)),
            audit_degraded: Mutex::new(None),
            settings_write: Mutex::new(()),
            mcp_write_confirms: Mutex::new(HashMap::new()),
            mcp_helper_requesters: Mutex::new(Vec::new()),
            audit_pending: Arc::new(Mutex::new(Vec::new())),
            audit_generation: Arc::new(AtomicU64::new(0)),
        }
    }

    /// The in-memory vault key, or an error if the vault is locked.
    pub fn require_key(&self) -> Result<[u8; 32], String> {
        self.vault_key.lock_safe()?.ok_or_else(|| "vault is locked".to_string())
    }

    /// Create (or reset) a cancel flag for a task and return a clone to poll.
    pub fn register_cancel(&self, task_id: &str) -> Arc<AtomicBool> {
        let flag = Arc::new(AtomicBool::new(false));
        if let Ok(mut guard) = self.cancels.lock() {
            guard.insert(task_id.to_string(), flag.clone());
        }
        flag
    }

    /// Request cancellation of a task. Returns true if the task was known.
    pub fn request_cancel(&self, task_id: &str) -> bool {
        match self.cancels.lock() {
            Ok(guard) => match guard.get(task_id) {
                Some(flag) => {
                    flag.store(true, std::sync::atomic::Ordering::SeqCst);
                    true
                }
                None => false,
            },
            Err(_) => false,
        }
    }

    /// Request cancellation, treating "already finished" as success: the
    /// cancel flag is removed the moment a task completes, so a Cancel click
    /// that races the task's natural end (or a double-click) must not surface
    /// an error for a task that is genuinely done. Unknown ids and running
    /// tasks that were never registered for cancellation still error.
    pub fn cancel_or_ack(&self, task_id: &str) -> Result<(), String> {
        if self.request_cancel(task_id) {
            return Ok(());
        }
        let already_finished = self
            .tasks
            .lock_safe()?
            .get(task_id)
            .map(|t| t.status != "running")
            .unwrap_or(false);
        if already_finished {
            Ok(())
        } else {
            Err("Task is not running or cannot be cancelled".to_string())
        }
    }

    /// Drop a finished task's cancel flag.
    pub fn clear_cancel(&self, task_id: &str) {
        if let Ok(mut guard) = self.cancels.lock() {
            guard.remove(task_id);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn register_and_request_cancel_flips_the_flag() {
        let state = AppState::new();
        let flag = state.register_cancel("task-1");
        assert!(!flag.load(std::sync::atomic::Ordering::SeqCst));
        assert!(state.request_cancel("task-1")); // known task -> true
        assert!(flag.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!state.request_cancel("missing")); // unknown task -> false
    }
}
