//! Saved connections and the vault that encrypts them, exactly as they are on
//! disk. Both desktop apps read and write these files, so a change here has to
//! keep every file an older MQLens wrote readable, and the other way round.

use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::fs;
use std::path::Path;

/// Per-connection production safeguard (#188): `Normal` allows every write,
/// `ReadOnly` blocks all writes at the command layer, `ConfirmDestructive`
/// requires an explicit typed-name confirmation for destructive ops (drop,
/// delete_many, update_many, rename). `#[default] Normal` + `serde(default)`
/// on the field below is the same additive pattern as `mcp_enabled` — old
/// profiles/connections.json entries without the field read as `Normal`.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "snake_case")]
pub enum ConnectionMode {
    #[default]
    Normal,
    ReadOnly,
    ConfirmDestructive,
}

/// What every write is refused with on a `ReadOnly` connection.
pub const READ_ONLY_MSG: &str =
    "This connection is read-only (production safeguard). Change the connection mode in its settings to modify data.";

/// What a change to much at once is refused with on a `ConfirmDestructive`
/// connection, until it is confirmed.
pub const CONFIRM_MSG: &str =
    "This operation modifies production data on a safeguarded connection. Confirm by typing the collection name.";

/// OIDC settings that cannot live in the URI. `ALLOWED_HOSTS` is one:
/// `ClientOptions::parse` rejects it as a URI option, so it is applied to the
/// credential after parsing. A struct rather than a bare `Vec<String>` so
/// settings can be added without a migration.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
pub struct OidcProfileConfig {
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub allowed_hosts: Vec<String>,
    /// Hand MongoDB the IdP's ID token instead of its access token (T21) —
    /// for an IdP whose access tokens MongoDB refuses, such as cidaas's RFC
    /// 9068 `typ: "at+jwt"` ones. mongosh's `--oidcIdTokenAsAccessToken`.
    /// Old profiles without the key read as off, and off is never written,
    /// the same additive pattern as `allowed_hosts`.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub use_id_token: bool,
    /// Opt in to saving refresh tokens in the encrypted vault (#439).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub remember_login: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct ConnectionProfile {
    pub id: String,
    pub name: String,
    pub uri: String,
    // Optional color tag for quick visual identification in the sidebar (#34).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub color_tag: Option<String>,
    // Optional SSH tunnel config. `#[serde(default)]` keeps older 3-field
    // connections.json files readable.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ssh: Option<SshConfig>,
    /// Expose this profile to MCP agents (Settings → MCP / #98). Old files
    /// without the field deserialize as false — never opted in by surprise.
    #[serde(default)]
    pub mcp_enabled: bool,
    /// Read-only / confirm-destructive production safeguard (#188). Old
    /// profiles without the field deserialize as `ConnectionMode::Normal` —
    /// same additive pattern as `mcp_enabled`.
    #[serde(default)]
    pub connection_mode: ConnectionMode,
    /// Human OIDC settings (#430). Old profiles without the field read as
    /// `None` — the same additive pattern as `mcp_enabled`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub oidc: Option<OidcProfileConfig>,
}

fn default_ssh_port() -> u16 {
    22
}

/// SSH authentication method. Frontend-shaped, internally tagged:
///   {"type":"password","password":"..."}
///   {"type":"key","path":"...","passphrase":"..."}
///   {"type":"agent"}
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(tag = "type", rename_all = "lowercase")]
pub enum SshAuth {
    Password {
        password: String,
    },
    Key {
        path: String,
        #[serde(default)]
        passphrase: Option<String>,
    },
    /// Delegate signing to the system ssh-agent; no key material is stored.
    Agent,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct SshConfig {
    pub enabled: bool,
    pub host: String,
    #[serde(default = "default_ssh_port")]
    pub port: u16,
    pub user: String,
    pub auth: SshAuth,
}

// Refresh-token state for OIDC sign-ins (#439), stored inside the encrypted
// connections file. Access and ID tokens never reach it.

#[derive(Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct Metadata {
    pub issuer: String,
    pub client_id: Option<String>,
    pub scopes: Option<Vec<String>>,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct RefreshToken {
    pub metadata: Metadata,
    pub token: String,
}
#[derive(Clone, Serialize, Deserialize)]
pub struct Slot {
    pub version: u8,
    pub generation: String,
    pub token: Option<RefreshToken>,
}
impl Default for Slot {
    fn default() -> Self {
        Self {
            version: 1,
            generation: uuid::Uuid::new_v4().to_string(),
            token: None,
        }
    }
}
#[derive(Default, Serialize, Deserialize)]
pub struct EncryptedProfiles {
    pub profiles: Vec<ConnectionProfile>,
    #[serde(default)]
    pub oidc: HashMap<String, Slot>,
}

/// Lock/setup state reported to the frontend.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum VaultStatus {
    Uninitialized,
    Locked,
    Unlocked,
}

