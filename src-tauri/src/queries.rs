use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use tauri::Manager;

/// One saved query. `query` is the frontend GeneratedQuery shape as raw JSON.
/// The frontend supplies `id` and `created_at` (the backend keeps no clock).
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SavedQuery {
    pub id: String,
    pub name: String,
    pub query: Value,
    #[serde(rename = "createdAt", default)]
    pub created_at: String,
}

/// One history entry. `ran_at` is supplied by the frontend.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct HistoryEntry {
    pub query: Value,
    #[serde(rename = "ranAt", default)]
    pub ran_at: String,
}

/// Everything stored for one collection.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct CollectionQueries {
    #[serde(default)]
    pub saved: Vec<SavedQuery>,
    #[serde(default)]
    pub history: Vec<HistoryEntry>,
    #[serde(default)]
    pub default: Option<Value>,
}

/// The whole queries.json document.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct QueryStore {
    #[serde(default)]
    pub collections: HashMap<String, CollectionQueries>,
}

/// Max history entries kept per collection.
pub const HISTORY_CAP: usize = 20;

/// Stable per-collection key. Uses the connection NAME (not the session id) so
/// saved queries survive reconnects.
pub fn collection_key(connection_name: &str, db: &str, collection: &str) -> String {
    format!("{}::{}::{}", connection_name, db, collection)
}

/// Prepend `entry`, drop any earlier entry with the same `query` body, and cap
/// the list at `cap` (most-recent-first).
pub fn push_history(
    existing: Vec<HistoryEntry>,
    entry: HistoryEntry,
    cap: usize,
) -> Vec<HistoryEntry> {
    let mut out: Vec<HistoryEntry> = Vec::with_capacity(existing.len() + 1);
    out.push(entry.clone());
    for e in existing {
        if e.query != entry.query {
            out.push(e);
        }
    }
    out.truncate(cap);
    out
}

pub fn get_queries_path(app_handle: &tauri::AppHandle) -> PathBuf {
    match app_handle.path().app_config_dir() {
        Ok(mut path) => {
            let _ = fs::create_dir_all(&path);
            path.push("queries.json");
            path
        }
        Err(_) => PathBuf::from("queries.json"),
    }
}

/// Load the store. A missing or corrupt file is treated as an empty store —
/// persistence is best-effort and must never block querying.
pub fn load_store_from_file(path: &Path) -> QueryStore {
    if !path.exists() {
        return QueryStore::default();
    }
    let Ok(content) = fs::read_to_string(path) else {
        return QueryStore::default();
    };
    if content.trim().is_empty() {
        return QueryStore::default();
    }
    serde_json::from_str(&content).unwrap_or_default()
}

pub fn save_store_to_file(path: &Path, store: &QueryStore) -> Result<(), String> {
    let content = serde_json::to_string_pretty(store)
        .map_err(|e| format!("Failed to serialize queries: {}", e))?;
    fs::write(path, content).map_err(|e| format!("Failed to write queries file: {}", e))
}

#[tauri::command]
pub async fn load_collection_queries(
    app_handle: tauri::AppHandle,
    connection_name: String,
    db: String,
    collection: String,
) -> Result<CollectionQueries, String> {
    let path = get_queries_path(&app_handle);
    let store = load_store_from_file(&path);
    let key = collection_key(&connection_name, &db, &collection);
    Ok(store.collections.get(&key).cloned().unwrap_or_default())
}

#[tauri::command]
pub async fn save_query(
    app_handle: tauri::AppHandle,
    connection_name: String,
    db: String,
    collection: String,
    saved: SavedQuery,
) -> Result<(), String> {
    let path = get_queries_path(&app_handle);
    let mut store = load_store_from_file(&path);
    let key = collection_key(&connection_name, &db, &collection);
    store.collections.entry(key).or_default().saved.push(saved);
    save_store_to_file(&path, &store)
}

