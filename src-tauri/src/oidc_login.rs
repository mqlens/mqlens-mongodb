//! The app side of human MONGODB-OIDC login (#430). The login itself is shared
//! with the 1.5 app and lives in `core/`.

pub use mqlens_core::oidc_login::*;

use crate::oidc::{BrowserOpener, OidcError};
use crate::state::AppState;
use std::sync::Arc;

/// Cancel a login in flight; see `cancel_login`.
pub fn cancel_oidc_login_impl(state: &AppState, login_id: &str) -> Result<(), String> {
    cancel_login(&state.oidc_sessions, login_id)
}

/// Send the browser back to a login in flight; see `reopen_login`.
pub fn reopen_oidc_login_impl(state: &AppState, login_id: &str, open: &BrowserOpener) -> Result<(), String> {
    reopen_login(&state.oidc_sessions, login_id, open)
}

/// The opener for user-initiated connects and tests: the system browser.
pub fn system_browser_opener() -> BrowserOpener {
    Arc::new(|url: &str| {
        tauri_plugin_opener::open_url(url, None::<&str>).map_err(|_| OidcError::BrowserLaunchFailed)
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::connections::OidcProfileConfig;
    use crate::oidc::OidcSession;
    use std::sync::Mutex as StdMutex;

    fn quiet_session() -> Arc<OidcSession> {
        OidcSession::new(Arc::new(|_| {}))
    }

    fn recording_opener() -> (BrowserOpener, Arc<StdMutex<Vec<String>>>) {
        let opened = Arc::new(StdMutex::new(Vec::new()));
        let recorder = opened.clone();
        let opener: BrowserOpener = Arc::new(move |url: &str| {
            recorder.lock().unwrap().push(url.to_string());
            Ok(())
        });
        (opener, opened)
    }

    fn live_ids(sessions: &OidcSessions) -> Vec<String> {
        let mut ids: Vec<String> = sessions.lock().unwrap().keys().cloned().collect();
        ids.sort();
        ids
    }

    /// The dialog can close after the flow already finished and its entry is
    /// gone; that race must not surface as an error.
    #[test]
    fn cancelling_an_unknown_login_is_not_an_error() {
        let state = AppState::new();
        assert!(cancel_oidc_login_impl(&state, "no-such-id").is_ok());
    }

    #[test]
    fn cancelling_a_live_login_cancels_that_session_and_no_other() {
        let state = AppState::new();
        let target = quiet_session();
        let bystander = quiet_session();
        let _a = register_login(&state.oidc_sessions, Some("login-a".into()), target.clone()).unwrap();
        let _b = register_login(&state.oidc_sessions, Some("login-b".into()), bystander.clone()).unwrap();

        cancel_oidc_login_impl(&state, "login-a").unwrap();

        assert!(target.is_cancelled(), "the named login must be cancelled");
        assert!(!bystander.is_cancelled(), "another login in flight must be left alone");
    }

    /// Rebuilding the request would rotate `state` and strand the login the
    /// listener is waiting for, so reopening must reuse the stored URL.
    #[test]
    fn reopening_a_login_sends_the_browser_back_to_the_url_it_already_has() {
        let state = AppState::new();
        let session = quiet_session();
        let url = "https://idp.example/authorize?client_id=mqlens&state=s1&code_challenge=c1";
        session.set_authorization_url(url.to_string());
        let _reg = register_login(&state.oidc_sessions, Some("login-1".into()), session).unwrap();
        let (opener, opened) = recording_opener();

        reopen_oidc_login_impl(&state, "login-1", &opener).unwrap();
        reopen_oidc_login_impl(&state, "login-1", &opener).unwrap();

        assert_eq!(*opened.lock().unwrap(), vec![url.to_string(), url.to_string()]);
    }

    /// Same race as cancel: the login finished between the button painting
    /// and the click. There is nothing to reopen and nothing to report.
    #[test]
    fn reopening_an_unknown_login_opens_nothing_and_is_not_an_error() {
        let state = AppState::new();
        let (opener, opened) = recording_opener();

        assert!(reopen_oidc_login_impl(&state, "no-such-id", &opener).is_ok());
        assert!(opened.lock().unwrap().is_empty());
    }

    /// Before the flow reaches the browser step (discovery still running)
    /// there is no URL yet, and the flow is about to open the browser itself.
    #[test]
    fn reopening_before_the_flow_has_a_url_opens_nothing_and_is_not_an_error() {
        let state = AppState::new();
        let _reg = register_login(&state.oidc_sessions, Some("login-1".into()), quiet_session()).unwrap();
        let (opener, opened) = recording_opener();

        assert!(reopen_oidc_login_impl(&state, "login-1", &opener).is_ok());
        assert!(opened.lock().unwrap().is_empty());
    }

    #[test]
    fn a_browser_that_will_not_reopen_reports_the_launch_failure_key() {
        let state = AppState::new();
        let session = quiet_session();
        session.set_authorization_url("https://idp.example/authorize?state=s1".to_string());
        let _reg = register_login(&state.oidc_sessions, Some("login-1".into()), session).unwrap();
        let failing: BrowserOpener = Arc::new(|_url: &str| Err(OidcError::BrowserLaunchFailed));

        let error = reopen_oidc_login_impl(&state, "login-1", &failing).unwrap_err();

        assert_eq!(error, OidcError::BrowserLaunchFailed.locale_key());
    }

    /// A cancel that races the login's end must leave no flag behind. Either
    /// order is fine alone: a cancel first is cleared by the entry's drop,
    /// and a cancel after finds no entry. A cancel that looked the session
    /// up before the drop but set the flag after it would leave it set,
    /// failing every later re-login of the kept client as `Cancelled`.
    ///
    /// No seam can force that interleaving, so this races the two many times.
    /// Both sides spin on a shared round counter, so each round they start
    /// within a few instructions of each other. A regression is caught with
    /// high probability, not certainty. A pass never depends on timing,
    /// since with the lock held across the cancel no interleaving leaves the
    /// flag set.
    #[test]
    fn a_cancel_racing_the_end_of_its_login_never_leaves_the_flag_set() {
        use std::sync::atomic::{AtomicUsize, Ordering};
        const ROUNDS: usize = 1_000_000;
        let state = AppState::new();
        let started = AtomicUsize::new(0);
        let finished = AtomicUsize::new(0);
        let mut stale = 0;
        // Spins, but yields to the scheduler every 128 spins, so an
        // oversubscribed parallel test run cannot stall the two threads on
        // each other. Waits are usually far shorter than that.
        let wait_for = |counter: &AtomicUsize, round: usize| {
            let mut spins: u32 = 0;
            while counter.load(Ordering::Acquire) != round {
                spins = spins.wrapping_add(1);
                if spins % 128 == 0 {
                    std::thread::yield_now();
                } else {
                    std::hint::spin_loop();
                }
            }
        };
        std::thread::scope(|s| {
            s.spawn(|| {
                for round in 1..=ROUNDS {
                    wait_for(&started, round);
                    cancel_oidc_login_impl(&state, "racing").unwrap();
                    finished.store(round, Ordering::Release);
                }
            });
            for round in 1..=ROUNDS {
                let session = quiet_session();
                let registration =
                    register_login(&state.oidc_sessions, Some("racing".into()), session.clone()).unwrap();
                started.store(round, Ordering::Release);
                // A delay that sweeps across rounds, so some drops land
                // between the cancel's lookup and its store.
                for _ in 0..round % 256 {
                    std::hint::spin_loop();
                }
                drop(registration);
                wait_for(&finished, round);
                if session.is_cancelled() {
                    stale += 1;
                }
            }
        });
        assert_eq!(stale, 0, "a cancel landed after its login's entry was dropped, in {stale} of {ROUNDS} rounds");
    }

    use super::test_support::silent_server;

    /// Connect has no phase channel, so the only way the UI can cancel its
    /// login is by the id it minted before invoking. The entry must exist
    /// under that id while the call runs, and be gone once it fails.
    #[tokio::test]
    async fn an_oidc_connect_registers_its_login_while_in_flight_and_removes_it_when_it_fails() {
        let state = AppState::new();
        let port = silent_server().await;
        let uri = format!(
            "mongodb://127.0.0.1:{port}/?authMechanism=MONGODB-OIDC&authSource=$external&serverSelectionTimeoutMS=1500"
        );

        let call = crate::connect_db_with_oidc_impl(
            &state,
            &uri,
            None,
            None,
            Some("connect-login".into()),
            no_browser_opener(),
        );
        let watch = async {
            for _ in 0..200 {
                if state.oidc_sessions.lock().unwrap().contains_key("connect-login") {
                    return true;
                }
                tokio::time::sleep(std::time::Duration::from_millis(25)).await;
            }
            false
        };
        let (result, registered) = tokio::join!(call, watch);

        assert!(registered, "the login must be registered under the caller's id while connect runs");
        assert!(result.is_err(), "nothing answers, so the connect must fail");
        assert!(live_ids(&state.oidc_sessions).is_empty(), "a failed connect must leave no login behind");
        assert!(state.connections.lock().unwrap().is_empty());
    }

    /// The UI can cancel the moment it has invoked, and the SSH tunnel and
    /// `ClientOptions::parse` (SRV and TXT lookups) can take a while before
    /// the driver ever calls back. The login must already be registered
    /// through that window, so a cancel sent then reaches the session the
    /// callback will use instead of finding no entry and being dropped.
    #[tokio::test]
    async fn an_oidc_connect_is_cancellable_while_its_ssh_tunnel_is_still_opening() {
        let state = AppState::new();
        // An SSH server that never sends its banner: the tunnel stays opening.
        let ssh_port = silent_server().await;
        let ssh = crate::ssh_tunnel::SshConfig {
            enabled: true,
            host: "127.0.0.1".into(),
            port: ssh_port,
            user: "u".into(),
            auth: crate::ssh_tunnel::SshAuth::Password { password: "p".into() },
        };
        let uri = "mongodb://db.internal:27017/?authMechanism=MONGODB-OIDC&authSource=$external";
        // The real host is allowed, so the tunnel is actually attempted.
        let config = OidcProfileConfig { allowed_hosts: vec!["db.internal".into()], ..Default::default() };
        let login = HumanLogin {
            config: Some(&config),
            login_id: Some("tunnel-login".into()),
            ..HumanLogin::unattended()
        };

        let call = crate::connect_db_with_login(&state, uri, Some(&ssh), login);
        // Cancels from inside the race, while the connect call is still
        // alive: once it is dropped its registration goes with it.
        let cancel_while_opening = async {
            for _ in 0..200 {
                let live = state.oidc_sessions.lock().unwrap().get("tunnel-login").cloned();
                if let Some(session) = live {
                    cancel_oidc_login_impl(&state, "tunnel-login").unwrap();
                    return Some(session.is_cancelled());
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            None
        };
        let cancelled = tokio::select! {
            result = call => panic!("premise: the tunnel to a silent SSH server must still be opening, got {result:?}"),
            cancelled = cancel_while_opening => cancelled.expect("the login must be registered before the tunnel opens"),
        };

        assert!(cancelled, "the cancel must reach the session the callback will use");
    }

    /// The connection test's twin of the case above (PR #433 review): closing
    /// the editor cancels by the test's login id while the tunnel, a DNS
    /// lookup or the URI parse is still pending, and that cancel must reach
    /// the session instead of finding no entry and letting the test go on to
    /// open a browser.
    #[tokio::test]
    async fn an_oidc_connection_test_is_cancellable_while_its_ssh_tunnel_is_still_opening() {
        let state = AppState::new();
        let ssh_port = silent_server().await;
        let ssh = crate::ssh_tunnel::SshConfig {
            enabled: true,
            host: "127.0.0.1".into(),
            port: ssh_port,
            user: "u".into(),
            auth: crate::ssh_tunnel::SshAuth::Password { password: "p".into() },
        };
        let uri = "mongodb://db.internal:27017/?authMechanism=MONGODB-OIDC&authSource=$external";
        let config = OidcProfileConfig { allowed_hosts: vec!["db.internal".into()], ..Default::default() };
        let login = HumanLogin {
            config: Some(&config),
            login_id: Some("test-tunnel-login".into()),
            ..HumanLogin::unattended()
        };
        let emit = |_: crate::connections::PhaseUpdate| {};

        let call =
            crate::connections::run_connection_test_with_oidc(&state.oidc_sessions, uri, Some(&ssh), login, &emit);
        let cancel_while_opening = async {
            for _ in 0..200 {
                let live = state.oidc_sessions.lock().unwrap().get("test-tunnel-login").cloned();
                if let Some(session) = live {
                    cancel_oidc_login_impl(&state, "test-tunnel-login").unwrap();
                    return Some(session.is_cancelled());
                }
                tokio::time::sleep(std::time::Duration::from_millis(10)).await;
            }
            None
        };
        let cancelled = tokio::select! {
            result = call => panic!("premise: the tunnel to a silent SSH server must still be opening, got {result:?}"),
            cancelled = cancel_while_opening => cancelled.expect("the login must be registered before the tunnel opens"),
        };

        assert!(cancelled, "the cancel must reach the session the callback will use");
    }

    const SHELL_OIDC_URI: &str = "mongodb://db.internal:27017/?authMechanism=MONGODB-OIDC&authSource=$external";

    /// mongosh runs its own login from the URI alone, which cannot carry the
    /// profile's OIDC settings. On a connection whose login sends the ID
    /// token, mongosh must be told to send its own ID token too, or MongoDB
    /// refuses the shell's login exactly as it refused the access token.
    #[test]
    fn mongosh_on_a_connection_that_sends_the_id_token_is_told_to_do_the_same() {
        let state = AppState::new();
        state.conn_oidc_id_token.lock().unwrap().insert("conn-1".to_string());

        let args = crate::mongosh_uri_args(&state, "conn-1", SHELL_OIDC_URI).unwrap();

        let uri = crate::connections::normalize_mongodb_uri_options(SHELL_OIDC_URI);
        assert_eq!(args, vec!["--quiet".to_string(), "--oidcIdTokenAsAccessToken".to_string(), uri]);
    }

    #[test]
    fn mongosh_on_any_other_connection_gets_only_the_uri() {
        let state = AppState::new();

        let args = crate::mongosh_uri_args(&state, "conn-1", SHELL_OIDC_URI).unwrap();

        let uri = crate::connections::normalize_mongodb_uri_options(SHELL_OIDC_URI);
        assert_eq!(args, vec!["--quiet".to_string(), uri]);
    }

    #[tokio::test]
    async fn disconnecting_forgets_that_a_connection_sends_the_id_token() {
        let state = AppState::new();
        state.conn_oidc_id_token.lock().unwrap().insert("conn-1".to_string());

        crate::disconnect_db_impl(&state, "conn-1").await.unwrap();

        assert!(!state.conn_oidc_id_token.lock().unwrap().contains("conn-1"));
    }

    use super::test_support::{closed_port, ssh_to};

    const HOST_NOT_ALLOWED: &str = "auth.oidc.errors.hostNotAllowed";

    /// Through a tunnel the driver only ever sees `127.0.0.1`, so the real
    /// host must be checked before the tunnel opens. The SSH port is closed:
    /// had the tunnel been tried, this would be an SSH connection error.
    #[tokio::test]
    async fn an_oidc_connect_over_ssh_refuses_a_real_host_outside_the_allowed_list_before_tunnelling() {
        let state = AppState::new();
        let ssh = ssh_to(closed_port());
        let config = OidcProfileConfig { allowed_hosts: vec!["*.corp.example".into()], ..Default::default() };
        let (open, opened) = recording_opener();
        let login = HumanLogin { config: Some(&config), open, ..HumanLogin::unattended() };
        let uri = "mongodb://db.internal:27017/?authMechanism=MONGODB-OIDC&authSource=$external";

        let result = crate::connect_db_with_login(&state, uri, Some(&ssh), login).await;

        assert_eq!(result, Err(HOST_NOT_ALLOWED.to_string()));
        assert!(opened.lock().unwrap().is_empty(), "no browser may open");
        assert!(live_ids(&state.oidc_sessions).is_empty());
    }

    /// With no custom list, the effective list is the driver's defaults, and
    /// a tunnelled connection no longer slips through on `127.0.0.1`.
    #[tokio::test]
    async fn an_oidc_connect_over_ssh_checks_the_real_host_against_the_driver_defaults() {
        let state = AppState::new();
        let ssh = ssh_to(closed_port());
        let uri = "mongodb://db.internal:27017/?authMechanism=MONGODB-OIDC&authSource=$external";

        let result = crate::connect_db_with_login(&state, uri, Some(&ssh), HumanLogin::unattended()).await;

        assert_eq!(result, Err(HOST_NOT_ALLOWED.to_string()));
    }

    /// An allowed real host gets past the check and on to the tunnel, which
    /// is what fails here. A custom list without `127.0.0.1` is fine.
    #[tokio::test]
    async fn an_oidc_connect_over_ssh_whose_real_host_is_allowed_goes_on_to_the_tunnel() {
        let state = AppState::new();
        let ssh_port = closed_port();
        let ssh = ssh_to(ssh_port);
        let config = OidcProfileConfig { allowed_hosts: vec!["*.internal".into()], ..Default::default() };
        let login = HumanLogin { config: Some(&config), ..HumanLogin::unattended() };
        let uri = "mongodb://db.internal:27017/?authMechanism=MONGODB-OIDC&authSource=$external";

        let result = crate::connect_db_with_login(&state, uri, Some(&ssh), login).await;

        let error = result.expect_err("nothing listens on the SSH port");
        assert!(
            error.starts_with(&format!("SSH connection to 127.0.0.1:{ssh_port} failed")),
            "the tunnel must have been tried, got {error}"
        );
    }

    /// Allowed hosts are OIDC's alone; other mechanisms tunnel as before.
    #[tokio::test]
    async fn a_non_oidc_connect_over_ssh_is_not_checked_against_allowed_hosts() {
        let state = AppState::new();
        let ssh_port = closed_port();
        let ssh = ssh_to(ssh_port);
        let uri = "mongodb://u:pw@db.internal:27017/?authMechanism=SCRAM-SHA-256&authSource=admin";

        let result = crate::connect_db_with_login(&state, uri, Some(&ssh), HumanLogin::unattended()).await;

        let error = result.expect_err("nothing listens on the SSH port");
        assert!(error.starts_with("SSH connection to"), "got {error}");
    }
}
