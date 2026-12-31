//! Signing in to an MQLens Server the way 1.5 does: beside today's app, and
//! without writing to the files both share.
use mqlens_core::oidc::{BrowserOpener, OidcError};
use mqlens_core::profiles::ConnectionMode;
use mqlens_core::server::fake::{Env, EMAIL, KEY, OIDC_EMAIL, PASSWORD};
use mqlens_core::server::signed_in::{providers, SignedIn};
use mqlens_core::server::{accounts, session::AccountSession};
use std::sync::Arc;

#[tokio::test]
async fn a_password_shows_the_shared_connections() {
    let env = Env::new().await;
    // Today's app is signed in to the same account.
    AccountSession::sign_in(&env.account, PASSWORD, env.store()).await.unwrap();
    accounts::update(&env.path, &KEY, |all| {
        all[0].connection_modes.insert("c1".into(), ConnectionMode::ReadOnly);
        Ok(())
    })
    .unwrap();
    let (before, account) = (std::fs::read(&env.path).unwrap(), env.stored_account());

    let wrong = SignedIn::with_password(&account, "guess").await.err().unwrap();
    assert!(!wrong.contains("guess"), "{wrong}");
    let signed_in = SignedIn::with_password(&account, PASSWORD).await.unwrap();
    assert_eq!(signed_in.email(), EMAIL);
    let shared = signed_in.connections().await.unwrap();
    assert_eq!(shared.len(), 1);
    assert_eq!((shared[0].id.as_str(), shared[0].name.as_str()), ("c1", "Orders"));
    assert_eq!((shared[0].kind.as_str(), shared[0].mode), ("Replica set", ConnectionMode::ReadOnly));
    assert_eq!(shared[0].allows, ["read", "write"]);

    // It goes on after the server forgets the access token.
    env.fake.revoke_access_tokens();
    signed_in.connections().await.unwrap();
    assert_eq!(std::fs::read(&env.path).unwrap(), before);
    assert_eq!(env.fake.with(|fake| fake.live_families()), 2);
    // Signing out ends only this one.
    assert!(signed_in.sign_out().await.unwrap());
    assert!(signed_in.connections().await.is_err());
    assert_eq!(env.fake.with(|fake| fake.live_families()), 1);
    assert_eq!(std::fs::read(&env.path).unwrap(), before);
}

#[tokio::test]
async fn the_browser_signs_in_too() {
    let env = Env::oidc().await;
    env.fake.with(|fake| fake.oidc_state = Some("issued".into()));
    assert!(!providers(&env.account).await.unwrap().is_empty());

    let fake = env.fake.clone();
    let browser: BrowserOpener = Arc::new(move |_: &str| {
        let back = fake.with(|fake| fake.oidc_starts.last().unwrap().redirect_uri.clone());
        tokio::spawn(async move { reqwest::get(format!("{back}?code=idp-code&state=issued")).await });
        Ok(())
    });
    let signed_in = SignedIn::with_browser(&env.account, "okta-id", &browser).await.unwrap();
    assert_eq!(signed_in.email(), OIDC_EMAIL);
    assert_eq!(signed_in.connections().await.unwrap().len(), 1);
    assert_eq!(env.stored_token(), None);

    let closed: BrowserOpener = Arc::new(|_: &str| Err(OidcError::BrowserLaunchFailed));
    let error = SignedIn::with_browser(&env.account, "okta-id", &closed).await.err().unwrap();
    assert!(error.contains(' ') && !error.contains("auth.oidc"), "{error}");
}
