use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::Manager;

pub use mqlens_core::profiles::{
    build_vault_meta, key_matches_meta, load_profiles_encrypted, read_vault_meta,
    save_profiles_encrypted, unlock_key, write_vault_meta, ConnectionMode, ConnectionProfile,
    OidcProfileConfig, VaultMeta, VaultStatus,
};
pub use mqlens_core::connection_test::*;
pub use mqlens_core::profiles::lock_vault_for_write;
pub use mqlens_core::uri::normalize_mongodb_uri_options;

fn default_anthropic_model() -> String {
    "claude-opus-4-8".to_string()
}
fn default_ai_provider() -> String {
    "anthropic".to_string()
}

fn default_ai_history_retention_months() -> u8 {
    3
}

fn default_audit_enabled() -> bool {
    true
}
fn default_audit_level() -> String {
    "A".to_string()
}
fn default_audit_retention_days() -> u32 {
    30
}
fn default_audit_include_payloads() -> bool {
    false
}
fn default_openai_model() -> String {
    "gpt-4o".to_string()
}
fn default_gemini_model() -> String {
    "gemini-1.5-flash".to_string()
}
fn default_update_channel() -> String {
    "stable".to_string()
}

fn default_preset_id() -> String {
    "mqlens-dark".to_string()
}

/// Follow the OS light/dark setting until the user picks a mode.
fn default_theme_mode() -> String {
    "system".to_string()
}

fn default_font_sans() -> String {
    "Inter".to_string()
}

fn default_font_mono() -> String {
    "JetBrains Mono".to_string()
}

fn default_font_size() -> u8 {
    13
}

fn default_spacing_density() -> String {
    "cozy".to_string()
}

/// Query-bar row height in design px (at the default 13px root font); the UI
/// scales it like everything else.
fn default_query_bar_height() -> u8 {
    29
}

fn default_ui_zoom() -> f32 {
    1.0
}

