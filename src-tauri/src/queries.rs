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
/// connection, database or collection name makes a valid file name.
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
    config_dir
        .join("write_history")
        .join(format!("{name}.json"))
}

fn app_write_history_path(
    app_handle: &tauri::AppHandle,
    connection_name: &str,
    db: &str,
    collection: &str,
) -> PathBuf {
    let config_dir = get_queries_path(app_handle)
        .parent()
        .map(Path::to_path_buf)
        .unwrap_or_default();
    write_history_path(&config_dir, connection_name, db, collection)
}

fn write_history_lock() -> std::sync::MutexGuard<'static, ()> {
    static LOCK: std::sync::OnceLock<std::sync::Mutex<()>> = std::sync::OnceLock::new();
    let lock = LOCK.get_or_init(|| std::sync::Mutex::new(()));
    lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Only a missing file is an empty history: one that cannot be read or parsed
/// is an error, so nothing is written over it.
fn read_write_history(path: &Path) -> Result<Vec<WriteHistoryEntry>, String> {
    match fs::read_to_string(path) {
        Ok(content) => serde_json::from_str(&content)
            .map_err(|e| format!("Failed to parse write history: {}", e)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(Vec::new()),
        Err(e) => Err(format!("Failed to read write history: {}", e)),
    }
}

pub fn load_write_history_at(path: &Path) -> Result<Vec<WriteHistoryEntry>, String> {
    let _guard = write_history_lock();
    read_write_history(path)
}

/// Prepend `entry` and cap the list.
pub fn record_write_history_at(path: &Path, entry: WriteHistoryEntry) -> Result<(), String> {
    let _guard = write_history_lock();
    let mut history = read_write_history(path)?;
    history.insert(0, entry);
    history.truncate(WRITE_HISTORY_CAP);
    if let Some(dir) = path.parent() {
        fs::create_dir_all(dir)
            .map_err(|e| format!("Failed to create write history folder: {}", e))?;
    }
    let content = serde_json::to_string(&history)
        .map_err(|e| format!("Failed to serialize write history: {}", e))?;
    crate::durable::write_atomic(path, content.as_bytes())
        .map_err(|e| format!("Failed to write write history: {}", e))
}

#[tauri::command]
pub async fn load_write_history(
    app_handle: tauri::AppHandle,
    connection_name: String,
    db: String,
    collection: String,
) -> Result<Vec<WriteHistoryEntry>, String> {
    load_write_history_at(&app_write_history_path(
        &app_handle,
        &connection_name,
        &db,
        &collection,
    ))
}

#[tauri::command]
pub async fn record_write_history(
    app_handle: tauri::AppHandle,
    connection_name: String,
    db: String,
    collection: String,
    entry: WriteHistoryEntry,
) -> Result<(), String> {
    record_write_history_at(
        &app_write_history_path(&app_handle, &connection_name, &db, &collection),
        entry,
    )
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
            record_write_history_at(&path, write("edit", "1", &format!("t{i}"))).unwrap();
        }
        let history = load_write_history_at(&path).unwrap();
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
        record_write_history_at(&orders, write("delete", "1", "t1")).unwrap();
        record_write_history_at(&odd, write("edit", "2", "t2")).unwrap();
        assert_eq!(
            load_write_history_at(&orders).unwrap(),
            vec![write("delete", "1", "t1")]
        );
        assert_eq!(load_write_history_at(&odd).unwrap(), vec![write("edit", "2", "t2")]);
        assert!(
            load_write_history_at(&write_history_path(&dir, "Local", "shop", "none"))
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
        assert!(load_write_history_at(&path).is_err());
        assert!(record_write_history_at(&path, write("edit", "1", "t1")).is_err());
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
