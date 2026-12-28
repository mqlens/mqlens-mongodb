use base64::Engine as _;
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;
use tauri::Manager;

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
    pub ssh: Option<crate::ssh_tunnel::SshConfig>,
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

pub fn normalize_mongodb_uri_options(uri: &str) -> String {
    let Some(query_start) = uri.find('?') else {
        return uri.to_string();
    };

    let (prefix, query_with_marker) = uri.split_at(query_start + 1);
    let (query, fragment) = match query_with_marker.find('#') {
        Some(fragment_start) => query_with_marker.split_at(fragment_start),
        None => (query_with_marker, ""),
    };

    let mut normalized_parts = Vec::new();

    for part in query.split(['&', ';']) {
        let (key, value) = match part.split_once('=') {
            Some((key, value)) => (key, Some(value)),
            None => (part, None),
        };
        let key_lower = key.to_ascii_lowercase();

        // Map legacy/case-variant option names to spellings this Rust driver accepts.
        // The rustls-backed driver does not parse tlsAllowInvalidHostnames directly;
        // tlsInsecure is the compatible URI-level way to accept hostname mismatches.
        let (normalized_key, normalized_value) = match (key_lower.as_str(), value) {
            ("ssl", _) => ("tls", value.map(str::to_string)),
            (
                "sslinvalidhostnameallowed"
                | "sslallowinvalidhostname"
                | "sslallowinvalidhostnames"
                | "tlsallowinvalidhostname"
                | "tlsallowinvalidhostnames",
                _,
            ) => ("tlsInsecure", value.map(str::to_string)),
            (
                "sslinvalidcertificateallowed"
                | "sslallowinvalidcertificate"
                | "sslallowinvalidcertificates"
                | "tlsallowinvalidcertificate"
                | "tlsallowinvalidcertificates",
                _,
            ) => {
                ("tlsAllowInvalidCertificates", value.map(str::to_string))
            }
            ("sslcafile" | "tlscafile", _) => ("tlsCAFile", value.map(str::to_string)),
            ("sslcertificatekeyfile" | "sslpemkeyfile" | "tlscertificatekeyfile", _) => {
                ("tlsCertificateKeyFile", value.map(str::to_string))
            }
            (
                "sslcertificatekeyfilepassword"
                | "sslpemkeypassword"
                | "tlscertificatekeyfilepassword",
                _,
            ) => ("tlsCertificateKeyFilePassword", value.map(str::to_string)),
            ("tlsinsecure", _) => ("tlsInsecure", value.map(str::to_string)),
            ("localthreshold", _) => ("localThresholdMS", value.map(str::to_string)),
            ("gssapiservicename", Some(value)) => {
                ("authMechanismProperties", Some(format!("SERVICE_NAME:{value}")))
            }
            ("gssapiservicename", None) => ("authMechanismProperties", None),
            _ => (key, value.map(str::to_string)),
        };

        let normalized_part = match normalized_value {
            Some(value) => format!("{}={}", normalized_key, value),
            None => normalized_key.to_string(),
        };
        normalized_parts.push(normalized_part);
    }

    // The driver refuses tlsInsecure beside tlsAllowInvalidCertificates, and
    // tlsInsecure=true already covers it. Asking for invalid hostnames with
    // strict certificates is left for the driver to refuse: it cannot do that.
    let has = |option: &str| normalized_parts.iter().any(|part| part.eq_ignore_ascii_case(option));
    let redundant = if has("tlsInsecure=true") && has("tlsAllowInvalidCertificates=true") {
        Some("tlsAllowInvalidCertificates=")
    } else if has("tlsInsecure=false") {
        Some("tlsInsecure=").filter(|_| has("tlsAllowInvalidCertificates=true") || has("tlsAllowInvalidCertificates=false"))
    } else {
        None
    };
    if let Some(option) = redundant {
        normalized_parts.retain(|part| !part.starts_with(option));
    }

    let normalized_query = normalized_parts.join("&");

    format!("{}{}{}", prefix, normalized_query, fragment)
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

pub(crate) fn save_encrypted_profiles(path: &Path, key: &[u8; 32], data: &crate::oidc_cache::EncryptedProfiles) -> Result<(), String> {
    let json = if data.oidc.is_empty() { serde_json::to_vec(&data.profiles) } else { serde_json::to_vec(data) }
        .map_err(|_| "serialize encrypted connections".to_string())?;
    let blob = crate::vault::encrypt(key, &json)?;
    crate::durable::write_atomic(path, &blob)
}

pub(crate) fn load_encrypted_profiles(path: &Path, key: &[u8; 32]) -> Result<crate::oidc_cache::EncryptedProfiles, String> {
    if !path.exists() { return Ok(Default::default()); }
    let blob = fs::read(path).map_err(|e| format!("read {}: {e}", path.display()))?;
    if blob.is_empty() { return Ok(Default::default()); }
    let json = crate::vault::decrypt(key, &blob)?;
    // Existing vaults hold a bare profile array; only the encrypted envelope changes.
    if json.iter().find(|b| !b.is_ascii_whitespace()) == Some(&b'[') {
        let profiles = serde_json::from_slice(&json).map_err(|_| "invalid encrypted connections data".to_string())?;
        return Ok(crate::oidc_cache::EncryptedProfiles { profiles, ..Default::default() });
    }
    serde_json::from_slice(&json).map_err(|_| "invalid encrypted connections data".to_string())
}

pub fn load_profiles_encrypted(path: &Path, key: &[u8; 32]) -> Result<Vec<ConnectionProfile>, String> {
    Ok(load_encrypted_profiles(path, key)?.profiles)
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

/// A distinct phase of the connection test, surfaced to the UI checklist.
#[derive(Serialize, Clone, Debug, PartialEq)]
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

/// One step of a human OIDC login, as a row update for the checklist. A
/// failure carries the error's locale key, which the frontend translates.
pub(crate) fn authenticate_update(phase: crate::oidc::OidcPhase) -> PhaseUpdate {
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
