//! What both apps need to run `mongodump` and `mongorestore`: finding them,
//! handing them a connection string, and reading what they say.

use std::io::Write;
use std::path::Path;
use std::time::Duration;

use serde::Serialize;

/// URI options whose values are secrets in their own right (lowercase, with
/// `=`): every spelling `normalize_mongodb_uri_options` accepts.
pub(crate) const SECRET_URI_OPTIONS: &[&str] = &[
    "proxypassword=",
    "tlscertificatekeyfilepassword=",
    "sslcertificatekeyfilepassword=",
    "sslclientcertificatekeypassword=",
    "sslpemkeypassword=",
];

/// Replace the value of every secret URI option — the SOCKS5 proxy password
/// and each client-key passphrase spelling — with `***`, wherever it appears
/// after `?`, `&` or `;`. In one URI only `&`, `;` and `#` end a value; in
/// free text (`in_text`) so do quotes, `)` and whitespace, which is safe
/// because the app percent-encodes those inside a passphrase it writes.
pub fn redact_secret_uri_options(input: &str, in_text: bool) -> String {
    let lower = input.to_ascii_lowercase();
    let bytes = input.as_bytes();
    let mut out = String::with_capacity(input.len());
    let mut i = 0;
    while i < input.len() {
        if i > 0 && matches!(bytes[i - 1], b'?' | b'&' | b';') {
            if let Some(key) = SECRET_URI_OPTIONS.iter().find(|k| lower[i..].starts_with(*k)) {
                out.push_str(&input[i..i + key.len()]);
                out.push_str("***");
                // In free text, a URI written inside a quoted string ends only
                // at that string's closing quote: typed shell text need not
                // percent-encode the passphrase, so `)`, spaces or the other
                // quote marks may be part of it.
                let quote = if in_text { enclosing_quote(&lower, bytes, i) } else { None };
                i += key.len();
                // The value ends at the next option, the fragment, or whatever
                // closes the URI in surrounding text.
                while i < input.len() && !matches!(bytes[i], b'&' | b';' | b'#') {
                    let ends = match quote {
                        Some(q) => bytes[i] == q && bytes[i - 1] != b'\\',
                        None => {
                            in_text
                                && (matches!(bytes[i], b'"' | b'\'' | b'`' | b')') || bytes[i].is_ascii_whitespace())
                        }
                    };
                    if ends {
                        break;
                    }
                    i += 1;
                }
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap();
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

/// The quote mark opening the string that holds the URI around `at`: the
/// character just before the nearest preceding `mongodb` scheme, if it is one.
fn enclosing_quote(lower: &str, bytes: &[u8], at: usize) -> Option<u8> {
    let scheme = lower[..at].rfind("mongodb")?;
    let before = *bytes.get(scheme.checked_sub(1)?)?;
    matches!(before, b'"' | b'\'' | b'`').then_some(before)
}

/// Redact the password component of a MongoDB connection string, if any.
/// `mongodb://user:pass@host` -> `mongodb://user:***@host`. Leaves the URI
/// unchanged when there is no userinfo or no password. Secret options
/// (`proxyPassword`, client-key passphrases) are redacted too.
pub fn redact_uri_password(uri: &str) -> String {
    redact_secret_uri_options(&redact_userinfo_password(uri), false)
}

fn redact_userinfo_password(uri: &str) -> String {
    let scheme_end = match uri.find("://") {
        Some(idx) => idx + 3,
        None => return uri.to_string(),
    };
    let rest = &uri[scheme_end..];
    let authority_end = rest.find('/').unwrap_or(rest.len());
    let authority = &rest[..authority_end];
    let at_pos = match authority.rfind('@') {
        Some(idx) => idx,
        None => return uri.to_string(),
    };
    let userinfo = &authority[..at_pos];
    let colon_pos = match userinfo.find(':') {
        Some(idx) => idx,
        None => return uri.to_string(),
    };
    let user = &userinfo[..colon_pos];

    let mut result = String::with_capacity(uri.len());
    result.push_str(&uri[..scheme_end]);
    result.push_str(user);
    result.push_str(":***");
    result.push_str(&authority[at_pos..]);
    result.push_str(&rest[authority_end..]);
    result
}

/// Redact URI passwords in free-form text (raw tool stderr): every
/// whitespace-separated token containing "://" is run through
/// [`redact_uri_password`]; all other tokens — and the original whitespace —
/// pass through unchanged.
pub fn redact_uris_in_text(text: &str) -> String {
    if !text.contains("://") {
        return text.to_string();
    }
    text.split_inclusive(char::is_whitespace)
        .map(|token| {
            if token.contains("://") {
                redact_uri_password(token)
            } else {
                token.to_string()
            }
        })
        .collect()
}

/// Recognize the bundled Database Tools' actual OIDC failure mode: the Go
/// driver's connector rejects a `MONGODB-OIDC` auth mechanism outright when
/// neither an OIDC callback nor `ENVIRONMENT` is configured — which is all
/// mongodump/mongorestore ever supply for a human-login OIDC profile, since
/// they only implement the automated (workload) OIDC flows, not browser
/// login. The failure is immediate and client-side: no server contact, no
/// identity provider, no browser.
///
/// Anchored on the driver's own wording (`OIDCHumanCallback` /
/// `ENVIRONMENT authMechanismProperty`), captured from a real mongodump
/// 100.17.0 run against a live OIDC server — not a guessed phrase like
/// "unsupported authentication mechanism", which this tool never prints.
/// Returns `None` for every other failure, which keeps today's redacted
/// raw-stderr behavior unchanged.
pub fn explain_database_tools_oidc_failure(stderr: &str) -> Option<&'static str> {
    if stderr.contains("OIDCHumanCallback") && stderr.contains("ENVIRONMENT authMechanismProperty")
    {
        Some("tools.errors.oidcUnsupportedByDatabaseTools")
    } else {
        None
    }
}

/// Strip the path database from a MongoDB URI for tool invocations, then
/// append the query parameters mongodump/mongorestore need to avoid hanging
/// on unreachable topology members:
///
/// - `directConnection=true` when `direct_connection` is set (tunneled
///   connections only see one reachable host: the local tunnel endpoint;
///   without this, the driver discovers replica-set members' real IPs via
///   topology discovery and retries them indefinitely) — unless the URI
///   already has an explicit `directConnection=` param, which always wins.
/// - `serverSelectionTimeoutMS=30000` (all invocations) so an unreachable
///   topology fails fast with the tool's own error instead of hanging
///   forever, unless the URI already sets one.
///
/// Parameter names are matched ASCII-case-insensitively per the MongoDB URI
/// spec (connection-string option names are case-insensitive); the query
/// string is not percent-decoded.
pub fn prepare_tool_uri(uri: &str, direct_connection: bool) -> String {
    let stripped = strip_path_database(uri);
    append_tool_query_params(&stripped, direct_connection)
}

/// True when a query-string param's key (the part before '=') equals `name`
/// ASCII-case-insensitively — connection-string option names are
/// case-insensitive per the MongoDB URI spec, so `authsource=` must be
/// recognized as `authSource=` (the Go tools take last-one-wins on
/// duplicates, so a missed match would append a conflicting param).
fn query_param_has_key(param: &str, name: &str) -> bool {
    let key = param.split('=').next().unwrap_or("");
    key.eq_ignore_ascii_case(name)
}

/// Strip the path database from a MongoDB URI for tool invocations
/// (mongodump/mongorestore treat it as a db selector that conflicts with
/// --db/--nsInclude). MongoDB auth semantics: when no authSource query param
/// is present, the path database IS the auth database — so preserve it as
/// authSource=<pathdb> in that case.
fn strip_path_database(uri: &str) -> String {
    let scheme_end = match uri.find("://") {
        Some(idx) => idx + 3,
        None => return uri.to_string(),
    };
    let rest = &uri[scheme_end..];
    // Authority window: everything up to the first '/' after "://". Percent-
    // encoded credentials (e.g. `p%40ss%2Fx`) never contain a raw '/', so this
    // can't be confused by userinfo content — same technique as
    // `redact_uri_password`.
    let authority_end = match rest.find('/') {
        Some(idx) => idx,
        None => return uri.to_string(), // no path at all
    };
    let authority = &rest[..authority_end];
    let after_authority = &rest[authority_end..]; // starts with '/'
    let path_and_rest = &after_authority[1..];

    // The path database is everything up to the next '?' or '#' (or end).
    let path_end = path_and_rest.find(['?', '#']).unwrap_or(path_and_rest.len());
    let db = &path_and_rest[..path_end];
    if db.is_empty() {
        return uri.to_string();
    }
    let remainder = &path_and_rest[path_end..];

    let mut result = String::with_capacity(uri.len() + db.len());
    result.push_str(&uri[..scheme_end]);
    result.push_str(authority);
    result.push('/');

    if let Some(rest_after_q) = remainder.strip_prefix('?') {
        let frag_idx = rest_after_q.find('#').unwrap_or(rest_after_q.len());
        let query = &rest_after_q[..frag_idx];
        let fragment = &rest_after_q[frag_idx..];
        let has_authsource = query.split('&').any(|p| query_param_has_key(p, "authSource"));
        result.push('?');
        if has_authsource {
            result.push_str(query);
        } else if query.is_empty() {
            result.push_str("authSource=");
            result.push_str(db);
        } else {
            result.push_str(query);
            result.push_str("&authSource=");
            result.push_str(db);
        }
        result.push_str(fragment);
    } else {
        // No query string: `remainder` is either empty or a fragment.
        result.push_str("?authSource=");
        result.push_str(db);
        result.push_str(remainder);
    }

    result
}

/// Append `directConnection=true` (if requested and not already present) and
/// `serverSelectionTimeoutMS=30000` (if not already present) to a URI's query
/// string. Operates after [`strip_path_database`], whose output is always
/// either the original `uri` unchanged (no path / empty path segment) or
/// normalized to `scheme://authority/?query`, so the only shapes reaching
/// here are "no path at all", "bare trailing slash", and "slash with query".
fn append_tool_query_params(uri: &str, direct_connection: bool) -> String {
    let scheme_end = match uri.find("://") {
        Some(idx) => idx + 3,
        None => return uri.to_string(),
    };
    let rest = &uri[scheme_end..];
    let after_authority_idx = rest.find(['/', '?']).unwrap_or(rest.len());
    let authority = &rest[..after_authority_idx];
    let after_authority = &rest[after_authority_idx..];

    let query_and_frag = match after_authority.find('?') {
        Some(q_idx) => &after_authority[q_idx + 1..],
        None => "",
    };
    let frag_idx = query_and_frag.find('#').unwrap_or(query_and_frag.len());
    let query = &query_and_frag[..frag_idx];
    let fragment = &query_and_frag[frag_idx..];

    let has_direct_connection =
        query.split('&').any(|p| query_param_has_key(p, "directConnection"));
    let has_timeout =
        query.split('&').any(|p| query_param_has_key(p, "serverSelectionTimeoutMS"));

    let mut extra: Vec<&str> = Vec::new();
    if direct_connection && !has_direct_connection {
        extra.push("directConnection=true");
    }
    if !has_timeout {
        extra.push("serverSelectionTimeoutMS=30000");
    }

    if extra.is_empty() {
        return uri.to_string();
    }

    let mut result = String::with_capacity(uri.len() + 64);
    result.push_str(&uri[..scheme_end]);
    result.push_str(authority);
    result.push('/');
    result.push('?');
    if query.is_empty() {
        result.push_str(&extra.join("&"));
    } else {
        result.push_str(query);
        result.push('&');
        result.push_str(&extra.join("&"));
    }
    result.push_str(fragment);
    result
}

/// Strip TLS-relaxation parameters the MongoDB Database Tools don't support
/// in connection strings and return the equivalent command-line flag.
///
/// The app's Rust driver honors `tlsAllowInvalidCertificates=true` in the
/// URI, but mongodump/mongorestore print "ignoring unsupported URI parameter"
/// and enforce full certificate validation — against a cluster with
/// self-signed certs every handshake then fails and server selection hangs
/// until timeout. `--tlsInsecure` disables certificate and hostname
/// validation, covering all three URI spellings. Option names are matched
/// case-insensitively per the connection-string spec.
pub fn extract_unsupported_tls_params(uri: &str) -> (String, Vec<String>) {
    let query_start = match uri.find('?') {
        Some(idx) => idx,
        None => return (uri.to_string(), Vec::new()),
    };
    let after_q = &uri[query_start + 1..];
    let frag_idx = after_q.find('#').unwrap_or(after_q.len());
    let query = &after_q[..frag_idx];
    let fragment = &after_q[frag_idx..];

    let mut insecure = false;
    let mut matched_any = false;
    let kept: Vec<&str> = query
        .split('&')
        .filter(|param| {
            let key = param.split('=').next().unwrap_or("");
            let is_tls_relax = key.eq_ignore_ascii_case("tlsInsecure")
                || key.eq_ignore_ascii_case("tlsAllowInvalidCertificates")
                || key.eq_ignore_ascii_case("tlsAllowInvalidHostnames");
            if is_tls_relax {
                matched_any = true;
                let value = param.split_once('=').map(|(_, v)| v).unwrap_or("");
                if value.eq_ignore_ascii_case("true") {
                    insecure = true;
                }
            }
            !is_tls_relax
        })
        .collect();

    if !matched_any {
        return (uri.to_string(), Vec::new());
    }

    let mut result = String::with_capacity(uri.len());
    result.push_str(&uri[..query_start]);
    if !kept.is_empty() {
        result.push('?');
        result.push_str(&kept.join("&"));
    }
    result.push_str(fragment);

    let flags = if insecure { vec!["--tlsInsecure".to_string()] } else { Vec::new() };
    (result, flags)
}

/// A single line of progress parsed from mongodump/mongorestore stderr.
#[derive(Clone, Debug)]
pub enum ToolProgress {
    NamespaceDone { ns: String, docs: u64 },
    Info(String),
}

fn parse_ns_docs(rest: &str) -> Option<ToolProgress> {
    let paren_idx = rest.find(" (")?;
    let ns = rest[..paren_idx].to_string();
    let after_paren = &rest[paren_idx + 2..];
    let digits_end = after_paren.find(' ')?;
    let docs: u64 = after_paren[..digits_end].parse().ok()?;
    Some(ToolProgress::NamespaceDone { ns, docs })
}

/// Parse one line of mongodump/mongorestore stderr output into a
/// [`ToolProgress`] event, or `None` if the line carries no progress
/// information we understand.
pub fn parse_tool_progress(line: &str) -> Option<ToolProgress> {
    let content = match line.find('\t') {
        Some(idx) => &line[idx + 1..],
        None => line,
    };

    if let Some(rest) = content.strip_prefix("done dumping ") {
        return parse_ns_docs(rest);
    }
    if let Some(rest) = content.strip_prefix("finished restoring ") {
        return parse_ns_docs(rest);
    }
    if let Some(rest) = content.strip_prefix("writing ") {
        let ns = rest.split(" to ").next()?;
        return Some(ToolProgress::Info(format!("writing {}", ns)));
    }
    if content.contains("document(s)") {
        return Some(ToolProgress::Info(content.to_string()));
    }
    // Periodic in-flight progress for one namespace, e.g.
    // "[########................]  sales.orders  12345/50000  (24.7%)"
    // (mongorestore reports bytes instead of documents; pass both through).
    if let Some(rest) = content.strip_prefix('[').and_then(|r| r.split_once(']')) {
        let progress = rest.1.split_whitespace().collect::<Vec<_>>().join(" ");
        if !progress.is_empty() {
            return Some(ToolProgress::Info(progress));
        }
    }

    None
}

/// Write the temp YAML config mongodump/mongorestore read the URI from
/// (`--uri` on the command line would leak the password via `ps`). 0600 on
/// unix; Windows' default per-user temp-dir ACLs are adequate as-is.
pub fn write_tool_config(uri: &str) -> Result<tempfile::NamedTempFile, String> {
    let mut file = tempfile::NamedTempFile::new()
        .map_err(|e| format!("Failed to create temp config file: {}", e))?;
    // Escape backslashes and double quotes so a URI containing either can't break out
    // of the YAML double-quoted scalar (or, worst case, inject extra YAML keys).
    let escaped_uri = uri.replace('\\', "\\\\").replace('"', "\\\"");
    writeln!(file, "uri: \"{}\"", escaped_uri)
        .map_err(|e| format!("Failed to write temp config file: {}", e))?;
    file.flush().map_err(|e| format!("Failed to write temp config file: {}", e))?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(file.path(), std::fs::Permissions::from_mode(0o600))
            .map_err(|e| format!("Failed to set temp config file permissions: {}", e))?;
    }
    Ok(file)
}

/// A discovered `mongodump`/`mongorestore` executable.
#[derive(Clone, Debug, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct ToolInfo {
    pub path: String,
    pub version: String,
}

/// How many times [`run_version_probe`] retries a spawn that failed with
/// ETXTBSY before giving up on the candidate.
const PROBE_BUSY_RETRIES: u32 = 20;
/// Upper bound on the (doubling) wait between ETXTBSY retries. With
/// [`PROBE_BUSY_RETRIES`] this caps the total wait at under a second.
const PROBE_BUSY_MAX_BACKOFF: Duration = Duration::from_millis(50);

/// `CREATE_NO_WINDOW`: a console would flash up otherwise.
#[cfg(windows)]
pub(crate) const NO_WINDOW: u32 = 0x0800_0000;

/// Spawn `<candidate> --version`, retrying while exec fails with ETXTBSY.
///
/// Why: Linux refuses to exec a file that anything holds open for writing.
/// When a binary was only just written (a tool install, a test stub), a
/// process forked by another thread while the writer's fd was open inherits
/// that fd and keeps it until the child itself execs (`O_CLOEXEC` closes it
/// only then). Until those children exec, spawning the new binary fails with
/// "Text file busy" even though the file is complete and usable. The state
/// clears on its own within moments, so a short bounded retry rides it out.
/// Every other spawn error (e.g. `NotFound` while walking `PATH`) returns
/// immediately.
fn run_version_probe(candidate: &Path) -> std::io::Result<std::process::Output> {
    let mut attempt = 0;
    loop {
        let mut command = std::process::Command::new(candidate);
        #[cfg(windows)]
        std::os::windows::process::CommandExt::creation_flags(&mut command, NO_WINDOW);
        let result = command
            .arg("--version")
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .output();
        match result {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempt < PROBE_BUSY_RETRIES => {
                std::thread::sleep(Duration::from_millis(1 << attempt.min(6)).min(PROBE_BUSY_MAX_BACKOFF));
                attempt += 1;
            }
            other => return other,
        }
    }
}

/// Run `<candidate> --version` and, if it succeeds, return the first line of
/// stdout (trimmed) as the version string. Any spawn failure or non-zero-ish
/// output is treated as "not this candidate" rather than an error.
fn probe_tool(candidate: &std::path::Path) -> Option<ToolInfo> {
    let output = run_version_probe(candidate).ok()?;
    if !output.status.success() {
        return None;
    }
    // Some tool builds print `--version` output to stderr instead of stdout;
    // fall back deliberately rather than treating that as "not this candidate".
    let text = if !output.stdout.is_empty() {
        String::from_utf8_lossy(&output.stdout)
    } else {
        String::from_utf8_lossy(&output.stderr)
    };
    let version = text.lines().next()?.trim().to_string();
    if version.is_empty() {
        return None;
    }
    Some(ToolInfo { path: candidate.to_string_lossy().to_string(), version })
}

fn binary_name(tool: &str) -> String {
    if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_string()
    }
}

