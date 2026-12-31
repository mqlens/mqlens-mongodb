//! What the user has set, in the shape today's app saves it.

use serde::{Deserialize, Serialize};
use std::fs;
use std::path::Path;

pub const DEFAULT_MCP_PORT: u16 = 8765;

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
    DEFAULT_MCP_PORT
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
