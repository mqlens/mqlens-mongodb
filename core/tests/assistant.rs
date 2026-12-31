//! A stand-in for a provider, so nothing leaves this computer.
use mqlens_core::ai::ChatTurn;
use mqlens_core::ai_providers::{AiProvider, ProviderKind};
use mqlens_core::assistant::{ask, providers, Answer, Query, Question};
use mqlens_core::settings::AppSettings;
use serde_json::{json, Value};
use std::io::{Read, Write};
use std::net::TcpListener;
use std::thread::JoinHandle;

fn settings(base_url: String) -> AppSettings {
    AppSettings {
        ai_provider: "mine".into(),
        ai_custom_instructions: "Prefer short names.".into(),
        ai_providers: vec![AiProvider {
            id: "mine".into(),
            name: "Stand-in".into(),
            kind: ProviderKind::OpenAiCompatible,
            base_url,
            api_key: "fixture-key".into(),
            model: "small".into(),
            command: String::new(),
            models_command: String::new(),
        }],
        ..AppSettings::default()
    }
}

/// Answers one request with `text`, and gives back what it was asked.
fn stand_in(text: &str) -> (AppSettings, JoinHandle<Value>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let settings = settings(format!("http://{}/v1", listener.local_addr().unwrap()));
    let body = json!({ "choices": [{ "message": { "content": text } }] }).to_string();
    let asked = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let (mut read, mut chunk) = (Vec::new(), [0; 4096]);
        loop {
            let n = stream.read(&mut chunk).unwrap();
            read.extend_from_slice(&chunk[..n]);
            let text = String::from_utf8_lossy(&read);
            let sent = text.split_once("\r\n\r\n").map(|(_, body)| serde_json::from_str(body));
            if let Some(Ok(asked)) = sent {
                write!(stream, "HTTP/1.1 200 OK\r\ncontent-length: {}\r\n\r\n{body}", body.len()).unwrap();
                return asked;
            }
        }
    });
    (settings, asked)
}

fn question<'a>(prompt: &'a str, fields: &'a [String]) -> Question<'a> {
    Question { database: "shop", collection: "orders", fields, earlier: &[], prompt, script: false }
}

async fn answer(text: &str, script: bool) -> Result<Answer, String> {
    let (settings, asked) = stand_in(text);
    let answer = ask(&settings, "mine", Question { script, ..question("which?", &[]) }).await;
    asked.join().unwrap();
    answer
}