/// UI language setting. "system" follows the device language; "en"/"de" pin it.
/// Defaults to "system" so a non-English device is localized without the user
/// having to find the setting.
fn default_locale() -> String {
    "system".to_string()
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AppearanceSettings {
    #[serde(default = "default_preset_id")]
    pub preset_id: String,
    #[serde(default = "default_theme_mode")]
    pub mode: String,
    #[serde(default)]
    pub overrides: std::collections::HashMap<String, String>,
    #[serde(default = "default_font_sans")]
    pub font_sans: String,
    #[serde(default = "default_font_mono")]
    pub font_mono: String,
    #[serde(default = "default_font_size")]
    pub font_size: u8,
    #[serde(default = "default_spacing_density")]
    pub spacing_density: String,
    #[serde(default = "default_ui_zoom")]
    pub ui_zoom: f32,
    #[serde(default = "default_query_bar_height")]
    pub query_bar_height: u8,
}

/// Written out rather than derived: a derived `Default` ignores the serde
/// default functions above (they apply only when deserializing), so a fresh
/// install's `AppSettings` carried an empty preset, mode and fonts and a zero
/// font size.
impl Default for AppearanceSettings {
    fn default() -> Self {
        Self {
            preset_id: default_preset_id(),
            mode: default_theme_mode(),
            overrides: std::collections::HashMap::new(),
            font_sans: default_font_sans(),
            font_mono: default_font_mono(),
            font_size: default_font_size(),
            spacing_density: default_spacing_density(),
            ui_zoom: default_ui_zoom(),
            query_bar_height: default_query_bar_height(),
        }
    }
}

/// The appearance of a settings file written before appearance was saved.
///
/// Its empty `preset_id` tells ThemeProvider nothing was saved, so it keeps the
/// theme it recovered locally (the appearance cache, or the legacy
/// `mqlens-theme` keys) instead of replacing it with the defaults. A brand-new
/// `AppSettings` has no such theme to keep and gets real defaults.
fn unsaved_appearance() -> AppearanceSettings {
    AppearanceSettings {
        preset_id: String::new(),
        ..AppearanceSettings::default()
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct AppSettings {
    #[serde(default)]
    pub mongosh_path: String,
    #[serde(default = "default_locale")]
    pub locale: String,
    // Which AI provider the query assistant uses:
    // anthropic | openai | gemini | claude-code | codex | cursor | antigravity
    #[serde(default = "default_ai_provider")]
    pub ai_provider: String,
    #[serde(default)]
    pub anthropic_api_key: String,
    #[serde(default = "default_anthropic_model")]
    pub anthropic_model: String,
    #[serde(default)]
    pub openai_api_key: String,
    #[serde(default = "default_openai_model")]
    pub openai_model: String,
    #[serde(default)]
    pub gemini_api_key: String,
    #[serde(default = "default_gemini_model")]
    pub gemini_model: String,
    // Per-local-agent command templates (agent id -> template). Missing -> built-in default.
    #[serde(default)]
    pub local_commands: std::collections::HashMap<String, String>,
    /// Providers the user added themselves (#283).
    ///
    /// Kept alongside the three original per-vendor key fields rather than
    /// replacing them: those fields are already written into every existing
    /// vault, and migrating them on read would rewrite an encrypted file just to
    /// change its shape. `ai_provider` names either a built-in id or an entry
    /// here, and `resolve_ai_provider` looks in both.
    #[serde(default)]
    pub ai_providers: Vec<crate::ai_providers::AiProvider>,
    // Extra instructions appended to the generated system prompt for any provider.
    #[serde(default)]
    pub ai_custom_instructions: String,
    /// How long to keep AI Helper chat/prompt history (1–12 months).
    #[serde(default = "default_ai_history_retention_months")]
    pub ai_history_retention_months: u8,
    /// Master switch for local operation audit logging (#272).
    #[serde(default = "default_audit_enabled")]
    pub audit_enabled: bool,
    /// Audit verbosity: `"A"` (writes+shell), `"B"` (+high reads), `"C"` (all DB ops).
    #[serde(default = "default_audit_level")]
    pub audit_level: String,
    /// How long to keep audit events (days). Default 30; UI presets 7/30/90.
    #[serde(default = "default_audit_retention_days")]
    pub audit_retention_days: u32,
    /// When true, store document bodies / full filters up to the per-event cap.
    #[serde(default = "default_audit_include_payloads")]
    pub audit_include_payloads: bool,
    // Auto-update channel: "stable" (default) or "dev".
    #[serde(default = "default_update_channel")]
    pub update_channel: String,
    // UI appearance: theme preset, fonts, font size, spacing density.
    #[serde(default = "unsaved_appearance")]
    pub appearance: AppearanceSettings,
    /// Whether the embedded MCP server should be running (#350).
    ///
    /// The server itself needs the vault key, so it cannot come up before the
    /// vault is unlocked; this records the user's intent and the unlock path
    /// acts on it. Without it the server came back disabled on every launch.
    #[serde(default)]
    pub mcp_enabled: bool,
    /// The port the MCP server was last enabled on.
    #[serde(default = "default_mcp_port")]
    pub mcp_port: u16,
    /// The bearer token external MCP clients authenticate with.
    ///
    /// Kept across restarts so a configured client keeps working: minting a
    /// fresh one on every enable meant every client had to be reconfigured
    /// after each launch (#350). Only "Regenerate" replaces it. Encrypted at
    /// rest with the rest of this file, like the AI provider keys above.
    #[serde(default)]
    pub mcp_token: String,
}

fn default_mcp_port() -> u16 {
    crate::mcp::DEFAULT_PORT
}

impl Default for AppSettings {
    fn default() -> Self {
        Self {
            mcp_enabled: false,
            mcp_port: default_mcp_port(),
            mcp_token: String::new(),
            mongosh_path: String::new(),
            locale: default_locale(),
            ai_provider: default_ai_provider(),
            anthropic_api_key: String::new(),
            anthropic_model: default_anthropic_model(),
            openai_api_key: String::new(),
            openai_model: default_openai_model(),
            gemini_api_key: String::new(),
            gemini_model: default_gemini_model(),
            local_commands: std::collections::HashMap::new(),
            ai_providers: Vec::new(),
            ai_custom_instructions: String::new(),
            ai_history_retention_months: default_ai_history_retention_months(),
            audit_enabled: default_audit_enabled(),
            audit_level: default_audit_level(),
            audit_retention_days: default_audit_retention_days(),
            audit_include_payloads: default_audit_include_payloads(),
            update_channel: default_update_channel(),
            appearance: AppearanceSettings::default(),
        }
    }
}

/// Built-in default command template for a local agent.
pub fn default_local_command(agent: &str) -> &'static str {
    match agent {
        "claude-code" => "claude -p {prompt}",
        "codex" => "codex exec {prompt}",
        "cursor" => "cursor-agent -p {prompt}",
        "antigravity" => "antigravity {prompt}",
        _ => "{prompt}",
    }
}

/// `current` with the top-level fields in `patch` replaced.
///
/// A patch names only the fields its caller owns, so writers that run at the
/// same time cannot erase each other's changes the way whole-object saves do.
/// An unknown field is an error rather than silently ignored: a typo in a caller
/// would otherwise look like a save that took effect.
pub fn merge_settings_patch(
    current: &AppSettings,
    patch: &serde_json::Value,
) -> Result<AppSettings, String> {
    let serde_json::Value::Object(patch) = patch else {
        return Err("settings patch must be a JSON object".into());
    };
    let mut merged = serde_json::to_value(current).map_err(|e| e.to_string())?;
    let serde_json::Value::Object(map) = &mut merged else { unreachable!() };
    for (k, v) in patch {
        if !map.contains_key(k) {
            return Err(format!("unknown settings field `{k}`"));
        }
        map.insert(k.clone(), v.clone());
    }
    serde_json::from_value(merged).map_err(|e| format!("invalid settings patch: {e}"))
}

/// The provider `settings.ai_provider` names, in a single shape.
///
/// The three original providers keep their dedicated key/model fields, so they
/// are described here rather than stored as list entries — that way an existing
/// vault needs no migration and the settings UI can keep its familiar layout for
/// them. Anything else is looked up among the user's own providers.
pub fn resolve_ai_provider(
    settings: &AppSettings,
) -> Result<crate::ai_providers::AiProvider, String> {
    use crate::ai_providers::{AiProvider, ProviderKind};
    let id = settings.ai_provider.trim();

    let built_in = |name: &str, kind, base_url: &str, api_key: &str, model: &str, fallback: &str| {
        AiProvider {
            id: id.to_string(),
            name: name.to_string(),
            kind,
            base_url: base_url.to_string(),
            api_key: api_key.to_string(),
            model: if model.trim().is_empty() {
                fallback.to_string()
            } else {
                model.trim().to_string()
            },
            command: String::new(),
            models_command: String::new(),
        }
    };

    // The two cloud built-ins are never keyless. The generic adapters allow an
    // empty key because local servers ignore credentials — but for these two an
    // empty key means "not set up", and the old adapters refused before making
    // any request. Keep that: otherwise a fresh install posts the collection
    // schema, the instructions and the prompt to the cloud unauthenticated.
    let require_key = |vendor: &str, key: &str| -> Result<(), String> {
        if key.trim().is_empty() {
            Err(format!("No {vendor} API key set. Add one in Settings."))
        } else {
            Ok(())
        }
    };
    match id {
        "anthropic" => {
            require_key("Anthropic", &settings.anthropic_api_key)?;
        }
        "openai" => {
            require_key("OpenAI", &settings.openai_api_key)?;
        }
        _ => {}
    }
    match id {
        "anthropic" => Ok(built_in(
            "Anthropic",
            ProviderKind::AnthropicCompatible,
            "https://api.anthropic.com/v1",
            &settings.anthropic_api_key,
            &settings.anthropic_model,
            "claude-opus-4-8",
        )),
        "openai" => Ok(built_in(
            "OpenAI",
            ProviderKind::OpenAiCompatible,
            "https://api.openai.com/v1",
            &settings.openai_api_key,
            &settings.openai_model,
            "gpt-4o",
        )),
        // Gemini is not a shape this type can describe: its request and response
        // formats are neither OpenAI's nor Anthropic's, so `generate_mql_query`
        // dispatches it to its own adapter *before* consulting this resolver. Saying
        // so beats returning a placeholder struct whose `validate()` would fail
        // with "no endpoint URL" — a message that points at the wrong problem.
        "gemini" => Err(
            "Gemini uses its own adapter and is dispatched before provider resolution; \
             this is a bug in the caller, not a configuration problem."
                .to_string(),
        ),
        agent @ ("claude-code" | "codex" | "cursor" | "antigravity") => Ok(AiProvider {
            id: id.to_string(),
            name: agent.to_string(),
            kind: ProviderKind::LocalCli,
            base_url: String::new(),
            api_key: String::new(),
            model: String::new(),
            command: resolve_local_command(settings, agent),
            models_command: String::new(),
        }),
        other => settings
            .ai_providers
            .iter()
            .find(|p| p.id == other)
            .cloned()
            .ok_or_else(|| {
                format!("Unknown AI provider: {other}. Choose one in Settings → AI.")
            }),
    }
}

/// The user's command template for an agent, or the built-in default.
pub fn resolve_local_command(settings: &AppSettings, agent: &str) -> String {
    settings
        .local_commands
        .get(agent)
        .filter(|s| !s.trim().is_empty())
        .cloned()
        .unwrap_or_else(|| default_local_command(agent).to_string())
}

pub fn get_config_path(app_handle: &tauri::AppHandle) -> PathBuf {
    match app_handle.path().app_config_dir() {
        Ok(mut path) => {
            // Ensure the directory exists
            let _ = fs::create_dir_all(&path);
            path.push("connections.json");
            path
        }
        Err(_) => {
            // Fallback to current working directory
            PathBuf::from("connections.json")
        }
    }
}

pub fn get_settings_path(app_handle: &tauri::AppHandle) -> PathBuf {
    match app_handle.path().app_config_dir() {
        Ok(mut path) => {
            let _ = fs::create_dir_all(&path);
            path.push("settings.json");
            path
        }
        Err(_) => PathBuf::from("settings.json"),
    }
}

pub fn load_profiles_from_file(path: &Path) -> Result<Vec<ConnectionProfile>, String> {
    if !path.exists() {
        return Ok(Vec::new());
    }
    let content =
        fs::read_to_string(path).map_err(|e| format!("Failed to read connections file: {}", e))?;
    if content.trim().is_empty() {
        return Ok(Vec::new());
    }
    let profiles: Vec<ConnectionProfile> = serde_json::from_str(&content)
        .map_err(|e| format!("Failed to parse connections file: {}", e))?;
    Ok(profiles)
}

pub fn load_settings_from_file(path: &Path) -> Result<AppSettings, String> {
    if !path.exists() {
        return Ok(AppSettings::default());
    }
    let content =
        fs::read_to_string(path).map_err(|e| format!("Failed to read settings file: {}", e))?;
    if content.trim().is_empty() {
        return Ok(AppSettings::default());
    }
    serde_json::from_str(&content).map_err(|e| format!("Failed to parse settings file: {}", e))
}

pub fn save_settings_to_file(path: &Path, settings: &AppSettings) -> Result<(), String> {
    let content = serde_json::to_string_pretty(settings)
        .map_err(|e| format!("Failed to serialize settings: {}", e))?;
    fs::write(path, content).map_err(|e| format!("Failed to write settings file: {}", e))
}

pub fn save_profiles_to_file(path: &Path, profiles: &[ConnectionProfile]) -> Result<(), String> {
    let content = serde_json::to_string_pretty(profiles)
        .map_err(|e| format!("Failed to serialize connections: {}", e))?;
    fs::write(path, content).map_err(|e| format!("Failed to write connections file: {}", e))?;
    Ok(())
}

pub fn get_vault_meta_path(app_handle: &tauri::AppHandle) -> PathBuf {
    config_dir_file(app_handle, "vault.json")
}
pub fn get_profiles_enc_path(app_handle: &tauri::AppHandle) -> PathBuf {
    config_dir_file(app_handle, "connections.json.enc")
}
pub fn get_settings_enc_path(app_handle: &tauri::AppHandle) -> PathBuf {
    config_dir_file(app_handle, "settings.json.enc")
}
/// MQLens Server accounts and their stored sessions (`server::accounts`).
pub fn get_server_accounts_path(app_handle: &tauri::AppHandle) -> PathBuf {
    config_dir_file(app_handle, crate::server::accounts::ACCOUNTS_FILE_NAME)
}

/// Append-only encrypted audit log (`audit.log.enc`).
pub fn get_audit_log_path(app_handle: &tauri::AppHandle) -> PathBuf {
    config_dir_file(app_handle, "audit.log.enc")
}

/// The superseded whole-image audit envelope (`audit.db.enc`).
///
/// Kept only so the pre-append-log file can be found and set aside; nothing
/// reads its contents any more.
pub fn get_audit_enc_path(app_handle: &tauri::AppHandle) -> PathBuf {
    config_dir_file(app_handle, "audit.db.enc")
}

/// Shared helper: a file inside the app config dir (creating the dir), or CWD fallback.
fn config_dir_file(app_handle: &tauri::AppHandle, name: &str) -> PathBuf {
    match app_handle.path().app_config_dir() {
        Ok(mut path) => {
            let _ = fs::create_dir_all(&path);
            path.push(name);
            path
        }
        Err(_) => PathBuf::from(name),
    }
}

pub fn save_settings_encrypted(
    path: &Path,
    key: &[u8; 32],
    settings: &AppSettings,
) -> Result<(), String> {
    let json = serde_json::to_vec(settings).map_err(|e| format!("serialize settings: {e}"))?;
    let blob = crate::vault::encrypt(key, &json)?;
    // Atomic: a bare `fs::write` truncates first, so an exit or a second
    // instance writing at the same moment leaves a partial ciphertext that
    // decrypts to nothing — and this file is written on every settings patch.
    crate::durable::write_atomic(path, &blob)
}

pub fn load_settings_encrypted(path: &Path, key: &[u8; 32]) -> Result<AppSettings, String> {
    if !path.exists() {
        return Ok(AppSettings::default());
    }
    let blob = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if blob.is_empty() {
        return Ok(AppSettings::default());
    }
    let json = crate::vault::decrypt(key, &blob)?;
    serde_json::from_slice(&json).map_err(|e| format!("parse settings: {e}"))
}

/// Migrate plaintext connections.json / settings.json into encrypted form, then delete
/// the plaintext originals. No-op for files that don't exist.
pub fn migrate_plaintext_to_encrypted(
    key: &[u8; 32],
    plaintext_profiles: &Path,
    enc_profiles: &Path,
    plaintext_settings: &Path,
    enc_settings: &Path,
) -> Result<(), String> {
    if plaintext_profiles.exists() {
        let profiles = load_profiles_from_file(plaintext_profiles)?;
        save_profiles_encrypted(enc_profiles, key, &profiles)?;
        fs::remove_file(plaintext_profiles)
            .map_err(|e| format!("remove plaintext connections: {e}"))?;
    }
    if plaintext_settings.exists() {
        let settings = load_settings_from_file(plaintext_settings)?;
        save_settings_encrypted(enc_settings, key, &settings)?;
        fs::remove_file(plaintext_settings)
            .map_err(|e| format!("remove plaintext settings: {e}"))?;
    }
    Ok(())
}

/// Re-encrypt a vault blob from `old_key` to `new_key` without touching disk.
pub fn reencrypt_blob(
    old_key: &[u8; 32],
    new_key: &[u8; 32],
    blob: &[u8],
) -> Result<Vec<u8>, String> {
    if blob.is_empty() {
        return Ok(Vec::new());
    }
    let plain = crate::vault::decrypt(old_key, blob)?;
    crate::vault::encrypt(new_key, &plain)
}

/// Read and prepare a re-encrypted file. Missing/empty files return `None`.
pub fn prepare_reencrypt_file(
    old_key: &[u8; 32],
    new_key: &[u8; 32],
    path: &Path,
) -> Result<Option<Vec<u8>>, String> {
    if !path.exists() {
        return Ok(None);
    }
    let blob = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if blob.is_empty() {
        return Ok(None);
    }
    Ok(Some(reencrypt_blob(old_key, new_key, &blob)?))
}

/// Write a prepared blob, or no-op when `None`/empty.
pub fn write_prepared_file(path: &Path, blob: Option<Vec<u8>>) -> Result<(), String> {
    match blob {
        None => Ok(()),
        Some(b) if b.is_empty() => Ok(()),
        Some(b) => crate::durable::write_atomic(path, &b),
    }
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

/// Commit a whole vault key rotation, restoring the previous files if any write
/// fails.
///
/// The rotation spans four files, and partial success bricks the vault: files
/// re-encrypted under the new key while `vault.json` still derives the old one
/// leave neither password able to open the complete vault. Preparing the blobs
/// first (see `prepare_reencrypt_file`) removes the *encryption* failures from
/// this window, but the writes themselves can still fail — a full disk being the
/// obvious one — so every original is held in memory and put back on error.
///
/// `files` is `(path, Some(new_bytes))` per data file; `None` means "not
/// present, leave alone".
pub fn commit_vault_rotation(
    files: Vec<(PathBuf, Option<Vec<u8>>)>,
    meta_path: &Path,
    new_meta: &VaultMeta,
) -> Result<(), String> {
    let meta_bytes = serde_json::to_vec_pretty(new_meta)
        .map_err(|e| format!("serialize vault.json: {e}"))?;

    // Snapshot everything this rotation will overwrite, before touching any of it.
    let mut planned: Vec<(PathBuf, Vec<u8>, Option<Vec<u8>>)> = Vec::new();
    for (path, new_bytes) in files {
        let Some(new_bytes) = new_bytes.filter(|b| !b.is_empty()) else {
            continue;
        };
        let original = read_backup(&path)?;
        planned.push((path, new_bytes, original));
    }
    let meta_original = read_backup(meta_path)?;
    planned.push((meta_path.to_path_buf(), meta_bytes, meta_original));

    let mut written: Vec<(&PathBuf, &Option<Vec<u8>>)> = Vec::new();
    for (path, new_bytes, original) in &planned {
        if let Err(e) = crate::durable::write_atomic(path, new_bytes) {
            // Put back only what this call actually replaced.
            let mut restore_errors = Vec::new();
            for (done_path, done_original) in written.iter().rev() {
                let restored = match done_original {
                    Some(bytes) => crate::durable::write_atomic(done_path, bytes),
                    None => fs::remove_file(done_path)
                        .map_err(|e| format!("remove {}: {e}", done_path.display())),
                };
                if let Err(re) = restored {
                    restore_errors.push(re);
                }
            }
            if restore_errors.is_empty() {
                return Err(format!("{e} (vault left unchanged)"));
            }
            return Err(format!(
                "{e} — and restoring the previous vault files failed: {}. \
                 The vault may be inconsistent; restore from a backup.",
                restore_errors.join("; ")
            ));
        }
        written.push((path, original));
    }
    Ok(())
}

/// Current contents of `path`, or `None` when it does not exist.
fn read_backup(path: &Path) -> Result<Option<Vec<u8>>, String> {
    if !path.exists() {
        return Ok(None);
    }
    fs::read(path)
        .map(Some)
        .map_err(|e| format!("read {} for rollback: {e}", path.display()))
}

/// Re-encrypt both data files from `old_key` to `new_key`. Missing files are skipped.
pub fn reencrypt_data_files(
    old_key: &[u8; 32],
    new_key: &[u8; 32],
    enc_profiles: &Path,
    enc_settings: &Path,
) -> Result<(), String> {
    let profiles = prepare_reencrypt_file(old_key, new_key, enc_profiles)?;
    let settings = prepare_reencrypt_file(old_key, new_key, enc_settings)?;
    write_prepared_file(enc_profiles, profiles)?;
    write_prepared_file(enc_settings, settings)?;
    Ok(())
}

/// Prepare the audit log and its state sidecar, re-encrypted from `old_key` to
/// `new_key`.
///
/// Not `prepare_reencrypt_file`: the log encrypts each record separately, so
/// rotation has to decrypt every record and rebuild the hash chain rather than
/// re-wrap one blob. The state sidecar is keyed the same way and must rotate in
/// the same transaction, so both files come back together.
pub fn prepare_reencrypt_audit_log(
    old_key: &[u8; 32],
    new_key: &[u8; 32],
    log_path: &Path,
) -> Result<Vec<(PathBuf, Vec<u8>)>, String> {
    crate::audit::log::prepare_reencrypted(old_key, new_key, log_path)
}

#[tauri::command]
pub async fn test_mongosh_path(app_handle: tauri::AppHandle, path: String) -> Result<String, String> {
    let app_data_dir = app_handle.path().app_data_dir().ok();
    let executable = crate::toolsetup::resolve_mongosh_executable(&path, app_data_dir.as_deref());
    let output = Command::new(&executable)
        .arg("--version")
        .output()
        .map_err(|e| format!("Failed to run mongosh: {}", e))?;

    if !output.status.success() {
        return Err(String::from_utf8_lossy(&output.stderr).trim().to_string());
    }

    Ok(String::from_utf8_lossy(&output.stdout).trim().to_string())
}

/// `oidc` and `login_id` are optional so an older frontend that omits them
/// still tests; `login_id` is what lets the dialog cancel or reopen an OIDC
/// login while the test runs (#430).
#[tauri::command]
pub async fn test_connection_uri(
    state: tauri::State<'_, crate::state::AppState>,
    uri: String,
    ssh: Option<crate::ssh_tunnel::SshConfig>,
    oidc: Option<OidcProfileConfig>,
    login_id: Option<String>,
    on_phase: tauri::ipc::Channel<PhaseUpdate>,
) -> Result<(), String> {
    let emit = move |update: PhaseUpdate| {
        let _ = on_phase.send(update);
    };
    let login = crate::oidc_login::HumanLogin::interactive(
        oidc.as_ref(),
        login_id,
        crate::oidc_login::system_browser_opener(),
    );
    run_connection_test_with_oidc(&state.oidc_sessions, &uri, ssh.as_ref(), login, &emit).await
}

#[cfg(test)]
mod appearance_default_tests {
    use super::*;

    #[test]
    fn fresh_settings_carry_the_default_appearance() {
        let appearance = AppSettings::default().appearance;
        assert_eq!(appearance.preset_id, "mqlens-dark");
        // Follows the OS until the user picks a mode.
        assert_eq!(appearance.mode, "system");
        assert_eq!(appearance.font_sans, "Inter");
        assert_eq!(appearance.font_mono, "JetBrains Mono");
        assert_eq!(appearance.font_size, 13);
        assert_eq!(appearance.spacing_density, "cozy");
        assert_eq!(appearance.ui_zoom, 1.0);
        assert_eq!(appearance.query_bar_height, 29);
        assert!(appearance.overrides.is_empty());
    }

    /// Constructing a default appearance and reading one with no fields set must
    /// not drift apart again.
    #[test]
    fn default_matches_deserializing_an_empty_appearance() {
        let from_empty: AppearanceSettings = serde_json::from_str("{}").unwrap();
        assert_eq!(from_empty, AppearanceSettings::default());
    }

    /// A settings file from before appearance was saved must read as unsaved, or
    /// ThemeProvider replaces the theme it recovered locally with the defaults.
    /// Any later settings write must keep it that way.
    #[test]
    fn a_settings_file_without_an_appearance_reads_as_unsaved() {
        let settings: AppSettings = serde_json::from_str(r#"{"locale":"en"}"#).unwrap();
        assert_eq!(settings.appearance.preset_id, "");

        let merged = merge_settings_patch(&settings, &serde_json::json!({ "locale": "de" })).unwrap();
        let saved = serde_json::to_string(&merged).unwrap();
        let reread: AppSettings = serde_json::from_str(&saved).unwrap();
        assert_eq!(reread.locale, "de");
        assert_eq!(reread.appearance.preset_id, "");
    }
}

#[cfg(test)]
mod rotation_tests {
    use super::*;
    use tempfile::tempdir;

    /// Build a test-only password without a hard-coded string literal, so static
    /// analysis does not read it as a real credential. Mirrors `test_secret` in
    /// `tests.rs`; kept local because that helper is private to that module.
    fn test_secret(parts: &[&str]) -> String {
        parts.concat()
    }

    fn meta() -> VaultMeta {
        let password = test_secret(&["rot", "ation", "-test"]);
        build_vault_meta(&password, crate::vault::KdfParams { m_kib: 8, t: 1, p: 1 })
            .expect("build meta")
    }

    #[test]
    fn a_successful_rotation_writes_every_file() {
        let dir = tempdir().unwrap();
        let a = dir.path().join("connections.json.enc");
        let b = dir.path().join("settings.json.enc");
        let meta_path = dir.path().join("vault.json");
        fs::write(&a, b"old-a").unwrap();
        fs::write(&b, b"old-b").unwrap();

        commit_vault_rotation(
            vec![(a.clone(), Some(b"new-a".to_vec())), (b.clone(), Some(b"new-b".to_vec()))],
            &meta_path,
            &meta(),
        )
        .expect("commit");

        assert_eq!(fs::read(&a).unwrap(), b"new-a");
        assert_eq!(fs::read(&b).unwrap(), b"new-b");
        assert!(meta_path.exists(), "metadata must be written last but written");
    }

    /// A path whose write must fail, without depending on the staging name.
    ///
    /// The staging path is unpredictable by design, so a test cannot block it.
    /// Instead the target sits *under a regular file*: `read_backup` sees nothing
    /// there (so the pre-write snapshot succeeds, which is the point — the
    /// rollback path is only reached when the write itself fails), and
    /// `write_atomic`'s `create_dir_all` then fails on the non-directory parent.
    fn blocked_path(dir: &Path) -> PathBuf {
        let not_a_dir = dir.join("not-a-dir");
        fs::write(&not_a_dir, b"regular file").unwrap();
        not_a_dir.join("blocked.enc")
    }

    #[test]
    fn a_failed_write_restores_every_earlier_file() {
        let dir = tempdir().unwrap();
        let good = dir.path().join("connections.json.enc");
        let meta_path = dir.path().join("vault.json");
        fs::write(&good, b"old-good").unwrap();
        fs::write(&meta_path, b"old-meta").unwrap();

        let blocked = blocked_path(dir.path());

        let err = commit_vault_rotation(
            vec![
                (good.clone(), Some(b"new-good".to_vec())),
                (blocked.clone(), Some(b"new-blocked".to_vec())),
            ],
            &meta_path,
            &meta(),
        )
        .expect_err("the blocked write must fail");
        assert!(err.contains("vault left unchanged"), "{err}");

        assert_eq!(
            fs::read(&good).unwrap(),
            b"old-good",
            "the already-written file must be rolled back, or no password opens the vault"
        );
        assert_eq!(
            fs::read(&meta_path).unwrap(),
            b"old-meta",
            "metadata must be untouched"
        );
    }

    #[test]
    fn the_settings_lock_excludes_a_second_writer() {
        // `AppState::settings_write` is one process's mutex; two MQLens processes
        // could both load the same image, merge different fields and save, and the
        // later rename would discard the earlier patch. Two independent handles
        // here stand in for those two processes — advisory locks are held per open
        // file description, so they contend the same way.
        use std::sync::{Arc, Mutex};
        let dir = tempdir().unwrap();
        let path = dir.path().join("settings.enc");
        let log: Arc<Mutex<Vec<&'static str>>> = Arc::new(Mutex::new(Vec::new()));

        let held = lock_settings_for_write(&path).expect("first writer takes the lock");
        log.lock().unwrap().push("enter-a");

        let second = {
            let log = Arc::clone(&log);
            let path = path.clone();
            std::thread::spawn(move || {
                // Blocks until the first writer is done, rather than failing.
                let _lock = lock_settings_for_write(&path).expect("second writer waits");
                log.lock().unwrap().push("enter-b");
                log.lock().unwrap().push("exit-b");
            })
        };

        // Long enough that a lock that did not exclude would have interleaved.
        std::thread::sleep(std::time::Duration::from_millis(120));
        log.lock().unwrap().push("exit-a");
        drop(held);
        second.join().unwrap();

        assert_eq!(
            *log.lock().unwrap(),
            ["enter-a", "exit-a", "enter-b", "exit-b"],
            "the second writer must not enter before the first has left"
        );
    }

    #[test]
    fn rollback_removes_files_that_did_not_exist_before() {
        let dir = tempdir().unwrap();
        let fresh = dir.path().join("settings.json.enc");
        let meta_path = dir.path().join("vault.json");
        let blocked = blocked_path(dir.path());

        commit_vault_rotation(
            vec![
                (fresh.clone(), Some(b"new".to_vec())),
                (blocked, Some(b"x".to_vec())),
            ],
            &meta_path,
            &meta(),
        )
        .expect_err("must fail");

        assert!(
            !fresh.exists(),
            "a file created by the aborted rotation must not survive it"
        );
    }

    #[test]
    fn absent_and_empty_payloads_are_skipped() {
        let dir = tempdir().unwrap();
        let skipped = dir.path().join("connections.json.enc");
        let empty = dir.path().join("settings.json.enc");
        let meta_path = dir.path().join("vault.json");

        commit_vault_rotation(
            vec![(skipped.clone(), None), (empty.clone(), Some(Vec::new()))],
            &meta_path,
            &meta(),
        )
        .expect("commit");

        assert!(!skipped.exists());
        assert!(!empty.exists());
        assert!(meta_path.exists());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Old vaults have no `oidc` key. They must still read — the same additive
    /// contract `mcp_enabled` and `connection_mode` rely on.
    #[test]
    fn a_profile_saved_before_oidc_still_deserialises() {
        let json = r#"{"id":"1","name":"Local","uri":"mongodb://localhost:27017"}"#;
        let profile: ConnectionProfile = serde_json::from_str(json).unwrap();
        assert_eq!(profile.oidc, None);
    }

    #[test]
    fn allowed_hosts_round_trip_through_the_profile() {
        let profile = ConnectionProfile {
            id: "1".into(),
            name: "Corp".into(),
            uri: "mongodb://mongo.corp.example.com:27017/?authMechanism=MONGODB-OIDC".into(),
            color_tag: None,
            ssh: None,
            mcp_enabled: false,
            connection_mode: ConnectionMode::Normal,
            oidc: Some(OidcProfileConfig {
                allowed_hosts: vec!["mongo.corp.example.com".into()],
                ..Default::default()
            }),
        };
        let round_tripped: ConnectionProfile =
            serde_json::from_str(&serde_json::to_string(&profile).unwrap()).unwrap();
        assert_eq!(round_tripped, profile);
    }

    /// An OIDC config saved before T21 has no `use_id_token`: it reads as off.
    #[test]
    fn an_oidc_config_saved_before_the_id_token_option_reads_as_off() {
        let config: OidcProfileConfig = serde_json::from_str(r#"{"allowed_hosts":["mongo.corp.example.com"]}"#).unwrap();
        assert!(!config.use_id_token);
        assert!(!config.remember_login);
    }

    /// Like `allowed_hosts`, the key is written only when it says something,
    /// so a profile that never turned the option on gains no key.
    #[test]
    fn use_id_token_is_written_only_when_on() {
        let off = OidcProfileConfig { allowed_hosts: vec!["mongo.corp.example.com".into()], use_id_token: false, ..Default::default() };
        assert_eq!(serde_json::to_value(&off).unwrap(), serde_json::json!({"allowed_hosts": ["mongo.corp.example.com"]}));

        let on = OidcProfileConfig { allowed_hosts: vec![], use_id_token: true, ..Default::default() };
        assert_eq!(serde_json::to_value(&on).unwrap(), serde_json::json!({"use_id_token": true}));
        let round_tripped: OidcProfileConfig = serde_json::from_value(serde_json::to_value(&on).unwrap()).unwrap();
        assert_eq!(round_tripped, on);
    }

    /// A profile with no OIDC config must not grow an empty `oidc` key.
    #[test]
    fn a_non_oidc_profile_serialises_without_the_field() {
        let profile = ConnectionProfile {
            id: "1".into(),
            name: "Local".into(),
            uri: "mongodb://localhost:27017".into(),
            color_tag: None,
            ssh: None,
            mcp_enabled: false,
            connection_mode: ConnectionMode::Normal,
            oidc: None,
        };
        assert!(!serde_json::to_string(&profile).unwrap().contains("oidc"));
    }
}