/// Locate one tool: prefer `configured_dir` if given (and it works), then
/// `managed_dir` (the app-managed install's bin directory), else walk `PATH`.
pub fn locate_tool(tool: &str, configured_dir: Option<&str>, managed_dir: Option<&Path>) -> Option<ToolInfo> {
    let name = binary_name(tool);

    if let Some(dir) = configured_dir {
        let candidate = std::path::Path::new(dir).join(&name);
        if let Some(info) = probe_tool(&candidate) {
            return Some(info);
        }
    }

    if let Some(dir) = managed_dir {
        let candidate = dir.join(&name);
        if let Some(info) = probe_tool(&candidate) {
            return Some(info);
        }
    }

    let path_var = std::env::var_os("PATH")?;
    for dir in std::env::split_paths(&path_var) {
        let candidate = dir.join(&name);
        if let Some(info) = probe_tool(&candidate) {
            return Some(info);
        }
    }

    None
}

/// Where the app has installed `package`, the newest if there are several.
pub fn managed_tools(config: &Path, package: &str) -> Option<std::path::PathBuf> {
    let installed = std::fs::read_dir(config.join("tools")).ok()?.flatten().filter_map(|entry| {
        let name = entry.file_name().to_string_lossy().into_owned();
        let version = name.strip_prefix(package)?.strip_prefix('-')?;
        let version: Vec<u32> = version.split('.').map(|part| part.parse().unwrap_or(0)).collect();
        Some((version, entry.path().join("bin")))
    });
    installed.max().map(|(_, folder)| folder)
}
