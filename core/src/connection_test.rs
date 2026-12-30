//! Testing a connection step by step, so a failure says how far it got.

use crate::connect::{in_words, SignIn, UNREADABLE_HOSTS, untrusted};
use crate::oidc::BrowserOpener;
use crate::profiles::{ConnectionProfile, OidcProfileConfig};
use crate::summary::summarize;
use crate::uri::normalize_mongodb_uri_options;
use serde::Serialize;

/// A distinct phase of the connection test, surfaced to the UI checklist, in the
/// order it is shown.
#[derive(Serialize, Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
#[serde(rename_all = "lowercase")]
pub enum TestPhase {
    Parse,
    Resolve,
    Connect,
    /// A human MONGODB-OIDC login, emitted only for that mechanism and only
    /// as the flow reports it (#430). Sits between Connect and Ping in the
    /// checklist, though it physically happens inside the ping: the driver
    /// authenticates lazily on the first operation.
    Authenticate,
    Ping,
}

/// A single live update for one phase: `status` is "start", "ok", or "fail".
#[derive(Serialize, Clone, Debug)]
pub struct PhaseUpdate {
    pub phase: TestPhase,
    pub status: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
}

impl PhaseUpdate {
    fn start(phase: TestPhase) -> Self {
        Self { phase, status: "start".into(), message: None }
    }
    fn ok(phase: TestPhase) -> Self {
        Self { phase, status: "ok".into(), message: None }
    }
    fn fail(phase: TestPhase, message: String) -> Self {
        Self { phase, status: "fail".into(), message: Some(message) }
    }
}

/// `run_connection_test_with_oidc` for callers with no human watching: an
/// OIDC login it reaches has no id the UI knows and never opens a browser.
pub async fn run_connection_test(
    uri: &str,
    ssh: Option<&crate::ssh_tunnel::SshConfig>,
    emit: &(dyn Fn(PhaseUpdate) + Send + Sync),
) -> Result<(), String> {
    let sessions = crate::oidc_login::OidcSessions::default();
    run_connection_test_with_oidc(&sessions, uri, ssh, crate::oidc_login::HumanLogin::unattended(), emit).await
}

/// Tests a saved connection for the 1.5 app: `run_connection_test_with_oidc`
/// with what it reports in words instead of the shipping app's message keys.
pub async fn test_saved(
    profile: &ConnectionProfile,
    browser: BrowserOpener,
    emit: &(dyn Fn(PhaseUpdate) + Send + Sync),
) -> Result<(), String> {
    let hosts = summarize(profile).hosts;
    if hosts.is_empty() {
        emit(PhaseUpdate::fail(TestPhase::Parse, UNREADABLE_HOSTS.into()));
        return Err(UNREADABLE_HOSTS.into());
    }
    let in_words = |error: String| untrusted(&hosts, &error).unwrap_or_else(|| in_words(error));
    let emit = |update: PhaseUpdate| emit(PhaseUpdate { message: update.message.map(in_words), ..update });
    let sessions = crate::oidc_login::OidcSessions::default();
    let login = crate::oidc_login::HumanLogin::interactive(profile.oidc.as_ref(), None, browser);
    run_connection_test_with_oidc(&sessions, &profile.uri, profile.ssh.as_ref(), login, &emit).await.map_err(in_words)
}

/// One step of a human OIDC login, as a row update for the checklist. A
/// failure carries the error's locale key, which the frontend translates.
fn authenticate_update(phase: crate::oidc::OidcPhase) -> PhaseUpdate {
    use crate::oidc::OidcPhase;
    match phase {
        OidcPhase::WaitingForBrowser => PhaseUpdate::start(TestPhase::Authenticate),
        OidcPhase::Completed(_) => PhaseUpdate::ok(TestPhase::Authenticate),
        OidcPhase::Failed(error) => PhaseUpdate::fail(TestPhase::Authenticate, error.locale_key().to_string()),
    }
}

/// Emit one step of the login and record it, so a ping that then fails can
/// be explained by the login.
fn forward_login_phase(
    phase: crate::oidc::OidcPhase,
    emit: &(dyn Fn(PhaseUpdate) + Send + Sync),
    report: &mut crate::oidc_login::LoginReport,
) {
    report.record(&phase);
    emit(authenticate_update(phase));
}