#[tauri::command]
pub async fn delete_saved_query(
    app_handle: tauri::AppHandle,
    connection_name: String,
    db: String,
    collection: String,
    id: String,
) -> Result<(), String> {
    let path = get_queries_path(&app_handle);
    let mut store = load_store_from_file(&path);
    let key = collection_key(&connection_name, &db, &collection);
    if let Some(cq) = store.collections.get_mut(&key) {
        cq.saved.retain(|s| s.id != id);
    }
    save_store_to_file(&path, &store)
}

#[tauri::command]
pub async fn record_history(
    app_handle: tauri::AppHandle,
    connection_name: String,
    db: String,
    collection: String,
    entry: HistoryEntry,
) -> Result<(), String> {
    let path = get_queries_path(&app_handle);
    let mut store = load_store_from_file(&path);
    let key = collection_key(&connection_name, &db, &collection);
    let cq = store.collections.entry(key).or_default();
    cq.history = push_history(std::mem::take(&mut cq.history), entry, HISTORY_CAP);
    save_store_to_file(&path, &store)
}

#[tauri::command]
pub async fn set_default_query(
    app_handle: tauri::AppHandle,
    connection_name: String,
    db: String,
    collection: String,
    default: Option<Value>,
) -> Result<(), String> {
    let path = get_queries_path(&app_handle);
    let mut store = load_store_from_file(&path);
    let key = collection_key(&connection_name, &db, &collection);
    store.collections.entry(key).or_default().default = default;
    save_store_to_file(&path, &store)
}

/// One run in a mongosh shell tab. The frontend leaves out anything that could
/// carry a password before it gets here, and supplies `ran_at`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ShellHistoryEntry {
    pub text: String,
    pub db: String,
    #[serde(rename = "ranAt", default)]
    pub ran_at: String,
}

/// Max shell history entries kept per connection.
pub const SHELL_HISTORY_CAP: usize = 500;

/// shell_history.json: a connection NAME to its runs, newest first. Its own
/// file, so 500 scripts don't ride along on every queries.json write.
type ShellHistoryStore = HashMap<String, Vec<ShellHistoryEntry>>;

fn get_shell_history_path(app_handle: &tauri::AppHandle) -> PathBuf {
    get_queries_path(app_handle).with_file_name("shell_history.json")
}

/// Every shell window records into one file: hold this across each
/// read-change-write so one window's run never overwrites another's.
fn shell_store_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    let lock = LOCK.get_or_init(|| std::sync::Mutex::new(()));
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

fn load_shell_store(path: &Path) -> ShellHistoryStore {
    fs::read_to_string(path)
        .ok()
        .and_then(|content| serde_json::from_str(&content).ok())
        .unwrap_or_default()
}

pub fn load_shell_history_at(path: &Path, connection_name: &str) -> Vec<ShellHistoryEntry> {
    let _guard = shell_store_lock();
    load_shell_store(path)
        .remove(connection_name)
        .unwrap_or_default()
}

/// Prepend `entry`, drop an earlier run of the same text, and cap the list.
pub fn record_shell_history_at(
    path: &Path,
    connection_name: &str,
    entry: ShellHistoryEntry,
) -> Result<(), String> {
    let _guard = shell_store_lock();
    let mut store = load_shell_store(path);
    let history = store.entry(connection_name.to_string()).or_default();
    history.retain(|e| e.text != entry.text);
    history.insert(0, entry);
    history.truncate(SHELL_HISTORY_CAP);
    let content = serde_json::to_string(&store)
        .map_err(|e| format!("Failed to serialize shell history: {}", e))?;
    crate::durable::write_atomic(path, content.as_bytes())
        .map_err(|e| format!("Failed to write shell history: {}", e))
}

#[tauri::command]
pub async fn load_shell_history(
    app_handle: tauri::AppHandle,
    connection_name: String,
) -> Result<Vec<ShellHistoryEntry>, String> {
    Ok(load_shell_history_at(
        &get_shell_history_path(&app_handle),
        &connection_name,
    ))
}

