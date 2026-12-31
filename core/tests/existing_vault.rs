//! A config folder written by MQLens 0.23.1 must open here unchanged. The
//! fixture was made with the shipping app's own code, before that code moved
//! into this crate; do not regenerate it with this crate.

use mqlens_core::profiles::{ConnectionMode, VaultStatus};
use mqlens_core::store::ConfigFolder;
use std::path::{Path, PathBuf};

fn fixture() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/config-0.23.1")
}

/// Every file with its bytes, to prove a folder was only read.
fn contents(dir: &Path) -> Vec<(String, Vec<u8>)> {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .map(|e| e.unwrap().path())
        .map(|p| (p.file_name().unwrap().to_string_lossy().into_owned(), std::fs::read(&p).unwrap()))
        .collect();
    files.sort();
    files
}

#[test]
fn the_existing_password_opens_the_existing_connections() {
    let vault = ConfigFolder::new(fixture()).unlock("fixture-password").expect("unlock");
    let profiles = vault.profiles().expect("profiles");
    let names: Vec<_> = profiles.iter().map(|p| p.name.as_str()).collect();
    // It never saved any settings.
    assert_eq!(vault.settings().unwrap().ai_provider, "anthropic");
    assert_eq!(names, ["Local demo", "Orders, production", "Behind a tunnel", "Company sign-in"]);
    assert_eq!(profiles[1].connection_mode, ConnectionMode::ReadOnly);
    assert!(profiles[1].mcp_enabled);
    assert_eq!(profiles[2].ssh.as_ref().unwrap().host, "bastion.example.net");
    assert!(profiles[3].oidc.as_ref().unwrap().remember_login);
}

#[test]
fn a_wrong_password_is_refused() {
    let error = ConfigFolder::new(fixture()).unlock("not it").err().expect("refused");
    assert_eq!(error, "incorrect master password");
}

#[test]
fn reading_leaves_every_file_as_it_was() {
    let dir = tempfile::tempdir().unwrap();
    for (name, bytes) in contents(&fixture()) {
        std::fs::write(dir.path().join(name), bytes).unwrap();
    }
    let before = contents(dir.path());
    let folder = ConfigFolder::new(dir.path());
    folder.status().unwrap();
    folder.unlock("fixture-password").unwrap().profiles().unwrap();
    assert_eq!(contents(dir.path()), before);
}

#[test]
fn a_folder_with_a_vault_is_locked_and_one_without_is_uninitialized() {
    assert_eq!(ConfigFolder::new(fixture()).status().unwrap(), VaultStatus::Locked);
    let missing = tempfile::tempdir().unwrap().path().join("never-made");
    assert_eq!(ConfigFolder::new(&missing).status().unwrap(), VaultStatus::Uninitialized);
    assert!(!missing.exists(), "asking must not create the folder");
}

#[test]
fn a_vault_with_no_saved_connections_opens_empty() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture().join("vault.json"), dir.path().join("vault.json")).unwrap();
    let vault = ConfigFolder::new(dir.path()).unlock("fixture-password").unwrap();
    assert!(vault.profiles().unwrap().is_empty());
}

#[test]
fn the_folder_is_the_one_the_shipping_app_uses_unless_another_is_named() {
    let installed = ConfigFolder::choose(None).expect("a home folder");
    // Tauri's app_config_dir: the config folder plus tauri.conf.json's identifier.
    let conf = include_str!("../../src-tauri/tauri.conf.json");
    let conf: serde_json::Value = serde_json::from_str(conf).unwrap();
    assert_eq!(installed.path().file_name().unwrap().to_str(), conf["identifier"].as_str());

    assert_eq!(ConfigFolder::choose(Some("elsewhere".into())).unwrap().path(), Path::new("elsewhere"));
}

#[tokio::test]
async fn server_accounts_come_without_the_other_app_s_session() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::copy(fixture().join("vault.json"), dir.path().join("vault.json")).unwrap();
    let folder = ConfigFolder::new(dir.path());
    let vault = folder.unlock("fixture-password").unwrap();
    assert_eq!(vault.server_accounts().unwrap().len(), 0);

    let meta = mqlens_core::profiles::read_vault_meta(&dir.path().join("vault.json")).unwrap().unwrap();
    let key = mqlens_core::profiles::unlock_key(&meta, "fixture-password").unwrap();
    let account = serde_json::json!([{
        "id": "a", "name": "Acme", "url": "https://mqlens.example.com", "tenant": "acme",
        "email": "ops@acme.test", "refreshToken": "theirs",
    }]);
    let sealed = mqlens_core::vault::encrypt(&key, account.to_string().as_bytes()).unwrap();
    std::fs::write(dir.path().join("server_accounts.json.enc"), sealed).unwrap();
    let accounts = vault.server_accounts().unwrap();
    assert_eq!((accounts[0].name.as_str(), &accounts[0].refresh_token), ("Acme", &None));
}