/// Run the connection test as real, observable phases — parse, resolve,
/// connect, ping — emitting a start/ok/fail update for each. Stops at the first
/// failing phase (later phases stay unreported). `emit` is a closure so this
/// core is unit-testable without a Tauri Channel.
///
/// A `MONGODB-OIDC` connection also reports an Authenticate row, and only as
/// the login itself reports progress (D6): the driver authenticates inside
/// the ping, so the row runs within Ping's start and result. The login is
/// registered in `sessions` under `login.login_id` for the length of the
/// call, so the UI can cancel it or reopen its browser tab.
pub async fn run_connection_test_with_oidc(
    sessions: &crate::oidc_login::OidcSessions,
    uri: &str,
    ssh: Option<&crate::ssh_tunnel::SshConfig>,
    login: crate::oidc_login::HumanLogin<'_>,
    emit: &(dyn Fn(PhaseUpdate) + Send + Sync),
) -> Result<(), String> {
    // Mock connections short-circuit: every phase reports ok, offline.
    if uri.starts_with("mongodb://mock") {
        for phase in [TestPhase::Parse, TestPhase::Resolve, TestPhase::Connect, TestPhase::Ping] {
            emit(PhaseUpdate::start(phase.clone()));
            emit(PhaseUpdate::ok(phase));
        }
        return Ok(());
    }

    // Login progress is reported from the driver's own task, which can outlive
    // this call's borrow of `emit`, so the session's sink only queues it and
    // this call forwards it while the ping runs.
    let (progress_tx, mut progress) = tokio::sync::mpsc::unbounded_channel();
    let session = crate::oidc::OidcSession::new(std::sync::Arc::new(move |phase| {
        let _ = progress_tx.send(phase);
    }));
    let _sign_in = SignIn(session.clone());
    // Registered before the DNS lookup, the SSH tunnel and
    // `ClientOptions::parse`, decided from the string alone, as the connect
    // path does: the UI cancels by this id the moment the editor closes, and a
    // cancel sent during any of them must reach this session, which the flow
    // honours before it ever opens a browser. Held to the end of the call.
    let early_login = if crate::oidc_login::uri_requests_oidc(uri) {
        match crate::oidc_login::register_login(sessions, login.login_id.clone(), session.clone()) {
            Ok(registration) => Some(registration),
            Err(e) => {
                emit(PhaseUpdate::start(TestPhase::Parse));
                emit(PhaseUpdate::fail(TestPhase::Parse, e.clone()));
                return Err(e);
            }
        }
    } else {
        None
    };

    let ssh_enabled = ssh.map(|c| c.enabled).unwrap_or(false);

    // Phase 1: Parse the URI.
    emit(PhaseUpdate::start(TestPhase::Parse));
    if ssh_enabled {
        if let Err(e) = crate::ssh_tunnel::validate_ssh_uri(uri) {
            emit(PhaseUpdate::fail(TestPhase::Parse, e.clone()));
            return Err(e);
        }
    }
    let normalized_uri = normalize_mongodb_uri_options(uri);
    let parsed = match mongodb::options::ClientOptions::parse(&normalized_uri).await {
        Ok(options) => options,
        Err(e) => {
            let msg = format!("Failed to parse connection URI: {}", e);
            emit(PhaseUpdate::fail(TestPhase::Parse, msg.clone()));
            return Err(msg);
        }
    };
    emit(PhaseUpdate::ok(TestPhase::Parse));

    let mut targets = probe_targets(uri, &parsed);

    // Phase 2: Resolve the host. With an SSH tunnel the Mongo host is reached
    // remotely (resolved on the far side), so this phase auto-passes.
    emit(PhaseUpdate::start(TestPhase::Resolve));
    if ssh_enabled {
        emit(PhaseUpdate::ok(TestPhase::Resolve));
    } else {
        let looked_up = futures::future::join_all(targets.into_iter().map(|(host, port)| async move {
            match tokio::net::lookup_host((host.as_str(), port)).await.map(|mut addrs| addrs.next().is_some()) {
                Ok(true) => Ok((host, port)),
                Ok(false) => Err(format!("Host did not resolve: {host}")),
                Err(e) => Err(format!("Host did not resolve: {host} ({e})")),
            }
        }))
        .await;
        let (resolved, failed): (Vec<_>, Vec<_>) = looked_up.into_iter().partition(Result::is_ok);
        targets = resolved.into_iter().flatten().collect();
        if targets.is_empty() {
            let msg = failed.into_iter().find_map(Result::err).unwrap_or_default();
            emit(PhaseUpdate::fail(TestPhase::Resolve, msg.clone()));
            return Err(msg);
        }
        emit(PhaseUpdate::ok(TestPhase::Resolve));
    }

    // Through an SSH tunnel the driver sees only 127.0.0.1, so an OIDC
    // login's real host is checked now, before the tunnel opens. A refusal is
    // Authenticate's, as when the driver refuses a host itself. The login then
    // goes on with the profile's config minus its custom list.
    let tunnelled_config: OidcProfileConfig;
    let login = if ssh_enabled && crate::oidc_login::uri_requests_oidc(uri) {
        match crate::oidc_login::check_real_host_before_tunnel(uri, login.config) {
            Ok(config) => {
                tunnelled_config = config;
                crate::oidc_login::HumanLogin { config: Some(&tunnelled_config), ..login }
            }
            Err(key) => {
                emit(PhaseUpdate::fail(TestPhase::Authenticate, key.clone()));
                return Err(key);
            }
        }
    } else {
        login
    };

    // Phase 3: Connect — open the SSH tunnel if configured, else TCP-connect.
    emit(PhaseUpdate::start(TestPhase::Connect));
    let mut effective_uri = uri.to_string();
    let mut _tunnel: Option<crate::ssh_tunnel::SshTunnel> = None;
    if ssh_enabled {
        if let Err(e) = crate::ssh_tunnel::validate_ssh_uri(uri) {
            emit(PhaseUpdate::fail(TestPhase::Connect, e.clone()));
            return Err(e);
        }
        let cfg = ssh.expect("ssh_enabled implies ssh is Some");
        let (target_host, target_port) = crate::ssh_tunnel::extract_target_host_port(uri);
        match crate::ssh_tunnel::open_tunnel(cfg, target_host, target_port).await {
            Ok(t) => {
                effective_uri = crate::ssh_tunnel::rewrite_uri_hosts(uri, "127.0.0.1", t.local_port);
                _tunnel = Some(t);
            }
            Err(e) => {
                emit(PhaseUpdate::fail(TestPhase::Connect, e.clone()));
                return Err(e);
            }
        }
    } else {
        // One reachable member is enough: the driver finds the rest itself.
        let attempts = targets.iter().map(|(host, port)| {
            Box::pin(async move {
                let connect = tokio::net::TcpStream::connect((host.as_str(), *port));
                match tokio::time::timeout(std::time::Duration::from_secs(5), connect).await {
                    Ok(Ok(_stream)) => Ok(()),
                    Ok(Err(e)) => Err(format!("Could not connect to {host}:{port}: {e}")),
                    Err(_) => Err(format!("Could not connect to {host}:{port}: timed out")),
                }
            })
        });
        if let Err(msg) = futures::future::select_ok(attempts).await {
            emit(PhaseUpdate::fail(TestPhase::Connect, msg.clone()));
            return Err(msg);
        }
    }
    emit(PhaseUpdate::ok(TestPhase::Connect));

    // Phase 4: Verify with a driver ping (auth/handshake failures surface here).
    emit(PhaseUpdate::start(TestPhase::Ping));
    let normalized_eff = normalize_mongodb_uri_options(&effective_uri);
    let mut client_options = match mongodb::options::ClientOptions::parse(&normalized_eff).await {
        Ok(o) => o,
        Err(e) => {
            let msg = format!("Failed to parse connection URI: {}", e);
            emit(PhaseUpdate::fail(TestPhase::Ping, msg.clone()));
            return Err(msg);
        }
    };
    client_options.app_name = Some("MQLens-Ping".to_string());
    client_options.connect_timeout = Some(std::time::Duration::from_secs(5));
    client_options.server_selection_timeout = Some(std::time::Duration::from_secs(5));

    // `uri_requests_oidc` reads the URI the way the driver does, so the two
    // agree; should they ever not, the driver's reading still wins and the
    // login is registered here instead. Held to the end of the call: dropping
    // it removes the login's entry.
    let attached = match early_login {
        Some(registration) => crate::oidc_login::attach_human_login(&mut client_options, login, session)
            .map(|()| Some(registration)),
        None => crate::oidc_login::prepare_human_login(&mut client_options, sessions, login, session),
    };
    let _login = match attached {
        Ok(registration) => registration,
        Err(e) => {
            emit(PhaseUpdate::fail(TestPhase::Ping, e.clone()));
            return Err(e);
        }
    };

    let client = match crate::driver_client::new_client(client_options) {
        Ok(c) => c,
        Err(e) => {
            let msg = format!("Failed to create client: {}", e);
            emit(PhaseUpdate::fail(TestPhase::Ping, msg.clone()));
            return Err(msg);
        }
    };

    let admin = client.database("admin");
    let ping = std::future::IntoFuture::into_future(admin.run_command(mongodb::bson::doc! { "ping": 1 }));
    tokio::pin!(ping);
    let mut report = crate::oidc_login::LoginReport::default();
    let outcome = loop {
        tokio::select! {
            outcome = &mut ping => break outcome,
            Some(phase) = progress.recv() => forward_login_phase(phase, emit, &mut report),
        }
    };
    // The flow reports before it returns to the driver, so anything it said
    // is already queued; forward it before the ping's own result.
    while let Ok(phase) = progress.try_recv() {
        forward_login_phase(phase, emit, &mut report);
    }

    let error = match outcome {
        Ok(_) => {
            emit(PhaseUpdate::ok(TestPhase::Ping));
            return Ok(());
        }
        Err(error) => error,
    };
    Err(report_failed_ping(&report, &error, emit))
    // `_tunnel` and `_login` drop here: the temporary tunnel is torn down and
    // the login's entry removed.
}