#[tauri::command]
pub async fn record_shell_history(
    app_handle: tauri::AppHandle,
    connection_name: String,
    entry: ShellHistoryEntry,
) -> Result<(), String> {
    record_shell_history_at(
        &get_shell_history_path(&app_handle),
        &connection_name,
        entry,
    )
}

/// One document write MQLens made, for a collection's History. `doc` is the
/// whole document as it was just before the write (Extended JSON), or none
/// when there was nothing to keep: a re-insert, or an Update Many or Delete
/// Many, whose `filter` is kept instead. The frontend supplies `at`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct WriteHistoryEntry {
    pub op: String,
    pub id: String,
    #[serde(default)]
    pub doc: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub filter: Option<String>,
    #[serde(default)]
    pub at: String,
}

/// Max write history entries kept per collection.
pub const WRITE_HISTORY_CAP: usize = 500;

/// write_history/<sha256 of the namespace>.json, one file per collection, so
/// a save rewrites only its own collection's before-images, and any
/// connection, database or collection name makes a valid file name. Each file
/// holds whole documents, so it is encrypted under the vault key like the
/// vault's other data: a password change re-encrypts it and a reset removes it.
// ponytail: a whole file rewrite per write, up to 500 whole documents; move to
// an append log if large documents make saves slow.
pub fn write_history_path(
    config_dir: &Path,
    connection_name: &str,
    db: &str,
    collection: &str,
) -> PathBuf {
    use sha2::{Digest, Sha256};
    let digest = Sha256::digest(format!("{connection_name}\u{0}{db}\u{0}{collection}").as_bytes());
    let name: String = digest.iter().map(|b| format!("{b:02x}")).collect();
    write_history_dir(config_dir).join(format!("{name}.json"))
}

fn write_history_dir(config_dir: &Path) -> PathBuf {
    config_dir.join("write_history")
}

/// Every History file, re-encrypted from `old_key` to `new_key`, for the
/// password change to commit with the vault's other files. One the old key
/// cannot open is left out: no key opens it, and it must not stop the change.
/// One that cannot be read stops it, as it may open once it can be read.
pub fn prepare_reencrypt_write_history(
    old_key: &[u8; 32],
    new_key: &[u8; 32],
    config_dir: &Path,
) -> Result<Vec<(PathBuf, Option<Vec<u8>>)>, String> {
    let entries = match fs::read_dir(write_history_dir(config_dir)) {
        Ok(entries) => entries,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Failed to read write history folder: {}", e)),
    };
    let mut files = Vec::new();
    for entry in entries {
        let path = entry.map_err(|e| format!("Failed to read write history folder: {}", e))?.path();
        if path.extension().is_some_and(|ext| ext == "json") {
            let blob = fs::read(&path)
                .map_err(|e| format!("Failed to read write history {}: {}", path.display(), e))?;
            if let Ok(blob) = crate::connections::reencrypt_blob(old_key, new_key, &blob) {
                files.push((path, Some(blob)));
            }
        }
    }
    Ok(files)
}

/// Runs `f` with the vault key under the vault-operation lock, which a
/// password change and a reset hold from start to finish in every MQLens
/// process. The key is read under the lock and checked against vault.json, so
/// a key another process has just replaced writes nothing.
pub fn with_write_history_key<T>(
    meta_path: &Path,
    live_key: impl FnOnce() -> Result<[u8; 32], String>,
    f: impl FnOnce(&[u8; 32]) -> Result<T, String>,
) -> Result<T, String> {
    let _vault_lock = crate::connections::lock_vault_for_write(meta_path)?;
    let key = live_key()?;
    let meta = crate::connections::read_vault_meta(meta_path)?
        .ok_or_else(|| "vault is not initialized".to_string())?;
    if !crate::connections::key_matches_meta(&meta, &key) {
        return Err("The vault password changed in another window. Unlock again to use History.".to_string());
    }
    f(&key)
}

/// A vault reset's part: History under a key that no longer exists.
pub fn remove_write_history(config_dir: &Path) -> Result<(), String> {
    match fs::remove_dir_all(write_history_dir(config_dir)) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => {
            Err(format!("Failed to remove write history: {}", e))
        }
        _ => Ok(()),
    }
}