#[tokio::test]
async fn a_question_goes_with_the_names_of_the_fields_and_what_was_said() {
    let (settings, asked) = stand_in(r#"{"explanation":"All.","queryType":"find","filter":{"a":1}}"#);
    let earlier = [
        ChatTurn { role: "user".into(), content: "first?".into() },
        ChatTurn { role: "assistant".into(), content: "{}".into() },
    ];
    let fields = ["total".to_string(), "customer".to_string()];
    let question = Question { earlier: &earlier, ..question("and now?", &fields) };
    let answer = ask(&settings, "mine", question).await.unwrap();
    assert_eq!(answer.text, "All.");
    // What the provider is told it said, the next time.
    assert!(answer.said.contains(r#""filter":{"a":1}"#), "{}", answer.said);
    let asked = asked.join().unwrap();
    assert_eq!(asked["model"], "small");
    let messages = asked["messages"].as_array().unwrap();
    let system = messages[0]["content"].as_str().unwrap();
    for part in ["\"orders\"", "total, customer", "Prefer short names."] {
        assert!(system.contains(part), "{system}");
    }
    let said: Vec<_> = messages[1..].iter().map(|m| (m["role"].as_str().unwrap(), &m["content"])).collect();
    assert_eq!(said, [("user", &json!("first?")), ("assistant", &json!("{}")), ("user", &json!("and now?"))]);
}

#[tokio::test]
async fn an_answer_is_a_query_that_can_be_typed() {
    let find = r#"Notes first.
{"explanation":"Late.","queryType":"find","filter":{"at":{"$gte":{"$date":"2026-12-01T00:00:00Z"}}},"sort":{"z":-1,"a":1}}"#;
    let find = answer(find, false).await.unwrap();
    assert_eq!(find.thoughts.as_deref(), Some("Notes first."));
    // The order of a sort matters.
    let query = Query::Find {
        filter: "{ at: { $gte: ISODate(\"2026-12-01T00:00:00Z\") } }".into(),
        sort: "{ z: -1, a: 1 }".into(),
    };
    assert_eq!(find.query, query);

    let all = answer(r#"{"queryType":"find","filter":{},"sort":{}}"#, false).await.unwrap();
    assert_eq!(all.query, Query::Find { filter: String::new(), sort: String::new() });
    assert!(!all.text.is_empty());

    let stages = r#"{"explanation":"","queryType":"aggregate","pipeline":[{"$match":{"paid":true}},{"$limit":5}]}"#;
    let stages = answer(stages, false).await.unwrap();
    assert_eq!(stages.query, Query::Pipeline("[\n  { $match: { paid: true } },\n  { $limit: 5 }\n]".into()));

    let script = r#"{"explanation":"x","queryType":"script","script":"db.a.drop()"}"#;
    assert_eq!(answer(script, true).await.unwrap().query, Query::Script("db.a.drop()".into()));
}

#[tokio::test]
async fn an_answer_without_a_query_is_not_taken_for_one() {
    for text in [
        "I cannot do that.",
        r#"{"explanation":"Sorry."}"#,
        r#"{"queryType":"find","filter":[1]}"#,
        r#"{"queryType":"find"}"#,
        r#"{"queryType":"aggregate","pipeline":[]}"#,
        r#"{"queryType":"aggregate","pipeline":[{"$match":{},"$limit":1}]}"#,
        // Only the shell can run one.
        r#"{"queryType":"script","script":"db.a.drop()"}"#,
        r#"{"queryType":"delete","filter":{}}"#,
    ] {
        let answer = answer(text, false).await;
        assert!(answer.is_err(), "{text}: {answer:?}");
    }
    assert!(answer(r#"{"queryType":"script","script":" "}"#, true).await.is_err());
}

#[tokio::test]
async fn only_providers_that_can_be_asked_are_offered() {
    let mut settings = settings("https://ai.test/v1".into());
    let ids = |settings: &AppSettings| providers(settings).into_iter().map(|p| p.id).collect::<Vec<_>>();
    let local = ["claude-code", "codex", "cursor", "antigravity"];
    assert_eq!(ids(&settings), [&local[..], &["mine"]].concat());
    assert_eq!(providers(&settings)[4].name, "Stand-in");
    assert_eq!(providers(&settings)[4].model, "small");
    settings.gemini_api_key = "fixture-key".into();
    settings.openai_api_key = "fixture-key".into();
    settings.ai_providers[0].model.clear();
    assert_eq!(ids(&settings), [&["openai", "gemini"][..], &local].concat());

    let error = ask(&settings, "anthropic", question("which?", &[])).await.unwrap_err();
    assert!(error.contains("No Anthropic API key"), "{error}");
    let error = ask(&settings, "openai", question("  ", &[])).await.unwrap_err();
    assert!(error.contains("plain language"), "{error}");
}

#[cfg(unix)]
#[tokio::test]
async fn a_program_on_this_computer_can_answer() {
    let mut settings = settings(String::new());
    // It gives back what it was told, whose last object is the question.
    settings.local_commands.insert("codex".into(), "echo {prompt}".into());
    let prompt = r#"{"queryType":"find","filter":{"a":1}}"#;
    let answer = ask(&settings, "codex", question(prompt, &[])).await.unwrap();
    assert_eq!(answer.query, Query::Find { filter: "{ a: 1 }".into(), sort: String::new() });
    let told = answer.thoughts.unwrap();
    assert!(told.contains("`shop.orders`") && told.contains("switched off"), "{told}");
}