/// The addresses a connection can open first, so what Resolve and Connect
/// check: the SOCKS5 proxy, or every member the driver knows. Never an SRV
/// name, which has no address of its own. Never empty.
fn probe_targets(uri: &str, options: &mongodb::options::ClientOptions) -> Vec<(String, u16)> {
    if let Some(proxy) = &options.socks5_proxy {
        return vec![(proxy.host.clone(), proxy.port.unwrap_or(1080))];
    }
    let members: Vec<_> = options
        .hosts
        .iter()
        .filter_map(|address| match address {
            mongodb::options::ServerAddress::Tcp { host, port } => Some((host.clone(), port.unwrap_or(27017))),
            _ => None,
        })
        .collect();
    if members.is_empty() {
        return vec![crate::ssh_tunnel::extract_target_host_port(uri)];
    }
    members
}

/// Paint the row a failed ping belongs to and return the test's error: a
/// locale key when the login explains the failure, the driver's text when
/// nothing does.
fn report_failed_ping(
    report: &crate::oidc_login::LoginReport,
    error: &mongodb::error::Error,
    emit: &(dyn Fn(PhaseUpdate) + Send + Sync),
) -> String {
    use crate::oidc_login::PingFailure;
    match report.ping_failure(error) {
        // The Authenticate row already carries the failure. Report it rather
        // than the ping error it caused, so the user sees "browser login
        // expired" and not a server-selection timeout.
        Some(PingFailure::LoginFailed(key)) => key.to_string(),
        // Authentication failed outside the flow: the driver refused the
        // host before calling back, or MongoDB rejected the token the login
        // produced. Authenticate's failure — repainting a row the login may
        // already have marked ok.
        Some(PingFailure::AuthenticateFailed(key)) => {
            emit(PhaseUpdate::fail(TestPhase::Authenticate, key.to_string()));
            key.to_string()
        }
        // The login succeeded and the ping failed anyway: Ping's failure,
        // explained as such.
        Some(PingFailure::PingFailed(key)) => {
            emit(PhaseUpdate::fail(TestPhase::Ping, key.to_string()));
            key.to_string()
        }
        None => {
            let msg = format!("Database ping failed: {}", error);
            emit(PhaseUpdate::fail(TestPhase::Ping, msg.clone()));
            msg
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // ---- the Authenticate test phase (#430) ------------------------------

    #[test]
    fn the_authenticate_phase_serialises_as_a_stable_wire_value() {
        let json = serde_json::to_value(PhaseUpdate::start(TestPhase::Authenticate)).unwrap();
        assert_eq!(json["phase"], "authenticate");
    }

    /// The row's message is a locale key the frontend translates — never
    /// English, and never anything from the flow beyond the error category.
    #[test]
    fn login_progress_maps_onto_the_authenticate_row() {
        let seen: Vec<(TestPhase, String, Option<String>)> = [
            crate::oidc::OidcPhase::WaitingForBrowser,
            crate::oidc::OidcPhase::Completed(crate::oidc::Presented::AccessToken),
            crate::oidc::OidcPhase::Failed(crate::oidc::OidcError::TimedOut),
        ]
        .into_iter()
        .map(authenticate_update)
        .map(|u| (u.phase, u.status, u.message))
        .collect();

        assert_eq!(
            seen,
            vec![
                (TestPhase::Authenticate, "start".to_string(), None),
                (TestPhase::Authenticate, "ok".to_string(), None),
                (TestPhase::Authenticate, "fail".to_string(), Some("auth.oidc.errors.timedOut".to_string())),
            ]
        );
    }

    // Passes Parse, Resolve and Connect, so a test against it reaches the ping.
    use crate::oidc_login::test_support::silent_server;

    type PhaseLog = std::sync::Arc<std::sync::Mutex<Vec<(TestPhase, String)>>>;

    fn phase_recorder() -> (PhaseLog, impl Fn(PhaseUpdate) + Send + Sync) {
        let log: PhaseLog = Default::default();
        let recorder = log.clone();
        (log, move |u: PhaseUpdate| recorder.lock().unwrap().push((u.phase, u.status)))
    }

    /// Ticking both "Allow invalid" boxes must connect. The driver refuses
    /// `tlsInsecure` beside `tlsAllowInvalidCertificates`, whatever they say.
    #[tokio::test]
    async fn both_allow_invalid_options_parse_and_skip_certificate_checks() {
        for query in [
            "tlsAllowInvalidHostnames=true&tlsAllowInvalidCertificates=true",
            "tlsInsecure=true&tlsAllowInvalidCertificates=true",
            "tlsAllowInvalidCertificates=true&tlsInsecure=true",
            "tlsAllowInvalidHostnames=false&tlsAllowInvalidCertificates=true",
        ] {
            let uri = normalize_mongodb_uri_options(&format!("mongodb://db:27017/?tls=true&{query}"));
            let parsed = mongodb::options::ClientOptions::parse(&uri).await.unwrap_or_else(|e| panic!("{query}: {e}"));
            let Some(mongodb::options::Tls::Enabled(tls)) = parsed.tls else { panic!("{query}: TLS is off") };
            assert_eq!(tls.allow_invalid_certificates, Some(true), "{query}");
        }
    }

    /// The driver cannot skip only the hostname check, so asking for that
    /// while insisting on valid certificates stays an error. It must not
    /// quietly turn certificate checks off.
    #[tokio::test]
    async fn relaxed_hostnames_with_strict_certificates_is_still_refused() {
        let uri = normalize_mongodb_uri_options(
            "mongodb://db:27017/?tls=true&tlsAllowInvalidHostnames=true&tlsAllowInvalidCertificates=false",
        );
        assert!(mongodb::options::ClientOptions::parse(&uri).await.is_err());
    }

    /// An SRV name has no address of its own: the members the driver resolved
    /// from it are what a connection opens.
    #[tokio::test]
    async fn an_srv_connection_is_probed_at_its_resolved_members() {
        let resolved = mongodb::options::ClientOptions::parse("mongodb://shard-00.example.net:27018,shard-01.example.net")
            .await
            .unwrap();
        assert_eq!(
            probe_targets("mongodb+srv://u:p@cluster0.example.net/db", &resolved),
            vec![("shard-00.example.net".to_string(), 27018), ("shard-01.example.net".to_string(), 27017)]
        );
    }

    /// A SOCKS5 proxy without authentication. It reports the first host it is
    /// asked for, then pipes to `backend`, or hangs up when there is none.
    async fn socks5_proxy(backend: Option<std::net::SocketAddr>) -> (u16, tokio::sync::mpsc::UnboundedReceiver<String>) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let (asked_tx, asked) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            while let Ok((mut client, _)) = listener.accept().await {
                let asked_tx = asked_tx.clone();
                tokio::spawn(async move {
                    let mut head = [0u8; 2];
                    client.read_exact(&mut head).await?;
                    let mut methods = vec![0u8; head[1] as usize];
                    client.read_exact(&mut methods).await?;
                    client.write_all(&[5, 0]).await?;
                    // VER CMD RSV ATYP LEN, a domain name (3) and its port.
                    let mut request = [0u8; 5];
                    client.read_exact(&mut request).await?;
                    assert_eq!(request[3], 3, "the proxy, not this machine, must resolve the name");
                    let mut name = vec![0u8; request[4] as usize + 2];
                    client.read_exact(&mut name).await?;
                    name.truncate(request[4] as usize);
                    let _ = asked_tx.send(String::from_utf8_lossy(&name).into_owned());
                    client.write_all(&[5, 0, 0, 1, 0, 0, 0, 0, 0, 0]).await?;
                    if let Some(backend) = backend {
                        let mut server = tokio::net::TcpStream::connect(backend).await?;
                        tokio::io::copy_bidirectional(&mut client, &mut server).await?;
                    }
                    Ok::<_, std::io::Error>(())
                });
            }
        });
        (port, asked)
    }

    /// Behind a proxy this machine often cannot resolve or reach the server
    /// itself, so the test checks the proxy and lets the driver go through it.
    #[tokio::test]
    async fn a_proxied_connection_reaches_the_server_through_the_proxy_alone() {
        let (port, mut asked) = socks5_proxy(None).await;
        let (log, emit) = phase_recorder();
        let uri = format!("mongodb://db.invalid:27017/?directConnection=true&proxyHost=127.0.0.1&proxyPort={port}");
        let error = run_connection_test(&uri, None, &emit).await.expect_err("nothing answers behind the proxy");

        let failed: Vec<TestPhase> =
            log.lock().unwrap().iter().filter(|(_, status)| status == "fail").map(|(phase, _)| phase.clone()).collect();
        assert_eq!(failed, vec![TestPhase::Ping], "{error}");
        assert_eq!(asked.try_recv().as_deref(), Ok("db.invalid"));
    }

    /// One member being down, or gone from DNS, does not make the cluster
    /// unreachable: the driver would use another, so the test reaches the ping.
    #[tokio::test]
    async fn a_dead_first_member_does_not_fail_the_test_before_the_ping() {
        let live = silent_server().await;
        let closed = crate::oidc_login::test_support::closed_port();
        for dead in [format!("127.0.0.1:{closed}"), "gone.invalid:27017".to_string()] {
            let (log, emit) = phase_recorder();
            let uri = format!("mongodb://{dead},127.0.0.1:{live}/");
            let _ = run_connection_test(&uri, None, &emit).await;
            let failed: Vec<TestPhase> =
                log.lock().unwrap().iter().filter(|(_, status)| status == "fail").map(|(phase, _)| phase.clone()).collect();
            assert_eq!(failed, vec![TestPhase::Ping], "{dead} is down");
        }
    }

    /// The tunnel's local port means nothing to a proxy on another machine.
    #[tokio::test]
    async fn an_ssh_tunnel_refuses_a_proxy() {
        let refused = crate::ssh_tunnel::validate_ssh_uri("mongodb://db:27017/?proxyhost=proxy.corp&proxyPort=1080");
        assert!(refused.unwrap_err().contains("SOCKS5"));
        assert!(crate::ssh_tunnel::validate_ssh_uri("mongodb://db:27017/proxyHost?appName=proxyHost").is_ok());
    }

    const OS_STORE_CHILD: &str = "MQLENS_TEST_DB_OS_STORE_CHILD";

    /// Run `the_driver_reaches_a_server_whose_root_is_only_in_ssl_cert_file` in
    /// a child process: `SSL_CERT_FILE` stands in for the OS store (see
    /// `oidc.rs`, `the_idp_client_also_trusts_the_os_certificate_store`) and is
    /// process-global.
    #[test]
    fn the_driver_also_trusts_the_os_certificate_store() {
        let ca = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../fixtures/oidc-test-ca.pem");
        let (_, module) = module_path!().split_once("::").expect("a crate-qualified module path");
        let output = std::process::Command::new(std::env::current_exe().unwrap())
            .arg(format!("{module}::the_driver_reaches_a_server_whose_root_is_only_in_ssl_cert_file"))
            .args(["--exact", "--include-ignored", "--nocapture", "--test-threads=1"])
            .env(OS_STORE_CHILD, "1")
            .env("SSL_CERT_FILE", &ca)
            .env_remove("SSL_CERT_DIR")
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(
            output.status.success() && stdout.contains("test result: ok. 1 passed"),
            "--- child stdout ---\n{stdout}\n--- child stderr ---\n{}",
            String::from_utf8_lossy(&output.stderr)
        );
    }

    /// The fixture's certificate names `host.docker.internal`, which the proxy
    /// resolves here. Decrypted bytes at the server prove the driver accepted
    /// the certificate; for a refused one the handshake never finishes.
    #[tokio::test]
    #[ignore = "run only as a child of the_driver_also_trusts_the_os_certificate_store"]
    async fn the_driver_reaches_a_server_whose_root_is_only_in_ssl_cert_file() {
        use tokio::io::AsyncReadExt;
        if std::env::var_os(OS_STORE_CHILD).is_none() {
            return;
        }
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let (decrypted_tx, mut decrypted) = tokio::sync::mpsc::unbounded_channel();
        tokio::spawn(async move {
            let acceptor =
                tokio_rustls::TlsAcceptor::from(std::sync::Arc::new(crate::oidc::mock_idp::tls_server_config()));
            while let Ok((tcp, _)) = listener.accept().await {
                if let Ok(mut tls) = acceptor.accept(tcp).await {
                    if let Ok(byte) = tls.read_u8().await {
                        let _ = decrypted_tx.send(byte);
                    }
                }
            }
        });
        let (port, _asked) = socks5_proxy(Some(addr)).await;
        let uri = format!(
            "mongodb://host.docker.internal:27017/?tls=true&directConnection=true&proxyHost=127.0.0.1&proxyPort={port}"
        );
        let error = run_connection_test(&uri, None, &|_| {}).await.expect_err("the server is not MongoDB");
        assert!(decrypted.try_recv().is_ok(), "the driver refused the certificate: {error}");
    }

    /// An encrypted client key needs its passphrase. The driver only accepts
    /// the option with its `cert-key-password` feature; without it every
    /// connection that set one failed to parse.
    #[tokio::test]
    async fn a_client_key_passphrase_parses_for_connect() {
        let uri = normalize_mongodb_uri_options(
            "mongodb://db:27017/?tls=true&tlsCertificateKeyFile=client.pem&sslPEMKeyPassword=kp",
        );
        let parsed = mongodb::options::ClientOptions::parse(&uri).await;
        assert!(parsed.is_ok(), "passphrase rejected: {:?}", parsed.err());
    }

    /// D6: the row must not appear for mechanisms whose authentication we
    /// never observe. The test reaches the ping phase — the only place an
    /// Authenticate row could come from — so its absence means something.
    #[tokio::test]
    async fn a_non_oidc_test_that_reaches_the_ping_never_emits_an_authenticate_phase() {
        let port = silent_server().await;
        let uri = format!("mongodb://user:pw@127.0.0.1:{port}/?authMechanism=SCRAM-SHA-256&authSource=admin");
        let sessions = crate::oidc_login::OidcSessions::default();
        let (log, emit) = phase_recorder();

        let result = run_connection_test_with_oidc(
            &sessions,
            &uri,
            None,
            crate::oidc_login::HumanLogin::unattended(),
            &emit,
        )
        .await;

        let log = log.lock().unwrap().clone();
        assert!(result.is_err(), "nothing answers, so the ping must fail");
        assert!(
            log.contains(&(TestPhase::Ping, "start".to_string())),
            "the test must reach the ping for this to prove anything: {log:?}"
        );
        assert!(
            log.iter().all(|(phase, _)| *phase != TestPhase::Authenticate),
            "SCRAM must not grow an Authenticate row: {log:?}"
        );
    }

    fn completed_login() -> crate::oidc_login::LoginReport {
        let mut report = crate::oidc_login::LoginReport::default();
        report.record(&crate::oidc::OidcPhase::WaitingForBrowser);
        report.record(&crate::oidc::OidcPhase::Completed(crate::oidc::Presented::AccessToken));
        report
    }

    fn command_error(code: i32, code_name: &str) -> mongodb::error::Error {
        let error: mongodb::error::CommandError = serde_json::from_value(serde_json::json!({
            "code": code,
            "codeName": code_name,
            "errmsg": "from the server",
        }))
        .unwrap();
        mongodb::error::Error::from(mongodb::error::ErrorKind::Command(error))
    }

    /// The login marked Authenticate ok the moment the IdP returned a token;
    /// MongoDB then refused it. The row must turn red with `tokenRejected`,
    /// and Ping — which never got to run — must not be blamed.
    #[test]
    fn mongodb_rejecting_the_logins_token_fails_the_authenticate_row() {
        let (log, emit) = phase_recorder();

        let error = report_failed_ping(&completed_login(), &command_error(18, "AuthenticationFailed"), &emit);

        assert_eq!(error, "auth.oidc.errors.tokenRejected");
        assert_eq!(*log.lock().unwrap(), vec![(TestPhase::Authenticate, "fail".to_string())]);
    }

    /// An access token of a type MongoDB refuses, then rejected: the
    /// Authenticate row turns red with the hint to use the ID token.
    #[test]
    fn mongodb_rejecting_an_access_token_of_a_refused_type_fails_the_authenticate_row_with_the_hint() {
        let (log, emit) = phase_recorder();
        let mut report = crate::oidc_login::LoginReport::default();
        report.record(&crate::oidc::OidcPhase::WaitingForBrowser);
        report.record(&crate::oidc::OidcPhase::Completed(crate::oidc::Presented::AccessTokenOfRefusedType));

        let error = report_failed_ping(&report, &command_error(18, "AuthenticationFailed"), &emit);

        assert_eq!(error, "auth.oidc.errors.accessTokenTypeRejected");
        assert_eq!(*log.lock().unwrap(), vec![(TestPhase::Authenticate, "fail".to_string())]);
    }

    /// A ping that fails after a good login for any other reason is still
    /// Ping's failure.
    #[test]
    fn a_non_authentication_failure_after_the_login_fails_the_ping_row() {
        let (log, emit) = phase_recorder();

        let error = report_failed_ping(&completed_login(), &command_error(2, "BadValue"), &emit);

        assert_eq!(error, "auth.oidc.errors.loginOkPingFailed");
        assert_eq!(*log.lock().unwrap(), vec![(TestPhase::Ping, "fail".to_string())]);
    }

    /// The login entry exists only while the test call is in flight, and a
    /// failing test removes it. No login ever reached the browser here, so no
    /// Authenticate row is claimed either.
    #[tokio::test]
    async fn an_oidc_test_registers_its_login_while_in_flight_and_removes_it_when_it_fails() {
        let port = silent_server().await;
        let uri = format!("mongodb://127.0.0.1:{port}/?authMechanism=MONGODB-OIDC&authSource=$external");
        let sessions = crate::oidc_login::OidcSessions::default();
        let (log, emit) = phase_recorder();
        let login = crate::oidc_login::HumanLogin {
            login_id: Some("test-login".to_string()),
            ..crate::oidc_login::HumanLogin::unattended()
        };

        let call = run_connection_test_with_oidc(&sessions, &uri, None, login, &emit);
        let watch = async {
            for _ in 0..400 {
                if sessions.lock().unwrap().contains_key("test-login") {
                    return true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            false
        };
        let (result, registered) = tokio::join!(call, watch);

        assert!(registered, "the login must be registered under the caller's id while the test runs");
        assert!(result.is_err(), "nothing answers, so the test must fail");
        assert!(sessions.lock().unwrap().is_empty(), "a failed test must leave no login behind");
        let log = log.lock().unwrap().clone();
        assert!(
            log.iter().all(|(phase, _)| *phase != TestPhase::Authenticate),
            "no login was observed, so no Authenticate row may be claimed: {log:?}"
        );
    }

    /// Through a tunnel the driver only ever sees `127.0.0.1`, so the real
    /// host is checked before the tunnel opens, and the refusal is
    /// Authenticate's. The SSH port is closed: had the tunnel been tried,
    /// Connect would have failed with an SSH error instead.
    #[tokio::test]
    async fn an_oidc_test_over_ssh_refuses_a_real_host_outside_the_allowed_list_before_tunnelling() {
        use crate::oidc_login::test_support::{closed_port, ssh_to};
        let ssh = ssh_to(closed_port());
        let config = OidcProfileConfig { allowed_hosts: vec!["*.corp.example".into()], ..Default::default() };
        let login = crate::oidc_login::HumanLogin { config: Some(&config), ..crate::oidc_login::HumanLogin::unattended() };
        let sessions = crate::oidc_login::OidcSessions::default();
        let (log, emit) = phase_recorder();
        let uri = "mongodb://db.internal:27017/?authMechanism=MONGODB-OIDC&authSource=$external";

        let result = run_connection_test_with_oidc(&sessions, uri, Some(&ssh), login, &emit).await;

        assert_eq!(result, Err("auth.oidc.errors.hostNotAllowed".to_string()));
        let log = log.lock().unwrap().clone();
        assert!(log.contains(&(TestPhase::Authenticate, "fail".to_string())), "{log:?}");
        assert!(
            !log.iter().any(|(phase, _)| *phase == TestPhase::Connect),
            "the tunnel must never be started: {log:?}"
        );
    }

    /// An allowed real host gets past the check and on to the tunnel, which
    /// is what fails here. A custom list without `127.0.0.1` is fine.
    #[tokio::test]
    async fn an_oidc_test_over_ssh_whose_real_host_is_allowed_goes_on_to_the_tunnel() {
        use crate::oidc_login::test_support::{closed_port, ssh_to};
        let ssh_port = closed_port();
        let ssh = ssh_to(ssh_port);
        let config = OidcProfileConfig { allowed_hosts: vec!["db.internal".into()], ..Default::default() };
        let login = crate::oidc_login::HumanLogin { config: Some(&config), ..crate::oidc_login::HumanLogin::unattended() };
        let sessions = crate::oidc_login::OidcSessions::default();
        let (log, emit) = phase_recorder();
        let uri = "mongodb://db.internal:27017/?authMechanism=MONGODB-OIDC&authSource=$external";

        let result = run_connection_test_with_oidc(&sessions, uri, Some(&ssh), login, &emit).await;

        let error = result.expect_err("nothing listens on the SSH port");
        assert!(error.starts_with(&format!("SSH connection to 127.0.0.1:{ssh_port} failed")), "got {error}");
        let log = log.lock().unwrap().clone();
        assert!(log.contains(&(TestPhase::Connect, "fail".to_string())), "{log:?}");
        assert!(!log.iter().any(|(phase, _)| *phase == TestPhase::Authenticate), "{log:?}");
    }
}