/// The folder History is kept under, as `app_write_history_path` puts it.
pub fn app_config_dir(app_handle: &tauri::AppHandle) -> PathBuf {
    get_queries_path(app_handle)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default()
}

fn app_write_history_path(
    app_handle: &tauri::AppHandle,
    connection_name: &str,
    db: &str,
    collection: &str,
) -> PathBuf {
    write_history_path(&app_config_dir(app_handle), connection_name, db, collection)
}


/// Only a missing file is an empty history: one that cannot be read,
/// decrypted or parsed is an error, so nothing is written over it.
fn read_write_history(path: &Path, key: &[u8; 32]) -> Result<Vec<WriteHistoryEntry>, String> {
    let blob = match fs::read(path) {
        Ok(blob) => blob,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(format!("Failed to read write history: {}", e)),
    };
    let content = crate::vault::decrypt(key, &blob)
        .map_err(|_| "Failed to read write history: it does not open with this vault's key".to_string())?;
    serde_json::from_slice(&content).map_err(|e| format!("Failed to parse write history: {}", e))
}

/// Callers hold the vault-operation lock: see `with_write_history_key`.
pub fn load_write_history_at(path: &Path, key: &[u8; 32]) -> Result<Vec<WriteHistoryEntry>, String> {
    read_write_history(path, key)
}

/// Prepend `entry` and cap the list. Callers hold the vault-operation lock.
pub fn record_write_history_at(path: &Path, key: &[u8; 32], entry: WriteHistoryEntry) -> Result<(), String> {
    let mut history = read_write_history(path, key)?;
    history.insert(0, entry);
    history.truncate(WRITE_HISTORY_CAP);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .map_err(|e| format!("Failed to create write history folder: {}", e))?;
    }
    let content = serde_json::to_string(&history)
        .map_err(|e| format!("Failed to serialize write history: {}", e))?;
    let blob = crate::vault::encrypt(key, content.as_bytes())?;
    crate::durable::write_atomic(path, &blob)
        .map_err(|e| format!("Failed to write write history: {}", e))
}

#[tauri::command]
pub async fn load_write_history(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    connection_name: String,
    db: String,
    collection: String,
) -> Result<Vec<WriteHistoryEntry>, String> {
    let path = app_write_history_path(&app_handle, &connection_name, &db, &collection);
    let meta_path = crate::connections::get_vault_meta_path(&app_handle);
    let live = state.vault_key.clone();
    crate::server::session::blocking(move || {
        with_write_history_key(&meta_path, || live_key(&live), |key| load_write_history_at(&path, key))
    })
    .await
}

#[tauri::command]
pub async fn record_write_history(
    app_handle: tauri::AppHandle,
    state: tauri::State<'_, crate::AppState>,
    connection_name: String,
    db: String,
    collection: String,
    entry: WriteHistoryEntry,
) -> Result<(), String> {
    let path = app_write_history_path(&app_handle, &connection_name, &db, &collection);
    let meta_path = crate::connections::get_vault_meta_path(&app_handle);
    let live = state.vault_key.clone();
    crate::server::session::blocking(move || {
        with_write_history_key(&meta_path, || live_key(&live), |key| record_write_history_at(&path, key, entry))
    })
    .await
}

fn live_key(key: &std::sync::Mutex<Option<[u8; 32]>>) -> Result<[u8; 32], String> {
    use crate::state::LockExt;
    key.lock_safe()?.ok_or_else(|| "vault is locked".to_string())
}

/// Flat list of every saved query across all collections (for sidebar favorites).
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SavedQueryRef {
    pub connection_name: String,
    pub db: String,
    pub collection: String,
    pub id: String,
    pub name: String,
    pub query: Value,
    pub created_at: String,
}

