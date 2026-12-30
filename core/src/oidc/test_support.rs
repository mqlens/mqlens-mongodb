//! Stand-ins for the window and the browser, for tests of the login flow.

use super::{BrowserOpener, OidcSession, PhaseSink};
use std::sync::{Arc, Mutex as StdMutex};

pub fn test_session() -> (Arc<OidcSession>, Arc<StdMutex<Vec<String>>>) {
    let seen = Arc::new(StdMutex::new(Vec::new()));
    let recorder = seen.clone();
    let sink: PhaseSink = Arc::new(move |phase| {
        recorder.lock().unwrap().push(format!("{phase:?}"));
    });
    (OidcSession::new(sink), seen)
}

/// Records the URL instead of opening a browser, and never navigates to
/// it. Stands in for a browser the user never completes.
pub fn recording_opener() -> (BrowserOpener, Arc<StdMutex<Vec<String>>>) {
    let opened = Arc::new(StdMutex::new(Vec::new()));
    let recorder = opened.clone();
    let opener: BrowserOpener = Arc::new(move |url: &str| {
        recorder.lock().unwrap().push(url.to_string());
        Ok(())
    });
    (opener, opened)
}

/// Records the URL *and* fetches it, so the mock IdP's redirect lands on
/// our loopback `/redirect`. Stands in for a human clicking through the
/// browser. Fires the GET on a spawned task rather than blocking: `open`
/// is a synchronous callback (real browser launchers are synchronous),
/// so it cannot itself await a response.
pub fn simulating_opener() -> (BrowserOpener, Arc<StdMutex<Vec<String>>>) {
    simulating_opener_with(reqwest::Client::new())
}

/// `simulating_opener`, browsing with `http` — for an IdP that only a
/// specially configured client can reach (Task 10's TLS mock IdP, whose
/// CA and host name a default client knows nothing about).
pub fn simulating_opener_with(
    http: reqwest::Client,
) -> (BrowserOpener, Arc<StdMutex<Vec<String>>>) {
    let opened = Arc::new(StdMutex::new(Vec::new()));
    let recorder = opened.clone();
    let opener: BrowserOpener = Arc::new(move |url: &str| {
        recorder.lock().unwrap().push(url.to_string());
        let url = url.to_string();
        let http = http.clone();
        tokio::spawn(async move {
            let _ = http.get(&url).send().await;
        });
        Ok(())
    });
    (opener, opened)
}