/// Unencrypted vault metadata stored at vault.json.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct VaultMeta {
    pub version: u32,
    pub kdf_alg: String,
    pub kdf_m_kib: u32,
    pub kdf_t: u32,
    pub kdf_p: u32,
    /// base64 of the 16-byte salt.
    pub salt: String,
    /// base64 of nonce||ct+tag of VERIFIER_PLAINTEXT under the derived key.
    pub verifier: String,
}

impl VaultMeta {
    pub fn kdf_params(&self) -> crate::vault::KdfParams {
        crate::vault::KdfParams { m_kib: self.kdf_m_kib, t: self.kdf_t, p: self.kdf_p }
    }
    pub fn salt_bytes(&self) -> Result<Vec<u8>, String> {
        base64::engine::general_purpose::STANDARD
            .decode(&self.salt)
            .map_err(|e| format!("bad salt encoding: {e}"))
    }
}

/// Build vault metadata for a fresh password: new salt + params, plus a verifier.
pub fn build_vault_meta(password: &str, params: crate::vault::KdfParams) -> Result<VaultMeta, String> {
    let salt = crate::vault::new_salt();
    let key = crate::vault::derive_key(password, &salt, params)?;
    let verifier_blob = crate::vault::encrypt(&key, crate::vault::VERIFIER_PLAINTEXT)?;
    Ok(VaultMeta {
        version: 1,
        kdf_alg: "argon2id".to_string(),
        kdf_m_kib: params.m_kib,
        kdf_t: params.t,
        kdf_p: params.p,
        salt: base64::engine::general_purpose::STANDARD.encode(salt),
        verifier: base64::engine::general_purpose::STANDARD.encode(verifier_blob),
    })
}

/// Derive the key for a password against existing metadata, verifying the password.
/// Returns the key on success; Err if the password is wrong.
pub fn unlock_key(meta: &VaultMeta, password: &str) -> Result<[u8; 32], String> {
    let salt = meta.salt_bytes()?;
    let key = crate::vault::derive_key(password, &salt, meta.kdf_params())?;
    let verifier_blob = base64::engine::general_purpose::STANDARD
        .decode(&meta.verifier)
        .map_err(|e| format!("bad verifier encoding: {e}"))?;
    let plain = crate::vault::decrypt(&key, &verifier_blob)
        .map_err(|_| "incorrect master password".to_string())?;
    if plain != crate::vault::VERIFIER_PLAINTEXT {
        return Err("incorrect master password".to_string());
    }
    Ok(key)
}

/// True if `key` decrypts this vault's verifier to the known plaintext — i.e. it is the
/// key the stored master password would derive. Used to validate a biometric-restored key.
pub fn key_matches_meta(meta: &VaultMeta, key: &[u8; 32]) -> bool {
    let Ok(blob) = base64::engine::general_purpose::STANDARD.decode(&meta.verifier) else {
        return false;
    };
    matches!(crate::vault::decrypt(key, &blob), Ok(plain) if plain == crate::vault::VERIFIER_PLAINTEXT)
}

pub fn read_vault_meta(path: &Path) -> Result<Option<VaultMeta>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let content = fs::read_to_string(path).map_err(|e| format!("read vault.json: {e}"))?;
    let meta: VaultMeta =
        serde_json::from_str(&content).map_err(|e| format!("parse vault.json: {e}"))?;
    Ok(Some(meta))
}

pub fn write_vault_meta(path: &Path, meta: &VaultMeta) -> Result<(), String> {
    let content =
        serde_json::to_string_pretty(meta).map_err(|e| format!("serialize vault.json: {e}"))?;
    // The most consequential of the three: this file holds the KDF parameters
    // and the unlock verifier, so a truncated write leaves a vault no password
    // can open. Written on unlock-password changes, which is exactly when a
    // second instance may also be writing.
    crate::durable::write_atomic(path, content.as_bytes())
}