#[tauri::command]
pub async fn list_all_saved_queries(
    app_handle: tauri::AppHandle,
) -> Result<Vec<SavedQueryRef>, String> {
    let path = get_queries_path(&app_handle);
    let store = load_store_from_file(&path);
    let mut out = Vec::new();
    for (key, cq) in &store.collections {
        let parts: Vec<&str> = key.split("::").collect();
        if parts.len() != 3 {
            continue;
        }
        for s in &cq.saved {
            out.push(SavedQueryRef {
                connection_name: parts[0].to_string(),
                db: parts[1].to_string(),
                collection: parts[2].to_string(),
                id: s.id.clone(),
                name: s.name.clone(),
                query: s.query.clone(),
                created_at: s.created_at.clone(),
            });
        }
    }
    out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn entry(q: serde_json::Value, at: &str) -> HistoryEntry {
        HistoryEntry { query: q, ran_at: at.into() }
    }

    #[test]
    fn collection_key_is_stable_and_distinct() {
        assert_eq!(collection_key("conn", "db", "c"), "conn::db::c");
        assert_ne!(collection_key("conn", "db", "a"), collection_key("conn", "db", "b"));
    }

    #[test]
    fn push_history_prepends_and_caps() {
        let mut h: Vec<HistoryEntry> = Vec::new();
        for i in 0..(HISTORY_CAP + 5) {
            h = push_history(h, entry(json!({ "n": i }), &format!("t{i}")), HISTORY_CAP);
        }
        assert_eq!(h.len(), HISTORY_CAP);
        // Most recent first.
        assert_eq!(h[0].query, json!({ "n": HISTORY_CAP + 4 }));
    }

    #[test]
    fn push_history_dedupes_identical_query_bodies() {
        let mut h = Vec::new();
        h = push_history(h, entry(json!({ "filter": { "a": 1 } }), "t1"), HISTORY_CAP);
        h = push_history(h, entry(json!({ "filter": { "b": 2 } }), "t2"), HISTORY_CAP);
        h = push_history(h, entry(json!({ "filter": { "a": 1 } }), "t3"), HISTORY_CAP); // dup of t1
        assert_eq!(h.len(), 2, "identical query collapses to one entry");
        assert_eq!(h[0].ran_at, "t3", "re-running moves it to the front");
        assert_eq!(h[1].ran_at, "t2");
    }

    fn shell(text: &str, at: &str) -> ShellHistoryEntry {
        ShellHistoryEntry {
            text: text.into(),
            db: "test".into(),
            ran_at: at.into(),
        }
    }

    #[test]
    fn shell_history_keeps_the_newest_first_up_to_its_cap() {
        let path = std::env::temp_dir().join(format!(
            "mqlens_shell_history_cap_{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        for i in 0..(SHELL_HISTORY_CAP + 3) {
            record_shell_history_at(
                &path,
                "Local",
                shell(&format!("db.c.find({{n: {i}}})"), &format!("t{i}")),
            )
            .unwrap();
        }
        let history = load_shell_history_at(&path, "Local");
        assert_eq!(history.len(), SHELL_HISTORY_CAP);
        assert_eq!(SHELL_HISTORY_CAP, 500);
        assert_eq!(history[0].ran_at, format!("t{}", SHELL_HISTORY_CAP + 2));
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn shell_history_moves_a_rerun_to_the_front_and_keeps_connections_apart() {
        let path = std::env::temp_dir().join(format!(
            "mqlens_shell_history_rerun_{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        record_shell_history_at(&path, "Local", shell("db", "t1")).unwrap();
        record_shell_history_at(&path, "Local", shell("show dbs", "t2")).unwrap();
        record_shell_history_at(&path, "Local", shell("db", "t3")).unwrap();
        record_shell_history_at(&path, "Staging", shell("use admin", "t4")).unwrap();

        let local = load_shell_history_at(&path, "Local");
        assert_eq!(local, vec![shell("db", "t3"), shell("show dbs", "t2")]);
        assert_eq!(
            load_shell_history_at(&path, "Staging"),
            vec![shell("use admin", "t4")]
        );
        assert!(load_shell_history_at(&path, "Nowhere").is_empty());
        let _ = std::fs::remove_file(path);
    }

    // Shells in separate windows record at once (#615 review).
    #[test]
    fn shell_history_keeps_every_run_recorded_at_once() {
        let path = std::env::temp_dir().join(format!(
            "mqlens_shell_history_concurrent_{}.json",
            std::process::id()
        ));
        let _ = std::fs::remove_file(&path);
        let threads: Vec<_> = (0..32)
            .map(|i| {
                let path = path.clone();
                std::thread::spawn(move || {
                    let conn = if i % 2 == 0 { "Local" } else { "Staging" };
                    record_shell_history_at(&path, conn, shell(&format!("run {i}"), "t")).unwrap();
                    // A read mid-write must never see a half-written file.
                    assert!(!load_shell_history_at(&path, conn).is_empty());
                })
            })
            .collect();
        for t in threads {
            t.join().unwrap();
        }
        assert_eq!(load_shell_history_at(&path, "Local").len(), 16);
        assert_eq!(load_shell_history_at(&path, "Staging").len(), 16);
        let _ = std::fs::remove_file(path);
    }

    fn random_key() -> [u8; 32] {
        let mut key = [0u8; 32];
        key[..16].copy_from_slice(&crate::vault::new_salt());
        key[16..].copy_from_slice(&crate::vault::new_salt());
        key
    }
    static KEY: std::sync::LazyLock<[u8; 32]> = std::sync::LazyLock::new(random_key);
    static NEW_KEY: std::sync::LazyLock<[u8; 32]> = std::sync::LazyLock::new(random_key);

    fn random_password() -> String {
        random_key().iter().map(|b| format!("{b:02x}")).collect()
    }

    // History is read and written under the vault-operation lock, which a
    // password change and a reset hold from start to finish, in any MQLens
    // process: none of its files is written under a key they replace (#625 review).
    #[test]
    fn write_history_waits_for_the_vault_operation_lock() {
        let dir =
            std::env::temp_dir().join(format!("mqlens_write_history_lock_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let meta_path = dir.join("vault.json");
        let password = random_password();
        let meta = crate::connections::build_vault_meta(&password, crate::vault::KdfParams { m_kib: 8, t: 1, p: 1 }).unwrap();
        std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();
        let key = crate::connections::unlock_key(&meta, &password).unwrap();

        let held = crate::connections::lock_vault_for_write(&meta_path).unwrap();
        let (tx, rx) = std::sync::mpsc::channel();
        let path = meta_path.clone();
        let writer = std::thread::spawn(move || {
            tx.send(with_write_history_key(&path, || Ok(key), |_| Ok(()))).unwrap();
        });
        assert!(rx.recv_timeout(std::time::Duration::from_millis(300)).is_err(), "ran under a held lock");
        drop(held);
        assert!(rx.recv_timeout(std::time::Duration::from_secs(10)).unwrap().is_ok());
        writer.join().unwrap();
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_history_refuses_a_key_the_vault_no_longer_has() {
        let dir =
            std::env::temp_dir().join(format!("mqlens_write_history_stale_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let meta_path = dir.join("vault.json");
        let meta = crate::connections::build_vault_meta(&random_password(), crate::vault::KdfParams { m_kib: 8, t: 1, p: 1 }).unwrap();
        std::fs::write(&meta_path, serde_json::to_vec(&meta).unwrap()).unwrap();
        let mut ran = false;
        let stale = with_write_history_key(&meta_path, || Ok(*KEY), |_| {
            ran = true;
            Ok(())
        });
        assert!(stale.is_err());
        assert!(!ran);
        let _ = std::fs::remove_dir_all(dir);
    }

    // Only a file the old key cannot open is left out of a password change.
    // One that cannot be read at all may be fine once it can: the change stops.
    #[test]
    fn a_password_change_stops_on_history_it_cannot_read() {
        let dir =
            std::env::temp_dir().join(format!("mqlens_write_history_unread_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let orders = write_history_path(&dir, "Local", "shop", "orders");
        record_write_history_at(&orders, &KEY, write("edit", "1", "t1")).unwrap();
        std::fs::create_dir_all(write_history_path(&dir, "Local", "shop", "unreadable")).unwrap();
        assert!(prepare_reencrypt_write_history(&KEY, &NEW_KEY, &dir).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    // History holds whole documents, so it is kept like the rest of the
    // vault's data: under its key, unreadable without it (#624 review).
    #[test]
    fn write_history_is_encrypted_under_the_vault_key() {
        let dir =
            std::env::temp_dir().join(format!("mqlens_write_history_enc_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_history_path(&dir, "Local", "shop", "people");
        let mut entry = write("edit", "1", "t1");
        entry.doc = Some(r#"{"_id":1,"email":"ada@example.com"}"#.into());
        record_write_history_at(&path, &KEY, entry.clone()).unwrap();
        let on_disk = std::fs::read(&path).unwrap();
        assert!(!String::from_utf8_lossy(&on_disk).contains("ada@example.com"));
        assert_eq!(load_write_history_at(&path, &KEY).unwrap(), vec![entry]);
        // Another key reads nothing, and writes nothing over it.
        assert!(load_write_history_at(&path, &NEW_KEY).is_err());
        assert!(record_write_history_at(&path, &NEW_KEY, write("edit", "2", "t2")).is_err());
        assert_eq!(std::fs::read(&path).unwrap(), on_disk);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_history_follows_a_password_change() {
        let dir =
            std::env::temp_dir().join(format!("mqlens_write_history_rot_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let orders = write_history_path(&dir, "Local", "shop", "orders");
        let people = write_history_path(&dir, "Local", "shop", "people");
        record_write_history_at(&orders, &KEY, write("edit", "1", "t1")).unwrap();
        record_write_history_at(&people, &KEY, write("delete", "2", "t2")).unwrap();
        let rotated = prepare_reencrypt_write_history(&KEY, &NEW_KEY, &dir).unwrap();
        assert_eq!(rotated.len(), 2);
        for (path, bytes) in rotated {
            std::fs::write(path, bytes.unwrap()).unwrap();
        }
        assert_eq!(load_write_history_at(&orders, &NEW_KEY).unwrap(), vec![write("edit", "1", "t1")]);
        assert_eq!(load_write_history_at(&people, &NEW_KEY).unwrap(), vec![write("delete", "2", "t2")]);
        // No History yet is nothing to rotate.
        assert!(prepare_reencrypt_write_history(&KEY, &NEW_KEY, &dir.join("none")).unwrap().is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn write_history_goes_with_a_vault_reset() {
        let dir =
            std::env::temp_dir().join(format!("mqlens_write_history_reset_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_history_path(&dir, "Local", "shop", "orders");
        record_write_history_at(&path, &KEY, write("edit", "1", "t1")).unwrap();
        remove_write_history(&dir).unwrap();
        assert!(!path.exists());
        remove_write_history(&dir).unwrap(); // none left is fine
        let _ = std::fs::remove_dir_all(dir);
    }

    fn write(op: &str, id: &str, at: &str) -> WriteHistoryEntry {
        WriteHistoryEntry {
            op: op.into(),
            id: id.into(),
            doc: Some(format!("{{\"_id\":{id}}}")),
            filter: None,
            at: at.into(),
        }
    }

    #[test]
    fn write_history_keeps_the_newest_first_up_to_its_cap() {
        let dir =
            std::env::temp_dir().join(format!("mqlens_write_history_cap_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_history_path(&dir, "Local", "shop", "orders");
        for i in 0..(WRITE_HISTORY_CAP + 3) {
            record_write_history_at(&path, &KEY, write("edit", "1", &format!("t{i}"))).unwrap();
        }
        let history = load_write_history_at(&path, &KEY).unwrap();
        assert_eq!(WRITE_HISTORY_CAP, 500);
        assert_eq!(history.len(), WRITE_HISTORY_CAP);
        assert_eq!(history[0].at, format!("t{}", WRITE_HISTORY_CAP + 2));
        let _ = std::fs::remove_dir_all(dir);
    }

    // One file per collection: a save rewrites only its own collection's
    // before-images, and a name of any shape stays a valid file name.
    #[test]
    fn write_history_keeps_each_collection_in_its_own_file() {
        let dir =
            std::env::temp_dir().join(format!("mqlens_write_history_ns_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let orders = write_history_path(&dir, "Local", "shop", "orders");
        let odd = write_history_path(&dir, "Local:/\\?*", "shop", "a.b/c");
        assert_ne!(orders, odd);
        assert_ne!(orders, write_history_path(&dir, "Local", "shopo", "rders"));
        record_write_history_at(&orders, &KEY, write("delete", "1", "t1")).unwrap();
        record_write_history_at(&odd, &KEY, write("edit", "2", "t2")).unwrap();
        assert_eq!(
            load_write_history_at(&orders, &KEY).unwrap(),
            vec![write("delete", "1", "t1")]
        );
        assert_eq!(load_write_history_at(&odd, &KEY).unwrap(), vec![write("edit", "2", "t2")]);
        assert!(
            load_write_history_at(&write_history_path(&dir, "Local", "shop", "none"), &KEY)
                .unwrap()
                .is_empty()
        );
        let _ = std::fs::remove_dir_all(dir);
    }

    // Only a missing file is an empty history. One that cannot be read is an
    // error the dialog shows, and recording over it would replace every entry
    // with one, so it is left as it is (#618 review).
    #[test]
    fn write_history_that_cannot_be_read_is_an_error_and_is_kept() {
        let dir =
            std::env::temp_dir().join(format!("mqlens_write_history_bad_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let path = write_history_path(&dir, "Local", "shop", "orders");
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, "not json").unwrap();
        assert!(load_write_history_at(&path, &KEY).is_err());
        assert!(record_write_history_at(&path, &KEY, write("edit", "1", "t1")).is_err());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "not json");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn store_round_trips_through_json() {
        let mut store = QueryStore::default();
        let key = collection_key("c", "db", "coll");
        let cq = store.collections.entry(key.clone()).or_default();
        cq.saved.push(SavedQuery { id: "1".into(), name: "A".into(), query: json!({}), created_at: "t".into() });
        cq.default = Some(json!({ "filter": {} }));
        let text = serde_json::to_string(&store).unwrap();
        let back: QueryStore = serde_json::from_str(&text).unwrap();
        assert_eq!(back, store);
    }

    #[test]
    fn list_all_saved_queries_flattens_collections() {
        let mut store = QueryStore::default();
        let key = collection_key("Local", "db", "orders");
        let cq = store.collections.entry(key).or_default();
        cq.saved.push(SavedQuery {
            id: "q1".into(),
            name: "Active".into(),
            query: json!({ "queryType": "find" }),
            created_at: "2024-01-02".into(),
        });
        let key2 = collection_key("Local", "db", "users");
        store.collections.entry(key2).or_default().saved.push(SavedQuery {
            id: "q2".into(),
            name: "All users".into(),
            query: json!({}),
            created_at: "2024-01-01".into(),
        });
        let path = std::env::temp_dir().join(format!("mqlens_queries_test_{}.json", std::process::id()));
        save_store_to_file(&path, &store).unwrap();
        let loaded = load_store_from_file(&path);
        let mut out = Vec::new();
        for (k, cq) in &loaded.collections {
            let parts: Vec<&str> = k.split("::").collect();
            if parts.len() != 3 {
                continue;
            }
            for s in &cq.saved {
                out.push(SavedQueryRef {
                    connection_name: parts[0].to_string(),
                    db: parts[1].to_string(),
                    collection: parts[2].to_string(),
                    id: s.id.clone(),
                    name: s.name.clone(),
                    query: s.query.clone(),
                    created_at: s.created_at.clone(),
                });
            }
        }
        out.sort_by(|a, b| b.created_at.cmp(&a.created_at));
        assert_eq!(out.len(), 2);
        assert_eq!(out[0].name, "Active");
        let _ = std::fs::remove_file(path);
    }
}
