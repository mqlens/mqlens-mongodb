//! OpenStreetMap background for the map view (#210), off until the user turns
//! it on. Tiles are fetched here, not by the webview, because the tile usage
//! policy asks an app to name itself in its User-Agent and to keep tiles for at
//! least 7 days: https://operations.osmfoundation.org/policies/tiles/

use std::path::Path;
use std::sync::OnceLock;
use std::time::Duration;
use tauri::Manager;

const TILE_SERVER: &str = "https://tile.openstreetmap.org";
const KEEP: Duration = Duration::from_secs(7 * 24 * 60 * 60);
const MAX_ZOOM: u32 = 19;

fn client() -> Result<&'static reqwest::Client, String> {
    static CLIENT: OnceLock<Result<reqwest::Client, String>> = OnceLock::new();
    CLIENT
        .get_or_init(|| {
            reqwest::Client::builder()
                .user_agent(concat!(
                    "MQLens/",
                    env!("CARGO_PKG_VERSION"),
                    " (+https://github.com/mqlens/mqlens-mongodb)"
                ))
                .timeout(Duration::from_secs(20))
                .build()
                .map_err(|e| format!("Could not start an HTTPS client: {e}"))
        })
        .as_ref()
        .map_err(Clone::clone)
}

/// One tile, from the cache while it is fresh.
/// ponytail: the cache is never pruned; add a size limit if it grows to matter.
async fn tile(server: &str, cache: &Path, z: u32, x: u32, y: u32) -> Result<Vec<u8>, String> {
    if z > MAX_ZOOM || x >= 1 << z || y >= 1 << z {
        return Err("No such map tile".into());
    }
    let file = cache.join(format!("{z}-{x}-{y}.png"));
    let fresh = std::fs::metadata(&file)
        .and_then(|m| m.modified())
        .is_ok_and(|at| at.elapsed().is_ok_and(|age| age < KEEP));
    if fresh {
        if let Ok(png) = std::fs::read(&file) {
            return Ok(png);
        }
    }
    let failed = |e: reqwest::Error| format!("Map tile could not be loaded: {}", e.without_url());
    let reply = client()?.get(format!("{server}/{z}/{x}/{y}.png")).send().await.map_err(failed)?;
    if !reply.status().is_success() {
        return Err(format!("Map tile refused: {}", reply.status()));
    }
    let png = reply.bytes().await.map_err(failed)?.to_vec();
    // The map works without its cache, so a full disk is no reason to fail.
    let _ = std::fs::create_dir_all(cache).and_then(|()| std::fs::write(&file, &png));
    Ok(png)
}

#[tauri::command]
pub async fn map_tile(app: tauri::AppHandle, z: u32, x: u32, y: u32) -> Result<tauri::ipc::Response, String> {
    let cache = app.path().app_cache_dir().map_err(|e| e.to_string())?.join("map-tiles");
    tile(TILE_SERVER, &cache, z, x, y).await.map(tauri::ipc::Response::new)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    /// Answers every request with `status` and `body`, and records its head.
    async fn server(status: &'static str, body: &'static str) -> (String, Arc<Mutex<Vec<String>>>) {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let heads = Arc::new(Mutex::new(Vec::new()));
        let seen = heads.clone();
        tokio::spawn(async move {
            while let Ok((mut stream, _)) = listener.accept().await {
                let mut buf = vec![0; 4096];
                let n = stream.read(&mut buf).await.unwrap_or(0);
                seen.lock().unwrap().push(String::from_utf8_lossy(&buf[..n]).to_lowercase());
                let reply = format!("HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}", body.len());
                let _ = stream.write_all(reply.as_bytes()).await;
            }
        });
        (url, heads)
    }

    #[tokio::test]
    async fn a_tile_is_asked_for_once_by_name_and_then_kept() {
        let (url, heads) = server("200 OK", "png").await;
        let cache = tempfile::tempdir().unwrap();
        for _ in 0..2 {
            assert_eq!(tile(&url, cache.path(), 3, 4, 2).await.unwrap(), b"png");
        }
        let heads = heads.lock().unwrap();
        assert_eq!(heads.len(), 1);
        assert!(heads[0].starts_with("get /3/4/2.png "), "{}", heads[0]);
        assert!(heads[0].contains("user-agent: mqlens/"), "{}", heads[0]);
        assert!(!heads[0].contains("referer:"), "{}", heads[0]);
    }

    #[tokio::test]
    async fn a_refused_tile_is_an_error_and_is_not_kept() {
        let (url, _) = server("403 Forbidden", "blocked").await;
        let cache = tempfile::tempdir().unwrap();
        assert!(tile(&url, cache.path(), 3, 4, 2).await.unwrap_err().contains("403"));
        assert_eq!(std::fs::read_dir(cache.path()).unwrap().count(), 0);
    }

    #[tokio::test]
    async fn a_tile_off_the_map_is_never_asked_for() {
        let (url, heads) = server("200 OK", "png").await;
        let cache = tempfile::tempdir().unwrap();
        for (z, x, y) in [(20, 0, 0), (2, 4, 0), (2, 0, 4)] {
            assert_eq!(tile(&url, cache.path(), z, x, y).await.unwrap_err(), "No such map tile");
        }
        assert!(heads.lock().unwrap().is_empty());
    }
}