pub fn save_profiles_encrypted(
    path: &Path,
    key: &[u8; 32],
    profiles: &[ConnectionProfile],
) -> Result<(), String> {
    let mut data = load_encrypted_profiles(path, key)?;
    // Profile edits, opt-out, deletion and duplication cannot carry tokens over.
    data.oidc.retain(|id, _| profiles.iter().any(|p| p.id == *id
        && p.oidc.as_ref().is_some_and(|c| c.remember_login)
        && data.profiles.iter().any(|old| old.id == *id && old.uri == p.uri && old.oidc == p.oidc && old.ssh == p.ssh)));
    data.profiles = profiles.to_vec();
    save_encrypted_profiles(path, key, &data)
}

pub fn save_encrypted_profiles(path: &Path, key: &[u8; 32], data: &EncryptedProfiles) -> Result<(), String> {
    let json = if data.oidc.is_empty() { serde_json::to_vec(&data.profiles) } else { serde_json::to_vec(data) }
        .map_err(|_| "serialize encrypted connections".to_string())?;
    let blob = crate::vault::encrypt(key, &json)?;
    crate::durable::write_atomic(path, &blob)
}

pub fn load_encrypted_profiles(path: &Path, key: &[u8; 32]) -> Result<EncryptedProfiles, String> {
    if !path.exists() { return Ok(Default::default()); }
    let blob = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if blob.is_empty() { return Ok(Default::default()); }
    let json = crate::vault::decrypt(key, &blob)?;
    // Existing vaults hold a bare profile array; only the encrypted envelope changes.
    if json.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'[') {
        let profiles = serde_json::from_slice(&json).map_err(|_| "invalid encrypted connections data".to_string())?;
        return Ok(EncryptedProfiles { profiles, ..Default::default() });
    }
    serde_json::from_slice(&json).map_err(|_| "invalid encrypted connections data".to_string())
}

pub fn load_profiles_encrypted(path: &Path, key: &[u8; 32]) -> Result<Vec<ConnectionProfile>, String> {
    Ok(load_encrypted_profiles(path, key)?.profiles)
}

/// Hold the cross-process settings lock for a whole load–merge–save.
///
/// `AppState::settings_write` orders writers inside one process and says nothing
/// about a second MQLens: two processes could each read the same settings image,
/// merge a different field into it and save, and the later rename would silently
/// discard the earlier patch — a provider just added, or another window's theme
/// change. This is the advisory lock the audit log already uses, on a sidecar
/// beside the settings file.
///
/// It blocks rather than failing: a settings patch that waits a moment is right,
/// one that gives up because another window was saving is not. The lock is
/// released when the returned handle drops, so callers hold it in a `let _guard`
/// for the whole sequence.
pub fn lock_settings_for_write(settings_path: &Path) -> Result<fs::File, String> {
    let mut name = settings_path.file_name().unwrap_or_default().to_os_string();
    name.push(".lock");
    let lock_path = settings_path.with_file_name(name);
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("open {}: {e}", lock_path.display()))?;
    file.lock().map_err(|e| format!("lock {}: {e}", lock_path.display()))?;
    Ok(file)
}

/// Cross-process lock for vault lifecycle changes and every vault-backed
/// writer. Unlike the per-file locks, this serializes reset/initialization
/// with all files that share vault.json as their key authority.
pub fn lock_vault_for_write(meta_path: &Path) -> Result<fs::File, String> {
    let lock_path = meta_path.with_file_name("vault-operation.lock");
    if let Some(parent) = lock_path.parent() {
        fs::create_dir_all(parent).map_err(|e| format!("create {}: {e}", parent.display()))?;
    }
    let file = fs::OpenOptions::new()
        .read(true)
        .write(true)
        .create(true)
        .truncate(false)
        .open(&lock_path)
        .map_err(|e| format!("open {}: {e}", lock_path.display()))?;
    file.lock().map_err(|e| format!("lock {}: {e}", lock_path.display()))?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    /// An interrupted write cannot be reproduced in-process, so the guard reads
    /// the source, as the shipping app's settings writer's does.
    #[test]
    fn profile_and_vault_writes_go_through_the_durable_helper() {
        let src = include_str!("profiles.rs");
        for writer in ["pub fn save_encrypted_profiles", "pub fn write_vault_meta"] {
            let start = src.find(writer).unwrap_or_else(|| panic!("{writer} not found"));
            let body = &src[start..start + src[start..].find("\n}").unwrap()];
            assert!(body.contains("durable::write_atomic"), "{writer} must write atomically");
            assert!(!body.contains("fs::write("), "{writer} still calls fs::write directly");
        }
    }
}
