//! Writing saved connections down, to share them or to move them to another
//! computer.

use crate::mongotools::SECRET_URI_OPTIONS;
use crate::profiles::{ConnectionProfile, SshAuth};
use mongodb::options::ClientOptions;
use percent_encoding::{utf8_percent_encode, AsciiSet, NON_ALPHANUMERIC};
use serde_json::json;
use std::io::Write;
use std::path::Path;

/// What goes along with the names and addresses.
#[derive(Clone, Copy)]
pub struct Share {
    /// Every secret, not only the one to sign in with.
    pub passwords: bool,
    /// What comes after the `?`.
    pub settings: bool,
}

/// The connection string `uri` with only what `share` lets through.
pub fn one(uri: &str, share: Share) -> Result<String, String> {
    let uri = uri.trim();
    let (address, query) = uri.split_once('?').unwrap_or((uri, ""));
    if share.passwords && share.settings {
        return Ok(uri.into());
    }
    if share.passwords {
        return Ok(address.split('#').next().unwrap_or(address).into());
    }
    // The `?` may belong to a password that was not escaped.
    if query.contains('@') {
        return Err("there is an @ after the ?, so its password cannot be left out safely. Write that @ as %40.".into());
    }
    let (scheme, rest) = address.split_once("://").unwrap_or(("", address));
    let rest = match rest.rsplit_once('@') {
        Some((account, hosts)) => format!("{}@{hosts}", account.split(':').next().unwrap_or_default()),
        None => rest.into(),
    };
    let mut shared = format!("{scheme}://{rest}");
    if let Some(at) = shared.find('#') {
        shared.truncate(at);
    }
    let options = query.split('#').next().unwrap_or_default().split(['&', ';']);
    let options: Vec<_> = options.filter(|option| !option.is_empty() && !is_secret(option)).collect();
    if share.settings && !options.is_empty() {
        shared = format!("{shared}?{}", options.join("&"));
    }
    Ok(shared)
}

fn is_secret(option: &str) -> bool {
    let option = percent_encoding::percent_decode_str(option).decode_utf8_lossy();
    let option = option.trim().to_ascii_lowercase();
    SECRET_URI_OPTIONS.iter().any(|secret| option.starts_with(secret)) || option.contains("aws_session_token")
}

/// `profiles` as JSON that MQLens can import, their tunnels with them.
pub fn all(profiles: &[ConnectionProfile], share: Share) -> Result<String, String> {
    let written = profiles.iter().map(|profile| {
        let uri = one(&profile.uri, share).map_err(|error| format!("{}: {error}", profile.name))?;
        let mut written = json!({ "name": profile.name, "uri": uri });
        if let Some(ssh) = profile.ssh.as_ref().filter(|ssh| ssh.enabled) {
            let auth = match &ssh.auth {
                SshAuth::Password { .. } if !share.passwords => json!({ "type": "password" }),
                SshAuth::Key { path, .. } if !share.passwords => json!({ "type": "key", "path": path }),
                auth => json!(auth),
            };
            written["ssh"] = json!({ "host": ssh.host, "port": ssh.port, "user": ssh.user, "auth": auth });
        }
        Ok(written)
    });
    let written = written.collect::<Result<Vec<_>, String>>()?;
    serde_json::to_string_pretty(&json!({ "connections": written })).map_err(|e| e.to_string())
}

/// Writes `text` to a file that only its owner can read, once it is whole.
pub fn save(path: &Path, text: &str) -> Result<(), String> {
    let failed = |e: std::io::Error| format!("{}: {e}", path.display());
    let folder = path.parent().unwrap_or(path);
    let mut file = tempfile::NamedTempFile::new_in(folder).map_err(failed)?;
    file.write_all(text.as_bytes()).map_err(failed)?;
    file.as_file().sync_all().map_err(failed)?;
    file.persist(path).map_err(|e| failed(e.error))?;
    Ok(())
}

/// URI option values keep the RFC 3986 unreserved characters.
const OPTION_VALUE: &AsciiSet = &NON_ALPHANUMERIC.remove(b'-').remove(b'_').remove(b'.').remove(b'~');

/// The `mongodb://` form of a `mongodb+srv://` URI: its userinfo, path and
/// options kept, the host replaced by the resolved `hosts`, and what SRV
/// implies or DNS supplied — TLS, and the TXT record's replicaSet, authSource
/// and loadBalanced — added unless the URI set them itself.
pub fn seed_list_uri(
    srv_uri: &str,
    hosts: &[String],
    repl_set: Option<&str>,
    auth_source: Option<&str>,
    load_balanced: bool,
) -> String {
    let rest = srv_uri.split_once("://").map_or(srv_uri, |(_, r)| r);
    let (authority, tail) = rest.find(['/', '?']).map_or((rest, ""), |i| rest.split_at(i));
    let userinfo = authority.rfind('@').map_or("", |i| &authority[..=i]);
    let (path, query) = tail.split_once('?').unwrap_or((tail, ""));
    let path = path.strip_prefix('/').unwrap_or(path);

    // srvServiceName and srvMaxHosts are only valid on mongodb+srv://.
    let srv_only = |p: &&str| {
        let key = p.split('=').next().unwrap_or("");
        key.eq_ignore_ascii_case("srvServiceName") || key.eq_ignore_ascii_case("srvMaxHosts")
    };
    let mut params: Vec<String> =
        query.split(['&', ';']).filter(|p| !p.is_empty()).filter(|p| !srv_only(p)).map(str::to_string).collect();
    let has = |params: &[String], keys: &[&str]| {
        params.iter().any(|p| keys.iter().any(|k| p.split('=').next().is_some_and(|key| key.eq_ignore_ascii_case(k))))
    };
    if !has(&params, &["tls", "ssl"]) {
        params.push("tls=true".into());
    }
    if let Some(set) = repl_set.filter(|_| !has(&params, &["replicaSet"])) {
        params.push(format!("replicaSet={}", utf8_percent_encode(set, OPTION_VALUE)));
    }
    if let Some(source) = auth_source.filter(|_| !has(&params, &["authSource"])) {
        params.push(format!("authSource={}", utf8_percent_encode(source, OPTION_VALUE)));
    }
    if load_balanced && !has(&params, &["loadBalanced"]) {
        params.push("loadBalanced=true".into());
    }
    format!("mongodb://{userinfo}{}/{path}?{}", hosts.join(","), params.join("&"))
}

/// Resolve a `mongodb+srv://` URI's SRV and TXT records into a seed-list URI,
/// for exporting to tools that cannot read SRV.
pub async fn resolve_srv_seed_list(uri: &str) -> Result<String, String> {
    let normalized = crate::uri::normalize_mongodb_uri_options(uri);
    let options = ClientOptions::parse(&normalized).await.map_err(|e| format!("Failed to resolve SRV record: {e}"))?;
    let hosts: Vec<String> = options.hosts.iter().map(|h| h.to_string()).collect();
    let source = options.credential.as_ref().and_then(|c| c.source.as_deref());
    Ok(seed_list_uri(uri, &hosts, options.repl_set_name.as_deref(), source, options.load_balanced == Some(true)))
}
