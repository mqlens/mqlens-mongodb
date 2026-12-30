//! Stand-ins for the window, the browser and MongoDB, for tests of the login flow.

use super::{BrowserOpener, OidcSession, PhaseSink};
use mongodb::bson::{doc, spec::BinarySubtype, Binary, Document};
use std::io::{Read as _, Write as _};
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

/// Visits a login page and follows it back to the app, as a browser already
/// signed in at the identity provider does.
pub async fn browse(url: &str) {
    reqwest::get(url).await.expect("the login page and the app's redirect answer");
}

/// A MongoDB that takes only company sign-in and holds one database, "shop".
/// It believes any token, or with `refuses` none. Returns its address.
pub fn oidc_mongod(issuer: &str, refuses: bool) -> String {
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap().to_string();
    let issuer = issuer.to_string();
    std::thread::spawn(move || {
        for socket in listener.incoming().flatten() {
            let issuer = issuer.clone();
            std::thread::spawn(move || serve(socket, &issuer, refuses));
        }
    });
    address
}

/// Answers the wire protocol until the driver hangs up.
fn serve(mut socket: std::net::TcpStream, issuer: &str, refuses: bool) -> std::io::Result<()> {
    const OP_REPLY: i32 = 1;
    const OP_QUERY: i32 = 2004;
    const OP_MSG: i32 = 2013;
    loop {
        let mut header = [0; 16];
        socket.read_exact(&mut header)?;
        let field = |at: usize| i32::from_le_bytes(header[at..at + 4].try_into().unwrap());
        let mut body = vec![0; field(0) as usize - 16];
        socket.read_exact(&mut body)?;
        let legacy = field(12) == OP_QUERY;
        // Before the command: flags, and then a section kind, or the collection
        // name and two counts.
        let start = if legacy { 4 + body[4..].iter().position(|b| *b == 0).unwrap() + 9 } else { 5 };
        let command = Document::from_reader(&body[start..]).unwrap();
        let answer = mongodb::bson::to_vec(&answer(&command, issuer, refuses)).unwrap();

        let (op, before) = if legacy {
            // Flags, cursor, first document, one document.
            (OP_REPLY, [vec![0; 16], vec![1, 0, 0, 0]].concat())
        } else {
            (OP_MSG, vec![0; 5])
        };
        let length = (16 + before.len() + answer.len()) as i32;
        let header = [length, 0, field(4), op].map(i32::to_le_bytes).concat();
        socket.write_all(&[header, before, answer].concat())?;
    }
}

fn answer(command: &Document, issuer: &str, refuses: bool) -> Document {
    let payload = |document: Document| Binary {
        subtype: BinarySubtype::Generic,
        bytes: mongodb::bson::to_vec(&document).unwrap(),
    };
    match command.keys().next().map(String::as_str) {
        Some("hello" | "isMaster" | "ismaster") => doc! {
            "ismaster": true, "isWritablePrimary": true, "helloOk": true,
            "minWireVersion": 0, "maxWireVersion": 21, "maxBsonObjectSize": 16_777_216,
            "maxMessageSizeBytes": 48_000_000, "maxWriteBatchSize": 100_000, "ok": 1,
        },
        Some("saslStart") => doc! {
            "conversationId": 1, "done": false, "ok": 1,
            "payload": payload(doc! { "issuer": issuer, "clientId": "mqlens-test" }),
        },
        Some("saslContinue") if refuses => {
            doc! { "ok": 0, "code": 18, "codeName": "AuthenticationFailed", "errmsg": "Authentication failed." }
        }
        Some("saslContinue") => doc! { "conversationId": 1, "done": true, "payload": payload(doc! {}), "ok": 1 },
        Some("listDatabases") => doc! { "databases": [{ "name": "shop", "sizeOnDisk": 1, "empty": false }], "ok": 1 },
        _ => doc! { "ok": 1 },
    }
}
