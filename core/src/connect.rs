//! Opening a saved connection and reading from it.

use crate::browse::{self, CollectionInfo};
use crate::driver_client::{apply_main_timeouts, new_client};
use crate::oidc::{BrowserOpener, OidcSession};
use crate::oidc_login::{attach_human_login, check_real_host_before_tunnel, HumanLogin, LoginReport};
use crate::profiles::{ConnectionMode, ConnectionProfile};
use crate::query_text;
use crate::server::shared::Shared;
use crate::ssh_tunnel::{self, SshTunnel};
use crate::summary::summarize;
use crate::uri::{normalize_mongodb_uri_options, uri_requests_oidc};
use futures::stream::BoxStream;
use futures::{StreamExt as _, TryStreamExt as _};
use mongodb::bson::{doc, Bson, Document, RawDocumentBuf};
use mongodb::error::{CommandError, Error, ErrorKind, WriteError, WriteFailure};
use mongodb::options::ClientOptions;
use std::sync::{Arc, Mutex};
use std::time::Duration;

pub(crate) const READ_TIMEOUT: Duration = Duration::from_secs(30);
pub(crate) type Documents = BoxStream<'static, Result<Document, String>>;
/// What this app does only on a connection of its own.
//
// ponytail: until the writes, tools and screens for these are carried over.
const NOT_YET: &str = "MQLens 1.5 cannot do this through an MQLens Server yet.";
/// Longer text is cut: a grid cell is one line, and a document can hold 16 MB.
const CELL_CHARS: usize = 200;

/// Has to be used inside a tokio runtime, but can be dropped anywhere.
pub struct Connection {
    link: Link,
    pub(crate) mode: ConnectionMode,
}

enum Link {
    Direct(Direct),
    /// Opened by an MQLens Server, which has the address and the password.
    Shared(Arc<Shared>),
}

pub(crate) struct Direct {
    pub(crate) client: mongodb::Client,
    /// Where it is, with the password, for tools that connect themselves.
    pub(crate) uri: String,
    /// Whether its company sign-in shows the server the ID token.
    pub(crate) id_token: bool,
    _sign_in: SignIn,
    /// Closes with the connection.
    pub(crate) _tunnel: Option<SshTunnel>,
}

/// The driver's own task runs the sign-in, so dropping the attempt does not end
/// it: left alone it would hold the port the next one needs.
pub(crate) struct SignIn(pub(crate) Arc<OidcSession>);

impl Drop for SignIn {
    fn drop(&mut self) {
        self.0.cancel();
    }
}

impl Connection {
    /// Connects the way the shipping app does, and checks the server answers. A
    /// company sign-in sends the user to `browser`, and does so again later if
    /// the sign-in runs out.
    pub async fn open(profile: &ConnectionProfile, browser: BrowserOpener) -> Result<Self, String> {
        Self::sign_in(profile, browser).await.map_err(in_words)
    }

    async fn sign_in(profile: &ConnectionProfile, browser: BrowserOpener) -> Result<Self, String> {
        let report = Arc::new(Mutex::new(LoginReport::default()));
        let recorder = report.clone();
        let session = OidcSession::new(Arc::new(move |phase| {
            if let Ok(mut report) = recorder.lock() {
                report.record(&phase);
            }
        }));
        let sign_in = SignIn(session.clone());
        let mut oidc = profile.oidc.clone().unwrap_or_default();
        let mut uri = profile.uri.clone();
        let mut tunnel = None;
        if let Some(ssh) = profile.ssh.as_ref().filter(|ssh| ssh.enabled) {
            if uri_requests_oidc(&uri) {
                oidc = check_real_host_before_tunnel(&uri, Some(&oidc))?;
            }
            ssh_tunnel::validate_ssh_uri(&uri)?;
            let (host, port) = ssh_tunnel::extract_target_host_port(&uri);
            let opened = ssh_tunnel::open_tunnel(ssh, host, port).await?;
            uri = ssh_tunnel::rewrite_uri_hosts(&uri, "127.0.0.1", opened.local_port);
            tunnel = Some(opened);
        }

        let uri = normalize_mongodb_uri_options(&uri);
        let mut options = ClientOptions::parse(&uri)
            .await
            .map_err(|e| {
                let said = format!("Failed to parse connection URI: {e}");
                explain(&summarize(profile).hosts, &said).unwrap_or(said)
            })?;
        options.app_name = Some("MQLens-Engine".to_string());
        apply_main_timeouts(&mut options);
        attach_human_login(&mut options, HumanLogin::interactive(Some(&oidc), None, browser), session)?;
        let client = new_client(options).map_err(|e| format!("Failed to create client: {e}"))?;
        client
            .database("admin")
            .run_command(doc! { "ping": 1 })
            .await
            .map_err(|e| match report.lock().ok().and_then(|report| report.ping_failure_key(&e)) {
                Some(key) => key.to_string(),
                None => why_not(&e, &summarize(profile).hosts),
            })?;
        let direct = Direct { client, uri, id_token: oidc.use_id_token, _sign_in: sign_in, _tunnel: tunnel };
        Ok(Self { link: Link::Direct(direct), mode: profile.connection_mode })
    }

