//! Asks an AI provider for a query. It is sent the question, what was said
//! before, and the names of the collection and its fields, but no documents.

use crate::ai::{self, AiReply, ChatTurn, McpReach};
use crate::ai_providers::ProviderKind;
use crate::pipeline::Pipeline;
use crate::query_text::{one_line, parse, to_text};
use crate::settings::{resolve_ai_provider, AppSettings};
use mongodb::bson::Document;
use serde_json::Value;

/// Has a request and an answer of its own.
const GEMINI: &str = "gemini";

pub struct Provider {
    pub id: String,
    pub name: String,
    /// Empty when the provider chooses.
    pub model: String,
}

#[derive(Clone, Copy)]
pub struct Question<'a> {
    pub database: &'a str,
    pub collection: &'a str,
    pub fields: &'a [String],
    /// Oldest first, and what the assistant said as [`Answer::said`].
    pub earlier: &'a [ChatTurn],
    pub prompt: &'a str,
    /// Whether the answer may be a script for the shell.
    pub script: bool,
}

#[derive(Debug)]
pub struct Answer {
    pub text: String,
    pub thoughts: Option<String>,
    pub query: Query,
    pub said: String,
}

/// Each as it can be typed.
#[derive(Clone, Debug, PartialEq)]
pub enum Query {
    Find { filter: String, sort: String },
    Pipeline(String),
    Script(String),
}

/// The providers that are set up.
pub fn providers(settings: &AppSettings) -> Vec<Provider> {
    let built_in = [
        ("anthropic", "Anthropic"),
        ("openai", "OpenAI"),
        (GEMINI, "Google Gemini"),
        ("claude-code", "Claude Code, on this computer"),
        ("codex", "Codex, on this computer"),
        ("cursor", "Cursor, on this computer"),
        ("antigravity", "Antigravity, on this computer"),
    ];
    let added = settings.ai_providers.iter().map(|provider| (provider.id.as_str(), provider.name.as_str()));
    let model = |id: &str| {
        if id == GEMINI {
            return (!settings.gemini_api_key.trim().is_empty()).then(|| settings.gemini_model.clone());
        }
        let provider = resolve_ai_provider(&chosen(settings, id)).ok()?;
        provider.validate().ok().map(|()| provider.model)
    };
    let all = built_in.into_iter().chain(added);
    all.filter_map(|(id, name)| Some(Provider { id: id.into(), name: name.into(), model: model(id)? })).collect()
}

fn chosen(settings: &AppSettings, id: &str) -> AppSettings {
    AppSettings { ai_provider: id.into(), ..settings.clone() }
}

/// Asks the provider with the id `provider`.
pub async fn ask(settings: &AppSettings, provider: &str, question: Question<'_>) -> Result<Answer, String> {
    let Question { database, collection, fields, earlier, prompt, script } = question;
    if prompt.trim().is_empty() {
        return Err("Describe the query you want in plain language.".into());
    }
    let system = if script { ai::mql_shell_system_prompt } else { ai::mql_system_prompt }(collection, fields);
    let system = ai::apply_custom_instructions(&system, &settings.ai_custom_instructions);
    if provider == GEMINI {
        let key = &settings.gemini_api_key;
        let model = Some(settings.gemini_model.trim()).filter(|model| !model.is_empty()).unwrap_or("gemini-1.5-flash");
        return read(ai::generate_gemini(key, model, &system, earlier, prompt, &[]).await?, script);
    }
    let provider = resolve_ai_provider(&chosen(settings, provider))?;
    provider.validate()?;
    let (key, model, name) = (&provider.api_key, &provider.model, &provider.name);
    let reply = match provider.kind {
        ProviderKind::OpenAiCompatible => {
            let to = provider.endpoint()?;
            ai::generate_openai_compatible(&to, key, model, name, &system, earlier, prompt, &[]).await?
        }
        ProviderKind::AnthropicCompatible => {
            let to = provider.endpoint()?;
            ai::generate_anthropic_compatible(&to, key, model, name, &system, earlier, prompt, &[]).await?
        }
        ProviderKind::LocalCli => {
            let note = ai::mcp_availability_note(McpReach::Off, None, None, Some(database), collection);
            let prompt = ai::combined_prompt(&(system + &note), earlier, prompt);
            ai::generate_local(&provider.command, &prompt, model, None).await?
        }
    };
    read(reply, script)
}

fn read(reply: AiReply, script: bool) -> Result<Answer, String> {
    let said: Value = serde_json::from_str(&reply.query).map_err(|e| e.to_string())?;
    let text = |name: &str| said[name].as_str().map(str::trim).filter(|text| !text.is_empty());
    let object = |name: &str| match &said[name] {
        Value::Null => Ok(None),
        value => parse(&value.to_string()).map(Some).map_err(|e| format!("The answer's {name} can't be used. {e}")),
    };
    let query = match said["queryType"].as_str() {
        None | Some("find") => {
            // Nothing typed finds everything.
            let typed = |part: Document| if part.is_empty() { String::new() } else { one_line(&part) };
            let filter = object("filter")?.ok_or(NO_QUERY)?;
            Query::Find { filter: typed(filter), sort: object("sort")?.map(typed).unwrap_or_default() }
        }
        Some("aggregate") => {
            let pipeline = Pipeline::read(&said["pipeline"].to_string())
                .map_err(|e| format!("The answer's pipeline can't be used. {e}"))?;
            if pipeline.0.is_empty() {
                return Err(NO_QUERY.into());
            }
            Query::Pipeline(typed(&pipeline))
        }
        Some("script") if script => Query::Script(text("script").ok_or(NO_QUERY)?.into()),
        _ => return Err(NO_QUERY.into()),
    };
    let thoughts: Vec<_> = [reply.thoughts, reply.notes].into_iter().flatten().collect();
    Ok(Answer {
        text: text("explanation").unwrap_or("Here is a query.").into(),
        thoughts: (!thoughts.is_empty()).then(|| thoughts.join("\n\n")),
        query,
        said: reply.query,
    })
}

const NO_QUERY: &str = "The answer has no query. Try to describe it in another way.";

fn typed(pipeline: &Pipeline) -> String {
    let stages = pipeline.0.iter().map(|stage| {
        let line = one_line(stage);
        let stage = if line.len() > 80 { to_text(stage).replace('\n', "\n  ") } else { line };
        format!("  {stage}")
    });
    format!("[\n{}\n]", stages.collect::<Vec<_>>().join(",\n"))
}
