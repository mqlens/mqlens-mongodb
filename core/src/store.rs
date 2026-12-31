//! Opening the folder MQLens keeps its files in.
//!
//! Read-only for now: until 1.5 replaces the shipping app, both can be installed
//! at once, and only the shipping app may write to this folder.

use crate::profiles::{self, ConnectionProfile, VaultStatus};
use crate::server::accounts::{self, ServerAccount};
use crate::settings::{self, AppSettings};
use std::path::{Path, PathBuf};

/// `identifier` in `src-tauri/tauri.conf.json`. Tauri names the folder after it,
/// so 1.5 finds an existing user's files by keeping it.
const APP_IDENTIFIER: &str = "com.mqlens.app";

pub struct ConfigFolder {
    dir: PathBuf,
}

impl ConfigFolder {
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// `named`, or else the folder the shipping app uses.
    pub fn choose(named: Option<PathBuf>) -> Result<Self, String> {
        match named {
            Some(dir) => Ok(Self::new(dir)),
            None => dirs::config_dir()
                .map(|base| Self::new(base.join(APP_IDENTIFIER)))
                .ok_or_else(|| "this computer reports no folder for app settings".to_string()),
        }
    }

    pub fn path(&self) -> &Path {
        &self.dir
    }

    /// Whether there is a vault to unlock. Never answers `Unlocked`: that is a
    /// property of a running app, not of a folder.
    pub fn status(&self) -> Result<VaultStatus, String> {
        Ok(match profiles::read_vault_meta(&self.meta_path())? {
            Some(_) => VaultStatus::Locked,
            None => VaultStatus::Uninitialized,
        })
    }

    /// Slow on purpose (the key derivation), so call it off the UI thread.
    pub fn unlock(&self, password: &str) -> Result<UnlockedVault, String> {
        let meta = profiles::read_vault_meta(&self.meta_path())?
            .ok_or_else(|| "vault is not initialized".to_string())?;
        let key = profiles::unlock_key(&meta, password)?;
        Ok(UnlockedVault { dir: self.dir.clone(), key })
    }

    fn meta_path(&self) -> PathBuf {
        self.dir.join("vault.json")
    }
}

/// No `Debug`: this holds the vault key.
pub struct UnlockedVault {
    dir: PathBuf,
    key: [u8; 32],
}

impl UnlockedVault {
    pub fn profiles(&self) -> Result<Vec<ConnectionProfile>, String> {
        profiles::load_profiles_encrypted(&self.dir.join("connections.json.enc"), &self.key)
    }

    /// The MQLens Servers added in today's app, without its sessions.
    pub fn server_accounts(&self) -> Result<Vec<ServerAccount>, String> {
        let mut all = accounts::load(&self.dir.join(accounts::ACCOUNTS_FILE_NAME), &self.key)?;
        all.iter_mut().for_each(|account| account.refresh_token = None);
        Ok(all)
    }

    /// They hold keys, so never show or log them whole.
    pub fn settings(&self) -> Result<AppSettings, String> {
        settings::load_settings_encrypted(&self.dir.join("settings.json.enc"), &self.key)
    }
}