    pub(crate) fn through(shared: Shared, mode: ConnectionMode) -> Self {
        Self { link: Link::Shared(Arc::new(shared)), mode }
    }

    /// The way to the server itself. All that has no way through an MQLens
    /// Server asks here, and is refused.
    pub(crate) fn direct(&self) -> Result<&Direct, String> {
        match &self.link {
            Link::Direct(direct) => Ok(direct),
            Link::Shared(_) => Err(NOT_YET.into()),
        }
    }

    pub(crate) fn client(&self) -> Result<&mongodb::Client, String> {
        Ok(&self.direct()?.client)
    }

    pub(crate) fn shared(&self) -> Option<&Arc<Shared>> {
        match &self.link {
            Link::Direct(_) => None,
            Link::Shared(shared) => Some(shared),
        }
    }

    /// Whether an MQLens Server opened it.
    pub fn is_shared(&self) -> bool {
        self.shared().is_some()
    }

    pub async fn databases(&self) -> Result<Vec<String>, String> {
        if let Some(shared) = self.shared() {
            return shared.databases().await;
        }
        self.client()?
            .list_database_names()
            .await
            .map_err(|e| format!("Failed to list databases: {e}"))
    }

    pub async fn collections(&self, database: &str) -> Result<Vec<CollectionInfo>, String> {
        if let Some(shared) = self.shared() {
            return shared.collections(database).await;
        }
        browse::list_collections(&self.client()?.database(database)).await
    }

    /// One page of what `query` finds, after the first `skip` documents.
    pub async fn find(
        &self,
        database: &str,
        collection: &str,
        query: &Find,
        skip: u64,
        size: usize,
    ) -> Result<Page, String> {
        if let Some(shared) = self.shared() {
            // One more, as below.
            let most = Some(size as u64 + 1);
            let found = shared.find(database, collection, &query.filter, &query.sort, &query.fields, skip, most);
            return page_of(found.await?, size).await;
        }
        let failed = |e| refusal("read", e);
        let found = self
            .client()?
            .database(database)
            .collection(collection)
            .find(query.filter.clone())
            .sort(query.sort.clone())
            .projection(query.fields.clone())
            .skip(skip)
            // One more tells whether there is a next page.
            .limit(size as i64 + 1)
            .max_time(READ_TIMEOUT)
            .await
            .map_err(failed)?;
        first_of(found, size, failed).await
    }

    /// How many documents `query` finds in all. Without a filter the server
    /// answers from what it keeps, which can be slightly off after a crash.
    pub async fn count(&self, database: &str, collection: &str, query: &Find) -> Result<u64, String> {
        if let Some(shared) = self.shared() {
            return shared.count(database, collection, &query.filter, query.filter.is_empty()).await;
        }
        let collection = self.client()?.database(database).collection::<Document>(collection);
        let count = if query.filter.is_empty() {
            collection.estimated_document_count().max_time(READ_TIMEOUT).await
        } else {
            collection.count_documents(query.filter.clone()).max_time(READ_TIMEOUT).await
        };
        count.map_err(|e| refusal("count", e))
    }
}

/// The first `size` documents of `found`, and whether there are others.
pub(crate) async fn page_of(found: Documents, size: usize) -> Result<Page, String> {
    let mut documents: Vec<Document> = found.take(size + 1).try_collect().await?;
    let more = documents.len() > size;
    documents.truncate(size);
    Ok(Page::new(documents, more))
}

/// The first `size` documents of `found`, which holds one more if there are others.
pub(crate) async fn first_of(
    found: mongodb::Cursor<RawDocumentBuf>,
    size: usize,
    failed: impl Fn(Error) -> String,
) -> Result<Page, String> {
    let found: Vec<RawDocumentBuf> = found.try_collect().await.map_err(failed)?;
    // Read as raw documents: the driver's own reading takes a stored
    // `{ "$numberLong": "7" }` for a number.
    let mut documents = found
        .iter()
        .map(|raw| Document::try_from(raw.as_ref()))
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("Failed to read documents: {e}"))?;
    let more = documents.len() > size;
    documents.truncate(size);
    Ok(Page::new(documents, more))
}

/// Why the server would not `act` on documents, without the raw reply that the
/// driver adds to its words.
pub(crate) fn refusal(act: &str, error: Error) -> String {
    refusal_of(act, "documents", error)
}

pub(crate) fn refusal_of(act: &str, what: &str, error: Error) -> String {
    match error.kind.as_ref() {
        ErrorKind::Command(CommandError { message, .. })
        | ErrorKind::Write(WriteFailure::WriteError(WriteError { message, .. })) => {
            format!("The server refused this: {message}")
        }
        _ => format!("Failed to {act} {what}: {error}"),
    }
}

/// The sign-in reports a failure as its key in the shipping app's messages.
pub(crate) fn in_words(error: String) -> String {
    if !error.starts_with("auth.oidc.") {
        return error;
    }
    let messages: serde_json::Value =
        serde_json::from_str(include_str!("../../src/locales/en/connections.json")).unwrap_or_default();
    let message = messages.pointer(&format!("/{}", error.replace('.', "/")));
    message.and_then(|message| message.as_str()).map_or(error, str::to_string)
}

