//! Opening a saved connection and reading from it.

use crate::browse::{self, CollectionInfo};
use crate::driver_client::{apply_main_timeouts, new_client};
use crate::profiles::ConnectionProfile;
use crate::ssh_tunnel::{self, SshTunnel};
use crate::summary::summarize;
use crate::uri::{normalize_mongodb_uri_options, uri_requests_oidc};
use futures::TryStreamExt as _;
use mongodb::bson::{doc, Bson, Document};
use mongodb::error::{Error, ErrorKind};
use mongodb::options::ClientOptions;
use std::time::Duration;

/// How many documents a collection opens with.
pub const PAGE_SIZE: i64 = 50;
const READ_TIMEOUT: Duration = Duration::from_secs(30);
/// Longer text is cut: a grid cell is one line, and a document can hold 16 MB.
const CELL_CHARS: usize = 200;

/// Has to be used inside a tokio runtime, but can be dropped anywhere.
pub struct Connection {
    client: mongodb::Client,
    /// Closes with the connection.
    _tunnel: Option<SshTunnel>,
}

impl Connection {
    /// Connects the way the shipping app does, and checks the server answers.
    pub async fn open(profile: &ConnectionProfile) -> Result<Self, String> {
        let mut uri = profile.uri.clone();
        if uri_requests_oidc(&uri) {
            return Err("MQLens 1.5 cannot sign in with OIDC yet. Use the current app for this connection.".into());
        }
        let mut tunnel = None;
        if let Some(ssh) = profile.ssh.as_ref().filter(|ssh| ssh.enabled) {
            ssh_tunnel::validate_ssh_uri(&uri)?;
            let (host, port) = ssh_tunnel::extract_target_host_port(&uri);
            let opened = ssh_tunnel::open_tunnel(ssh, host, port).await?;
            uri = ssh_tunnel::rewrite_uri_hosts(&uri, "127.0.0.1", opened.local_port);
            tunnel = Some(opened);
        }

        let mut options = ClientOptions::parse(normalize_mongodb_uri_options(&uri))
            .await
            .map_err(|e| format!("Failed to parse connection URI: {e}"))?;
        options.app_name = Some("MQLens-Engine".to_string());
        apply_main_timeouts(&mut options);
        let client = new_client(options).map_err(|e| format!("Failed to create client: {e}"))?;
        client
            .database("admin")
            .run_command(doc! { "ping": 1 })
            .await
            .map_err(|e| why_not(&e, &summarize(profile).hosts))?;
        Ok(Self { client, _tunnel: tunnel })
    }

    pub async fn databases(&self) -> Result<Vec<String>, String> {
        self.client
            .list_database_names()
            .await
            .map_err(|e| format!("Failed to list databases: {e}"))
    }

    pub async fn collections(&self, database: &str) -> Result<Vec<CollectionInfo>, String> {
        browse::list_collections(&self.client.database(database)).await
    }

    pub async fn first_documents(&self, database: &str, collection: &str) -> Result<Page, String> {
        let documents: Vec<Document> = self
            .client
            .database(database)
            .collection(collection)
            .find(doc! {})
            .limit(PAGE_SIZE)
            .max_time(READ_TIMEOUT)
            .await
            .map_err(|e| format!("Failed to read documents: {e}"))?
            .try_collect()
            .await
            .map_err(|e| format!("Failed to read documents: {e}"))?;
        Ok(Page::new(&documents))
    }
}

/// Why a server could not be used: what happened, then what the driver said.
fn why_not(error: &Error, hosts: &str) -> String {
    if hosts.is_empty() {
        // The driver names the host it tried, which here may be part of a password.
        return "The server could not be reached. If the password has special characters, they must be percent-encoded in the address.".into();
    }
    let what = match *error.kind {
        ErrorKind::ServerSelection { .. } => format!("No server answered at {hosts}."),
        ErrorKind::Authentication { .. } => "The server refused the sign-in.".to_string(),
        _ => format!("{hosts} did not accept the connection."),
    };
    format!("{what}\n{}", error.kind)
}

/// Documents as a grid shows them.
#[derive(Debug, PartialEq)]
pub struct Page {
    /// Top-level fields, in the order first seen.
    pub columns: Vec<String>,
    pub rows: Vec<Vec<String>>,
}

impl Page {
    fn new(documents: &[Document]) -> Self {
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
        Self { columns, rows }
    }
}

fn cell(value: &Bson) -> String {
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