/// The driver names the host it tried, which may then be part of a password.
pub(crate) const UNREADABLE_HOSTS: &str = "The server could not be reached. If the password has special characters, they must be percent-encoded in the address.";

/// What went wrong, where the driver's own words do not make it plain.
pub(crate) fn explain(hosts: &str, said: &str) -> Option<String> {
    let what = if said.contains("invalid peer certificate") {
        format!("The certificate of {hosts} is not trusted.")
    } else if said.contains("None of the available servers suitable") {
        format!("{hosts} answered, but has no primary server.")
    } else if said.contains("DNS error: no records found") {
        format!("No servers are listed in DNS for {hosts}.")
    } else {
        return None;
    };
    Some(format!("{what}\n{said}"))
}

/// Why a server could not be used: what happened, then what the driver said.
fn why_not(error: &Error, hosts: &str) -> String {
    if hosts.is_empty() {
        return UNREADABLE_HOSTS.into();
    }
    let said = error.kind.to_string();
    if let Some(explained) = explain(hosts, &said) {
        return explained;
    }
    let what = match *error.kind {
        ErrorKind::ServerSelection { .. } => format!("No server answered at {hosts}."),
        ErrorKind::Authentication { .. } => "The server refused the sign-in.".to_string(),
        _ => format!("{hosts} did not accept the connection."),
    };
    format!("{what}\n{said}")
}

/// What to look for in a collection.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Find {
    pub(crate) filter: Document,
    pub(crate) sort: Document,
    pub(crate) fields: Document,
}

impl Find {
    /// Reads what was typed. An empty part asks for nothing.
    pub fn read(filter: &str, sort: &str, fields: &str) -> Result<Self, String> {
        Ok(Self {
            filter: query_text::parse_filter(filter).map_err(|e| format!("Filter. {e}"))?,
            sort: query_text::parse(sort).map_err(|e| format!("Sort. {e}"))?,
            fields: query_text::parse(fields).map_err(|e| format!("Fields. {e}"))?,
        })
    }
}

impl Find {
    /// The filter as one line of text, unless it is empty and so finds everything.
    pub fn filter_text(&self) -> Option<String> {
        (!self.filter.is_empty()).then(|| query_text::one_line(&self.filter))
    }
}

/// Documents as a grid shows them.
#[derive(Debug, PartialEq)]
pub struct Page {
    /// Top-level fields, in the order first seen.
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
    pub documents: Vec<Document>,
    /// Whether a next page has documents.
    pub more: bool,
}

impl Page {
    pub(crate) fn new(documents: Vec<Document>, more: bool) -> Self {
        let mut columns: Vec<String> = Vec::new();
        for field in documents.iter().flat_map(Document::keys) {
            if !columns.contains(field) {
                columns.push(field.clone());
            }
        }
        let rows = documents
            .iter()
            .map(|document| {
                columns.iter().map(|field| document.get(field).map(cell).unwrap_or_default()).collect()
            })
            .collect();
        Self { columns, rows, documents, more }
    }
}

pub(crate) fn cell(value: &Bson) -> String {
    let count = |n: usize, one: &str| format!("{n} {one}{}", if n == 1 { "" } else { "s" });
    match value {
        Bson::String(text) => text.chars().take(CELL_CHARS).collect(),
        Bson::ObjectId(id) => id.to_hex(),
        Bson::DateTime(at) => at.try_to_rfc3339_string().unwrap_or_else(|_| at.timestamp_millis().to_string()),
        Bson::Document(inner) => format!("{{ {} }}", count(inner.len(), "field")),
        Bson::Array(items) => format!("[ {} ]", count(items.len(), "item")),
        Bson::Int32(n) => n.to_string(),
        Bson::Int64(n) => n.to_string(),
        Bson::Double(n) => n.to_string(),
        Bson::Decimal128(n) => n.to_string(),
        Bson::Boolean(b) => b.to_string(),
        Bson::Null => "null".into(),
        Bson::Binary(binary) => format!("Binary, {}", count(binary.bytes.len(), "byte")),
        other => other.clone().into_relaxed_extjson().to_string().chars().take(CELL_CHARS).collect(),
    }
}

#[cfg(test)]
mod tests {
    use super::explain;

    /// The driver's words, as real servers and a real lookup made it say them.
    #[test]
    fn what_the_driver_says_is_explained() {
        for (said, what) in [
            (
                "Server selection timeout: None of the available servers suitable for criteria ReadPreference(Primary). Topology: { Type: ReplicaSetNoPrimary }",
                "db.example.net answered, but has no primary server.",
            ),
            (
                "Kind: An error occurred during DNS resolution: DNS error: no records found for Query { name: Name(\"_mongodb._tcp.db.example.net.\") }",
                "No servers are listed in DNS for db.example.net.",
            ),
        ] {
            assert_eq!(explain("db.example.net", said), Some(format!("{what}\n{said}")));
        }
        assert_eq!(explain("db.example.net", "SCRAM failure: Authentication failed."), None);
    }
}
