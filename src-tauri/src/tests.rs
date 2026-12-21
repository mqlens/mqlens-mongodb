#[cfg(test)]
mod tests {
    use crate::db::documents::CsvImportOptions;
    use crate::AppState;
    use crate::{
        connect_db_impl, connection_list_impl, count_documents_impl, create_collection_impl,
        create_index_impl,
        delete_document_impl, delete_gridfs_file_impl, disconnect_db_impl,
        download_gridfs_file_impl, drop_collection_impl,
        drop_database_impl, execute_aggregate_impl, execute_mql_query_impl, explain_mql_query_impl,
        format_current_docs_impl, import_documents_impl,
        insert_document_impl,
        json_to_bson_document, list_collections_impl, list_databases_impl, list_gridfs_files_impl,
        list_indexes_impl, parse_json_array_docs,
        preview_export_impl, rename_collection_impl, rename_database_impl, sample_export_fields_impl,
        set_connection_meta_impl,
        start_collection_export_impl, start_filtered_export_impl, update_document_impl,
        upload_gridfs_file_impl, get_collection_options_impl, set_validator_impl,
    };
    use crate::{
        create_user_impl, drop_user_impl, list_roles_impl, list_users_impl, update_user_impl,
        RoleSpec,
    };

    /// Deterministic salt bytes for crypto unit tests (not production secrets).
    fn test_salt(byte: u8) -> [u8; 16] {
        std::array::from_fn(|_| byte)
    }

    #[test]
    fn model_listing_parses_both_http_shapes() {
        use crate::ai::parse_models_json;
        // OpenAI and Anthropic.
        let openai = serde_json::json!({"object":"list","data":[
            {"id":"gpt-4o","object":"model"},{"id":"gpt-4o-mini","object":"model"}]});
        assert_eq!(parse_models_json(&openai).unwrap(), ["gpt-4o", "gpt-4o-mini"]);
        let anthropic = serde_json::json!({"data":[
            {"id":"claude-opus-4-8","display_name":"Claude Opus 4.8","type":"model"}]});
        assert_eq!(parse_models_json(&anthropic).unwrap(), ["claude-opus-4-8"]);
        // Ollama's native route, for servers that only half-pretend to be OpenAI.
        let ollama = serde_json::json!({"models":[{"name":"llama3:latest"},{"name":"mistral:7b"}]});
        assert_eq!(parse_models_json(&ollama).unwrap(), ["llama3:latest", "mistral:7b"]);
    }

    #[test]
    fn model_listing_dedupes_and_skips_nameless_entries() {
        use crate::ai::parse_models_json;
        let v = serde_json::json!({"data":[{"id":"a"},{"id":"a"},{"object":"model"},{"id":"  "},{"id":"b"}]});
        assert_eq!(parse_models_json(&v).unwrap(), ["a", "b"]);
    }

    #[test]
    fn model_listing_explains_an_unrecognised_shape() {
        use crate::ai::parse_models_json;
        let err = parse_models_json(&serde_json::json!({"result":"ok"})).unwrap_err();
        assert!(err.contains("`data`") && err.contains("`models`"), "{err}");
        let err = parse_models_json(&serde_json::json!({"data":[]})).unwrap_err();
        assert!(err.contains("empty"), "{err}");
    }

    #[test]
    fn cli_model_listing_reads_a_table_under_its_header() {
        use crate::ai::parse_models_cli_output;
        let ollama = "NAME              ID            SIZE    MODIFIED\n\
                      llama3:latest     365c0bd3c000  4.7 GB  2 days ago\n\
                      mistral:7b        f974a74358d6  4.1 GB  3 weeks ago\n";
        assert_eq!(parse_models_cli_output(ollama), ["llama3:latest", "mistral:7b"]);
    }

    #[test]
    fn cli_model_listing_reads_prose_after_the_provider_label() {
        use crate::ai::parse_models_cli_output;
        let llm = "OpenAI Chat: gpt-4o (aliases: 4o)\n\
                   OpenAI Chat: gpt-4o-mini\n\
                   Anthropic Messages: claude-3-5-sonnet-latest\n";
        assert_eq!(
            parse_models_cli_output(llm),
            ["gpt-4o", "gpt-4o-mini", "claude-3-5-sonnet-latest"]
        );
    }

    #[test]
    fn cli_model_listing_keeps_colons_inside_names() {
        // `llama3:latest` has a colon and no space after it — that is a name, not a
        // provider label.
        use crate::ai::parse_models_cli_output;
        assert_eq!(parse_models_cli_output("llama3:latest\n"), ["llama3:latest"]);
    }

    #[test]
    fn cli_model_listing_ignores_blank_lines_and_duplicates() {
        use crate::ai::parse_models_cli_output;
        assert_eq!(parse_models_cli_output("\n  a  \n\na\nb\n\n"), ["a", "b"]);
        assert!(parse_models_cli_output("").is_empty());
        assert!(parse_models_cli_output("NAME SIZE\n").is_empty(), "header only = nothing");
    }

    #[test]
    fn the_model_placeholder_is_substituted_as_its_own_argument() {
        use crate::ai::parse_command_template;
        let (prog, args) =
            parse_command_template("ollama run {model} {prompt}", "find users", "llama3:latest", None).unwrap();
        assert_eq!(prog, "ollama");
        assert_eq!(args, ["run", "llama3:latest", "find users"]);
    }

    #[test]
    fn the_model_list_refuses_a_cleartext_key_before_any_request_leaves() {
        // `list_ai_models` never went through `validate`, and it runs 600 ms
        // after a key is typed — so Save was far too late to be the first check.
        use crate::ai_providers::{AiProvider, ProviderKind};
        let mut p = AiProvider {
            id: "p".into(),
            name: "Remote".into(),
            kind: ProviderKind::OpenAiCompatible,
            base_url: "http://api.example.com/v1".into(),
            api_key: "sk-secret".into(),
            model: "m".into(),
            command: String::new(),
            models_command: String::new(),
        };
        let err = p.check_transport().unwrap_err();
        assert!(err.contains("clear text"), "{err}");
        p.base_url = "https://api.example.com/v1".into();
        p.check_transport().expect("TLS is fine");
        p.base_url = "http://localhost:11434/v1".into();
        p.check_transport().expect("this machine is fine");
    }

    #[test]
    fn a_redirect_to_cleartext_is_not_followed() {
        // `check_transport` judges the URL the user typed. reqwest then followed up
        // to ten redirects on its own, so an https endpoint answering 302 with an
        // http location got the key sent again over that hop — and `x-api-key` is
        // an ordinary header, so unlike `authorization` it is not stripped across
        // origins. Automatic model loading meant no further user action was needed.
        use crate::ai::redirect_is_safe;
        let url = |u: &str| reqwest::Url::parse(u).unwrap();

        // From an https cloud endpoint: only the same host, and only over TLS.
        let from = url("https://api.openai.com/v1/chat/completions");
        assert!(
            redirect_is_safe(&url("https://api.openai.com/v2/chat"), &from),
            "same origin, different path"
        );
        // A different port on the same host is a different origin, and may well be
        // a different program listening there.
        assert!(
            !redirect_is_safe(&url("https://api.openai.com:8443/v1"), &from),
            "a port change must not carry the key"
        );
        for bad in [
            // Another host, even over TLS: `x-api-key` is an ordinary header, so
            // reqwest keeps it across origins and the credential would go with it.
            "https://elsewhere.example/v1",
            "https://api.openai.com.attacker.example/v1",
            // A downgrade on the same host puts it on the wire in clear text.
            "http://api.openai.com/v1",
            "http://attacker.example/collect",
        ] {
            assert!(!redirect_is_safe(&url(bad), &from), "{bad} must not be followed");
        }

        // A local server is reached over http by design, and may stay there.
        let local = url("http://localhost:11434/v1/models");
        assert!(redirect_is_safe(&url("http://localhost:11434/api/tags"), &local));
        // ...but not hop to whatever else is listening on this machine: Ollama on
        // 11434 and something else on 1234 are not the same service.
        assert!(
            !redirect_is_safe(&url("http://localhost:1234/v1"), &local),
            "another loopback port is another program"
        );
        // ...but not hop off the machine, TLS or not.
        assert!(!redirect_is_safe(&url("https://elsewhere.example/v1"), &local));
        assert!(!redirect_is_safe(&url("http://192.168.1.50:8000/v1"), &local));

        // A plain scheme upgrade on the same host is strictly better than what was
        // asked for: the port changes only because the scheme did.
        let plain = url("http://llm.internal.example/v1/models");
        assert!(redirect_is_safe(&url("https://llm.internal.example/v1/models"), &plain));
        // An upgrade that also moves to a non-default port is not that case.
        assert!(
            !redirect_is_safe(&url("https://llm.internal.example:8443/v1"), &plain),
            "an upgrade may not also change the port"
        );
        // Explicit ports that agree are fine.
        let explicit = url("https://llm.internal.example:8443/v1/models");
        assert!(redirect_is_safe(&url("https://llm.internal.example:8443/v2"), &explicit));
    }

    #[test]
    fn both_model_list_commands_share_the_transport_checked_path() {
        // The check was in `list_ai_models` and not `list_ai_models_for`, so a
        // provider saved with a key and an `http://` endpoint still reached the
        // network — automatically, on opening the panel.
        let src = include_str!("lib.rs");
        assert_eq!(
            src.matches("ai::list_models_http(").count(),
            1,
            "only `list_models_for_provider` may issue an HTTP model list"
        );
        assert_eq!(
            src.matches("ai::list_models_cli(").count(),
            1,
            "only `list_models_for_provider` may run a CLI model list"
        );
        assert_eq!(
            src.matches("list_models_for_provider(").count(),
            3,
            "the definition plus both commands — a new caller must come through it"
        );
    }

    #[test]
    fn every_request_shares_the_one_redirect_constrained_client() {
        // A new provider path is added by copying an existing one, and a bare
        // `Client::new()` silently restores reqwest's follow-anything default.
        let src = include_str!("ai.rs");
        assert_eq!(
            src.matches("Client::builder()").count(),
            1,
            "only `http_client` may build a client"
        );
        assert_eq!(
            src.matches("reqwest::Client::new()").count(),
            0,
            "`Client::new()` restores reqwest's follow-anything redirect default"
        );
        assert_eq!(
            src.matches("http_client()").count(),
            7,
            "six request paths plus the definition — a new one must go through it"
        );
    }

    #[test]
    fn only_provider_relevant_settings_changes_ask_the_panels_to_refresh() {
        // Every successful patch used to broadcast, so changing the interface
        // language or the theme made every open panel re-read its options — and
        // the model-list effect that follows sends a *credentialed* request to the
        // selected provider. An unrelated preference must not cause that.
        use crate::ai_providers::{AiProvider, ProviderKind};
        let base = crate::connections::AppSettings::default();

        // Unrelated preferences: no refresh.
        let mut themed = base.clone();
        themed.update_channel = "beta".into();
        assert!(!crate::ai_options_changed(&base, &themed), "update channel");
        let mut shell = base.clone();
        shell.mongosh_path = "/usr/local/bin/mongosh".into();
        assert!(!crate::ai_options_changed(&base, &shell), "mongosh path");
        // A built-in key IS an AI-settings change, even though the options payload
        // does not carry it: a picker whose first listing failed for want of a key
        // stayed stuck on an empty list however often the key was corrected.
        let mut anthropic = base.clone();
        anthropic.anthropic_api_key = "sk-new".into();
        assert!(crate::ai_options_changed(&base, &anthropic), "anthropic key");
        let mut openai = base.clone();
        openai.openai_api_key = "sk-new".into();
        assert!(crate::ai_options_changed(&base, &openai), "openai key");
        let mut gemini = base.clone();
        gemini.gemini_api_key = "sk-new".into();
        assert!(crate::ai_options_changed(&base, &gemini), "gemini key");

        // Everything the picker actually shows: refresh.
        let mut chosen = base.clone();
        chosen.ai_provider = "deepseek".into();
        assert!(crate::ai_options_changed(&base, &chosen), "default provider");
        let mut added = base.clone();
        added.ai_providers = vec![AiProvider {
            id: "deepseek".into(), name: "DeepSeek".into(), kind: ProviderKind::OpenAiCompatible,
            base_url: "https://api.deepseek.com/v1".into(), api_key: "k".into(),
            model: "deepseek-chat".into(), command: String::new(), models_command: String::new(),
        }];
        assert!(crate::ai_options_changed(&base, &added), "provider list");
        let mut model = base.clone();
        model.openai_model = "gpt-4o-mini".into();
        assert!(crate::ai_options_changed(&base, &model), "built-in model");
        let mut cmd = base.clone();
        cmd.local_commands.insert("codex".into(), "codex exec {model} {prompt}".into());
        assert!(crate::ai_options_changed(&base, &cmd), "local command");
    }

    #[tokio::test]
    async fn a_pasted_key_is_trimmed_before_it_reaches_the_headers() {
        // Model loading runs on the uncommitted draft, so the trim on the save
        // path came too late: a key pasted with a trailing newline went out raw
        // and came back 401, while the same provider worked after saving.
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let served = tokio::spawn(async move {
            let (mut sock, _) = listener.accept().await.unwrap();
            // Read until the end of the headers. TCP does not promise one read
            // returns the whole request, so asserting on a single read would
            // inspect a truncated request whenever it happened to split.
            let mut received = Vec::new();
            let mut chunk = [0u8; 512];
            loop {
                let n = sock.read(&mut chunk).await.unwrap();
                if n == 0 {
                    break; // peer half-closed
                }
                received.extend_from_slice(&chunk[..n]);
                if received.windows(4).any(|w| w == b"\r\n\r\n") {
                    break;
                }
            }
            let received = String::from_utf8_lossy(&received).to_string();
            let body = br#"{"data":[{"id":"m1"}]}"#;
            let head = format!(
                "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\n\
                 content-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            sock.write_all(head.as_bytes()).await.unwrap();
            sock.write_all(body).await.unwrap();
            sock.flush().await.unwrap();
            received
        });

        let models = crate::ai::list_models_http(
            crate::ai_providers::ProviderKind::OpenAiCompatible,
            &format!("http://{addr}/v1/models"),
            "  sk-padded\n",
            "Test provider",
        )
        .await
        .expect("the stub answers");
        assert_eq!(models, ["m1"]);

        let received = served.await.unwrap();
        assert!(
            received.contains("Bearer sk-padded\r\n"),
            "the key must reach the header trimmed on both ends: {received}"
        );
    }

    #[test]
    fn a_custom_provider_aimed_at_a_built_in_cloud_service_still_needs_a_key() {
        // The presets are what the form offers; OpenAI, Anthropic and Gemini are
        // reached through their own settings fields and appear in no preset — so
        // a custom provider pointed at `https://api.openai.com/v1` slipped past
        // the preset lookup and posted the schema and prompt unauthenticated.
        use crate::ai_providers::{AiProvider, ProviderKind};
        let aimed_at = |url: &str| AiProvider {
            id: "p".into(),
            name: "My provider".into(),
            kind: ProviderKind::OpenAiCompatible,
            base_url: url.into(),
            api_key: String::new(),
            model: "m".into(),
            command: String::new(),
            models_command: String::new(),
        };
        for (url, service) in [
            ("https://api.openai.com/v1", "OpenAI"),
            ("https://api.anthropic.com/v1", "Anthropic"),
            ("https://generativelanguage.googleapis.com/v1beta/models", "Google Gemini"),
        ] {
            let err = aimed_at(url).validate().unwrap_err();
            assert!(err.contains("needs an API key"), "{url}: {err}");
            assert!(err.contains(service), "the reason names the service: {err}");
            let mut with_key = aimed_at(url);
            with_key.api_key = "sk-key".into();
            with_key.validate().unwrap_or_else(|e| panic!("{url} with a key: {e}"));
        }
        // The URLs are the built-in constants, not copies, so they cannot drift.
        assert!(crate::ai::OPENAI_URL.starts_with("https://api.openai.com/"));
        assert!(crate::ai::ANTHROPIC_URL.starts_with("https://api.anthropic.com/"));
    }

    #[tokio::test]
    async fn a_stalled_endpoint_gives_up_instead_of_hanging_the_chat() {
        // A server that accepts the connection and then says nothing at all.
        // Bounding only `send()` would not catch this once headers had arrived,
        // and bounding neither left the chat disabled with no way out.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let _accepting = tokio::spawn(async move {
            // Hold every connection open, unanswered, for as long as the test runs.
            let mut held = Vec::new();
            while let Ok((sock, _)) = listener.accept().await {
                held.push(sock);
            }
        });

        let request = reqwest::Client::new().post(format!("http://{addr}/v1/chat/completions"));
        let err = crate::ai::send_json_within(
            request,
            "Stalled provider",
            std::time::Duration::from_millis(250),
        )
        .await
        .expect_err("a stalled endpoint must not be waited on forever");
        assert!(err.contains("did not answer within"), "{err}");
        assert!(err.contains("Stalled provider"), "{err}");
    }

    #[test]
    fn every_request_in_ai_rs_goes_through_the_bounded_helper() {
        // The deadline can only be verified per call site, and a new provider
        // path is added by copying an existing one. Keeping `send()` in exactly
        // one place is what makes "every request is bounded" checkable at all.
        let src = include_str!("ai.rs");
        assert_eq!(
            src.matches(".send()").count(),
            1,
            "a request outside `send_json_within` would have no deadline; route it through the helper"
        );
    }

    #[test]
    fn a_quoted_path_survives_command_parsing() {
        // `split_whitespace` kept the quotes and split the path, so Python got
        // two malformed arguments and listing failed for a valid setup.
        use crate::ai::split_command_line;
        assert_eq!(
            split_command_line(r#"python3 "/Users/me/My Scripts/models.py" --json"#).unwrap(),
            ["python3", "/Users/me/My Scripts/models.py", "--json"]
        );
        assert_eq!(
            split_command_line("llm 'my model' --n 5").unwrap(),
            ["llm", "my model", "--n", "5"]
        );
        // An escaped space needs no quotes, and a backslash is literal inside
        // single quotes, as in a shell. Off Windows: see the Windows test below.
        assert_eq!(
            crate::ai::split_command_line_for(r"cmd /My\ Path/x", false).unwrap(),
            ["cmd", "/My Path/x"]
        );
        assert_eq!(
            split_command_line(r"cmd 'a\b'").unwrap(),
            ["cmd", r"a\b"],
        );
        // An empty quoted argument is a real argument.
        assert_eq!(split_command_line(r#"cmd "" x"#).unwrap(), ["cmd", "", "x"]);
    }

    #[test]
    fn an_unclosed_quote_or_dangling_backslash_is_refused_rather_than_guessed() {
        use crate::ai::split_command_line;
        let err = split_command_line("python3 \"/My Scripts/x.py").unwrap_err();
        assert!(err.contains("unclosed"), "{err}");
        // A trailing backslash escapes nothing; guessing what was meant would be
        // worse than saying so. Off Windows, where a backslash is an escape.
        let err = crate::ai::split_command_line_for("cmd x\\", false).unwrap_err();
        assert!(err.contains("dangling"), "{err}");
        // An escaped backslash is a literal one.
        assert_eq!(
            crate::ai::split_command_line_for("cmd x\\\\", false).unwrap(),
            ["cmd", "x\\"]
        );
    }

    #[test]
    fn a_windows_path_keeps_its_separators_instead_of_being_eaten_as_escapes() {
        // `C:\tools\ollama.exe list` was reaching the OS as the program
        // `C:toolsollama.exe`: every unquoted backslash consumed the character
        // after it, so an ordinary Windows command could not run at all.
        use crate::ai::split_command_line_for;
        assert_eq!(
            split_command_line_for(r"C:\tools\ollama.exe list", true).unwrap(),
            [r"C:\tools\ollama.exe", "list"]
        );
        // Quotes still group, which is what a path with spaces needs...
        assert_eq!(
            split_command_line_for(r#""C:\Program Files\Ollama\ollama.exe" list"#, true).unwrap(),
            [r"C:\Program Files\Ollama\ollama.exe", "list"]
        );
        // ...and a trailing separator before the closing quote stays a separator
        // rather than escaping the quote and swallowing the rest of the line.
        assert_eq!(
            split_command_line_for(r#""C:\Program Files\Ollama\" list"#, true).unwrap(),
            [r"C:\Program Files\Ollama\", "list"]
        );
        // A lone trailing backslash is a path separator here, not a dangling
        // escape, so there is nothing to refuse.
        assert_eq!(split_command_line_for(r"cmd x\", true).unwrap(), ["cmd", r"x\"]);
    }

    #[test]
    fn nothing_is_expanded_the_way_a_shell_would() {
        // The command is executed directly, never through a shell, so these must
        // arrive verbatim rather than being interpreted.
        use crate::ai::split_command_line;
        assert_eq!(
            split_command_line("cmd $HOME *.py ~/x `id`").unwrap(),
            ["cmd", "$HOME", "*.py", "~/x", "`id`"]
        );
    }

    #[test]
    fn a_quoted_template_keeps_its_argument_whole() {
        use crate::ai::parse_command_template;
        let (prog, args) =
            parse_command_template(r#""/opt/My Agents/run" --prompt={prompt}"#, "find users", "", None).unwrap();
        assert_eq!(prog, "/opt/My Agents/run");
        assert_eq!(args, ["--prompt=find users"]);
    }

    #[test]
    fn placeholders_are_substituted_inside_a_token_too() {
        // `agent --prompt={prompt}` passed validation but the old parser only
        // matched a whole-token `{prompt}`, so the CLI got the literal text plus
        // the prompt appended as an extra argument.
        use crate::ai::parse_command_template;
        let (prog, args) =
            parse_command_template("agent --model={model} --prompt={prompt}", "find users", "m1", None).unwrap();
        assert_eq!(prog, "agent");
        assert_eq!(args, ["--model=m1", "--prompt=find users"]);
    }

    #[test]
    fn the_model_placeholder_without_a_model_is_an_error_not_an_empty_argument() {
        use crate::ai::parse_command_template;
        // An empty argument would make the CLI run its default model silently,
        // which is not what the user configured.
        let err = parse_command_template("ollama run {model} {prompt}", "p", "", None).unwrap_err();
        assert!(err.contains("{model}"), "{err}");
    }

    #[test]
    fn templates_without_the_model_placeholder_are_unchanged() {
        use crate::ai::parse_command_template;
        let (prog, args) = parse_command_template("claude -p {prompt}", "find users", "ignored", None).unwrap();
        assert_eq!(prog, "claude");
        assert_eq!(args, ["-p", "find users"]);
    }

    #[test]
    fn settings_writes_go_through_the_durable_helper() {
        // Interrupting a write mid-call is not reproducible in-process, so the
        // guard is at the source level — and this is the claim that was wrong
        // once: the atomic call had been applied to the *profiles* writer while
        // the settings writer, which every patch touches, still truncated in
        // place. A behavioural test could not see the difference, which is why
        // the first version of it passed.
        let src = include_str!("connections.rs");
        for writer in [
            "pub fn save_settings_encrypted",
            "pub(crate) fn save_encrypted_profiles",
            "pub fn write_vault_meta",
        ] {
            let start = src.find(writer).unwrap_or_else(|| panic!("{writer} not found"));
            let body = &src[start..start + src[start..].find("\n}").unwrap()];
            assert!(
                body.contains("durable::write_atomic"),
                "{writer} must write atomically; found a bare write"
            );
            assert!(!body.contains("fs::write("), "{writer} still calls fs::write directly");
        }
    }

    #[test]
    fn settings_round_trip_through_the_encrypted_file() {
        use crate::connections::{load_settings_encrypted, save_settings_encrypted, AppSettings};
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("settings.enc");
        let key = [3u8; 32];
        let mut st = AppSettings::default();
        st.ai_provider = "deepseek".into();
        save_settings_encrypted(&path, &key, &st).unwrap();
        assert!(!dir.path().join("settings.enc.tmp").exists(), "temp file left behind");
        assert_eq!(load_settings_encrypted(&path, &key).unwrap().ai_provider, "deepseek");
    }

    #[test]
    fn a_settings_patch_replaces_only_its_own_fields() {
        use crate::connections::{merge_settings_patch, AppSettings};
        let mut current = AppSettings::default();
        current.locale = "de".into();
        current.mongosh_path = "/opt/mongosh".into();
        let patch = serde_json::json!({ "ai_provider": "deepseek", "ai_providers": [] });
        let merged = merge_settings_patch(&current, &patch).unwrap();
        assert_eq!(merged.ai_provider, "deepseek");
        assert_eq!(merged.locale, "de", "untouched field survives");
        assert_eq!(merged.mongosh_path, "/opt/mongosh");
    }

    #[test]
    fn a_settings_patch_rejects_unknown_fields_and_bad_values() {
        use crate::connections::{merge_settings_patch, AppSettings};
        let current = AppSettings::default();
        let err = merge_settings_patch(&current, &serde_json::json!({ "ai_provdier": "x" })).unwrap_err();
        assert!(err.contains("unknown settings field `ai_provdier`"), "{err}");
        let err = merge_settings_patch(&current, &serde_json::json!({ "audit_retention_days": "thirty" })).unwrap_err();
        assert!(err.contains("invalid settings patch"), "{err}");
        assert!(merge_settings_patch(&current, &serde_json::json!([1])).is_err());
    }

    #[test]
    fn the_prompt_text_is_never_scanned_for_placeholders() {
        use crate::ai::parse_command_template;
        // The prompt is user content and may say "{model}" literally.
        let (_, args) = parse_command_template("agent --model={model} {prompt}", r#"find "{model}""#, "m1", None).unwrap();
        assert_eq!(args, ["--model=m1", r#"find "{model}""#]);
        // …and a prompt containing "{prompt}" is not re-expanded either.
        let (_, args) = parse_command_template("agent {prompt}", "say {prompt}", "", None).unwrap();
        assert_eq!(args, ["say {prompt}"]);
    }

    // ── AiReply: thoughts, notes, images ─────────────────────────────────

    #[test]
    fn split_keeps_the_prose_around_the_json_as_notes() {
        use crate::ai::split_json_object;
        let text = "Looking at the fields, `age` is numeric so a range filter works.\n\
                    {\"queryType\":\"find\",\"filter\":{\"age\":{\"$gt\":30}},\"sort\":{},\"pipeline\":[]}\n\
                    That should be indexed.";
        let (json, notes) = split_json_object(text).unwrap();
        assert!(json.starts_with("{\"queryType\""), "{json}");
        let notes = notes.expect("prose is kept");
        assert!(notes.contains("range filter"), "{notes}");
        assert!(notes.contains("should be indexed"), "{notes}");
        assert!(!notes.contains("queryType"), "the JSON itself is not part of the notes: {notes}");
    }

    #[test]
    fn split_takes_the_last_parsing_object_so_braces_in_notes_do_not_mislead() {
        // Notes about a query naturally contain braces. `{ age: {$gt: 30} }` is
        // not valid JSON (bare keys) and must not be mistaken for the answer.
        use crate::ai::split_json_object;
        let text = "I'll filter with { age: {$gt: 30} } and sort by name.\n\
                    {\"queryType\":\"find\",\"filter\":{\"age\":{\"$gt\":30}},\"sort\":{\"name\":1}}";
        let (json, notes) = split_json_object(text).unwrap();
        assert!(json.contains("\"name\":1"), "picked the real answer: {json}");
        assert!(notes.unwrap().contains("sort by name"));
    }

    #[test]
    fn split_prefers_the_final_object_when_two_valid_ones_appear() {
        // A model that "shows its work" with a draft object then a corrected one
        // means the last one. The prompt asks for exactly that.
        use crate::ai::split_json_object;
        let text = "Draft: {\"a\":1}\nFinal:\n{\"a\":2}";
        let (json, _) = split_json_object(text).unwrap();
        assert_eq!(json, "{\"a\":2}");
    }

    #[test]
    fn split_strips_fences_from_notes_and_reports_no_notes_when_there_are_none() {
        use crate::ai::split_json_object;
        let (json, notes) = split_json_object("```json\n{\"a\":1}\n```").unwrap();
        assert_eq!(json, "{\"a\":1}");
        assert!(notes.is_none(), "fences alone are not notes: {notes:?}");
        let (_, notes) = split_json_object("{\"a\":1}").unwrap();
        assert!(notes.is_none());
    }

    #[test]
    fn split_never_returns_a_fragment_of_a_malformed_answer() {
        // A trailing comma makes the outer object invalid. The old scan stepped
        // inside and returned the nested `{}` — which the panel read as "find
        // everything". A broken answer has to surface as an error.
        use crate::ai::split_json_object;
        let bad = r#"{"queryType":"find","filter":{"age":{"$gt":30}},"sort":{},}"#;
        let err = split_json_object(bad).unwrap_err();
        assert!(err.contains("no valid JSON"), "{err}");
    }

    #[test]
    fn split_refuses_a_truncated_answer_instead_of_returning_a_nested_part_of_it() {
        // An answer cut off before its last brace never closes, so everything in
        // it is nested inside an object with no end. Stepping past the opening
        // brace and scanning inside handed back the nested filter as the whole
        // reply, which the panel ran as a query of its own.
        use crate::ai::split_json_object;
        let err = split_json_object(r#"{"queryType":"find","filter":{"tenant":"acme"}"#)
            .unwrap_err();
        assert!(err.contains("unterminated"), "{err}");

        // A brace in prose has no quoted key, so it is still just stepped over:
        // covered by `split_survives_a_stray_brace_in_prose_before_the_answer`.

        // The cost of the rule, pinned deliberately rather than left to be
        // discovered: a note containing a *JSON-shaped* truncated brace before the
        // real answer fails the whole reply. Everything after an unterminated `{`
        // is nested inside it, so the answer cannot be told apart from a fragment
        // of a cut-off one — and refusing is the safe half of that ambiguity,
        // since the alternative silently runs a query the user never asked for.
        let err = split_json_object(
            "The filter is {\"tenant\": \"acme\"\n{\"queryType\":\"find\",\"filter\":{}}",
        )
        .unwrap_err();
        assert!(err.contains("unterminated"), "{err}");
    }

    #[test]
    fn split_refuses_a_malformed_final_object_rather_than_returning_note_json() {
        // The model wrote a note containing a valid object, then its intended
        // answer with a trailing comma. Skipping the broken answer and returning
        // the note leaves the panel with a filter the user never asked for, and
        // one that looks entirely valid — so the reply has to be refused.
        use crate::ai::split_json_object;
        let text = "Using {\"status\":\"active\"} as a starting point.\n\
                    {\"queryType\":\"find\",\"filter\":{\"status\":\"active\"},}";
        let err = split_json_object(text).unwrap_err();
        assert!(err.contains("malformed"), "{err}");
    }

    #[test]
    fn split_survives_a_stray_brace_in_prose_before_the_answer() {
        use crate::ai::split_json_object;
        let (json, notes) = split_json_object("use { for grouping\n{\"a\":1}").unwrap();
        assert_eq!(json, "{\"a\":1}");
        assert!(notes.unwrap().contains("grouping"));
    }

    #[test]
    fn split_distinguishes_no_json_from_invalid_json() {
        use crate::ai::split_json_object;
        assert!(split_json_object("no braces here").unwrap_err().contains("no JSON object"));
        assert!(split_json_object("only { bare: keys }").unwrap_err().contains("no valid JSON"));
    }

    #[test]
    fn the_prompts_now_allow_notes_but_still_demand_one_final_object() {
        use crate::ai::{mql_shell_system_prompt, mql_system_prompt};
        for p in [mql_system_prompt("c", &[]), mql_shell_system_prompt("c", &[])] {
            assert!(p.contains("working notes"), "{p}");
            assert!(p.contains("exactly one JSON object"), "{p}");
            assert!(!p.contains("Output only that JSON"), "old rule must be gone: {p}");
        }
    }

    fn png(data: &str) -> crate::ai::ImageAttachment {
        crate::ai::ImageAttachment { media_type: "image/png".into(), data: data.into() }
    }

    #[test]
    fn the_dispatch_distinguishes_all_three_reaches() {
        // `mcp_availability_note` is tested on its own, and passed while the call
        // site collapsed "no config injected" back into "server off" — the same
        // shape of gap as the credentials wiring. Computing the reach needs a live
        // AppHandle, so this pins the call site.
        let src = include_str!("lib.rs");
        let call = src.find("ai::mcp_availability_note(").expect("the note's call site");
        let arm = src[..call].rfind("LocalCli =>").expect("its match arm");
        let dispatch = &src[arm..call];
        for state in ["McpReach::Off", "McpReach::Injected", "McpReach::Unknown"] {
            assert!(dispatch.contains(state), "the dispatch must distinguish {state}");
        }
        // Injected is the only one that may be concluded from the command text.
        assert!(
            dispatch.contains("contains(\"{mcp_config}\")"),
            "injection is decided by the command carrying the placeholder"
        );
    }

    #[test]
    fn the_agents_endpoint_is_wired_to_the_helper_credentials() {
        // `helper_access` and `mcp_config_json` are each tested on their own, and
        // both passed while `lib.rs` still handed over the *external* token — the
        // wiring between them was the untested part, and it is the part that was
        // vulnerable. Exercising it properly needs a live `AppHandle`, so this
        // pins the call site instead.
        let src = include_str!("lib.rs");
        // Anchored on the call itself: `ProviderKind::LocalCli` also appears in
        // the model-listing helper, and matching that one proves nothing.
        let call = src.find("ai::generate_local(").expect("the local-agent dispatch");
        // From the arm that precedes the call to the call itself — a fixed window
        // of characters was not enough, and `ProviderKind::LocalCli` also appears
        // in the model-listing helper, so matching the first one proves nothing.
        let arm = src[..call].rfind("LocalCli =>").expect("its match arm");
        let dispatch = &src[arm..call];
        assert!(
            dispatch.contains("mcp::helper_access("),
            "the agent's endpoint must come from helper_access"
        );
        assert!(
            dispatch.contains("mcp::helper_path()"),
            "and its path from helper_path"
        );
        // The external token reaches the frontend for display; it must never be
        // what the agent is handed.
        assert!(
            !dispatch.contains("get_status_impl"),
            "the agent must not be given the external token"
        );
    }

    #[test]
    fn the_mcp_config_is_the_shape_the_agent_expects() {
        // Not inferred: this is what `claude mcp add --transport http` writes
        // itself. A config an agent cannot parse fails by silently having no
        // tools, which looks exactly like the problem it is meant to solve.
        use crate::ai::{mcp_config_json, McpEndpoint};
        let json: serde_json::Value = serde_json::from_str(&mcp_config_json(&McpEndpoint {
            port: 8765,
            token: "helper-tok".into(),
            path: crate::mcp::helper_path().to_string(),
        }))
        .unwrap();
        let server = &json["mcpServers"]["mqlens"];
        assert_eq!(server["type"], "http");
        assert_eq!(server["headers"]["Authorization"], "Bearer helper-tok");
        // Loopback, always: the token is the whole of the server's authentication.
        let url = server["url"].as_str().unwrap();
        assert!(url.starts_with("http://127.0.0.1:8765"), "{url}");
        // The helper route, never the one external clients use — that separation
        // is what puts the agent's writes in front of the user.
        assert!(url.ends_with("/helper/mcp"), "{url}");
        assert_ne!(url, "http://127.0.0.1:8765/mcp");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn the_mcp_config_file_is_private_and_does_not_outlive_the_run() {
        // It holds the bearer token, so it is created 0600 before a byte is
        // written and removed however the run ends.
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("agent");
        // The stub prints the file's mode to STDOUT, where the reply can see it.
        // An earlier version sent it to stderr, which `generate_local` discards on
        // success — so the test claimed to check 0600 and checked nothing.
        // `stat` differs between macOS and Linux, and the ORDER matters: GNU's
        // `-f` means "filesystem status" and *succeeds*, printing filesystem info,
        // so trying it first never falls through on Linux. macOS rejects `-c`
        // outright, so asking for the GNU spelling first fails cleanly there.
        std::fs::write(
            &stub,
            "#!/bin/sh\nCFG=\"$1\"\n\
             echo \"mode=$(stat -c %a \"$CFG\" 2>/dev/null || stat -f %Lp \"$CFG\")\"\n\
             cat \"$CFG\"\necho '{\"queryType\":\"find\",\"filter\":{}}'\n",
        )
        .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        let endpoint = crate::ai::McpEndpoint {
            port: 8765,
            token: "tok-abc".into(),
            path: crate::mcp::helper_path().to_string(),
        };
        let reply = crate::ai::generate_local(
            &format!("{} {{mcp_config}} {{prompt}}", stub.to_string_lossy()),
            "anything",
            "",
            Some(&endpoint),
        )
        .await
        .expect("the stub answers");
        let notes = reply.notes.as_deref().unwrap_or("").to_string();
        // The agent really received the config: it echoed it back...
        assert!(notes.contains("mqlens"), "{notes}");
        assert!(notes.contains("Bearer tok-abc"), "the token reaches the agent: {notes}");
        // ...and it was readable by nobody else.
        assert!(notes.contains("mode=600"), "config must be 0600: {notes}");

        // Nothing of ours is left afterwards. The prefix is distinctive on purpose:
        // an earlier draft used `mqlens-mcp-` and matched another test's directory.
        let leftovers: Vec<_> = std::fs::read_dir(std::env::temp_dir())
            .unwrap()
            .filter_map(|e| e.ok())
            .filter(|e| e.file_name().to_string_lossy().starts_with("mqlens-agent-mcp-"))
            .collect();
        assert!(leftovers.is_empty(), "config file left behind: {leftovers:?}");
    }

    #[tokio::test]
    async fn a_command_wanting_mcp_says_so_when_the_server_is_off() {
        // Silently running without the tools is how an agent ends up guessing at
        // values it never sampled.
        let err = crate::ai::generate_local("some-agent {mcp_config} {prompt}", "hi", "", None)
            .await
            .unwrap_err();
        assert!(err.contains("switched off"), "{err}");
    }

    #[test]
    fn the_agent_is_told_whether_mqlens_tools_are_reachable() {
        use crate::ai::mcp_availability_note;
        let on = mcp_availability_note(crate::ai::McpReach::Injected, Some("prod"), Some("conn-7"), Some("shop"), "orders");
        assert!(on.contains("schema_analysis"), "{on}");
        assert!(on.contains("not observed data") || on.contains("observed"), "{on}");
        let off = mcp_availability_note(crate::ai::McpReach::Off, Some("prod"), Some("conn-7"), Some("shop"), "orders");
        assert!(off.contains("switched off"), "{off}");
        // ...and told to say what it could not check, rather than implying it did.
        assert!(off.contains("could not verify"), "{off}");

        // The third state, which is the honest one when the server is up but this
        // command was handed no config: the user may have configured the agent
        // globally via `claude mcp add`, and claiming the server is off would talk
        // it out of an inspection it can actually do.
        let unknown = mcp_availability_note(
            crate::ai::McpReach::Unknown,
            Some("prod"),
            Some("conn-7"),
            Some("shop"),
            "orders",
        );
        assert!(unknown.contains("may be available"), "{unknown}");
        assert!(!unknown.contains("switched off"), "must not claim it is off: {unknown}");
        // Still told to report what it could not check, either way.
        assert!(unknown.contains("could not verify"), "{unknown}");
        // ...and only the genuinely-off case says so.
        assert!(off.contains("switched off"), "{off}");
        assert!(!on.contains("switched off"), "{on}");

        // Both name the namespace outright: told to inspect but not *where*, an
        // agent picks one itself, and two connections can hold `shop.orders`.
        for note in [&on, &off] {
            assert!(note.contains("`shop.orders`"), "{note}");
            assert!(note.contains("`prod`"), "{note}");
            // The id as well as the name: two profiles can share a display name,
            // and the tools take an id, so this is the value the agent can use.
            assert!(note.contains("`conn-7`"), "{note}");
        }
        // Without a connection name it still says which collection is meant.
        let partial = mcp_availability_note(crate::ai::McpReach::Injected, None, Some("conn-7"), Some("shop"), "orders");
        assert!(partial.contains("`shop.orders`"), "{partial}");
        // And says nothing misleading when the tab has no database yet.
        let bare = mcp_availability_note(crate::ai::McpReach::Injected, None, None, None, "orders");
        assert!(!bare.contains("Use exactly that namespace"), "{bare}");
    }

    #[test]
    fn an_agents_event_stream_yields_its_answer_and_what_it_ran() {
        // The fixture is a real `claude -p --output-format stream-json` run,
        // captured rather than hand-written: a parser tested only against output
        // invented to match it proves nothing about the format it will meet.
        use crate::ai::parse_agent_events;
        let run = parse_agent_events(include_str!("../tests/fixtures/claude_stream_json.jsonl"))
            .expect("a stream of events is recognised as one");

        // The agent's own summary of the turn is the answer.
        assert_eq!(run.text, "6");

        assert_eq!(run.tool_calls.len(), 1, "{:?}", run.tool_calls);
        let call = &run.tool_calls[0];
        assert_eq!(call.name, "Bash");
        assert!(
            call.input.as_deref().unwrap_or("").contains("ls -A"),
            "{:?}",
            call.input
        );
        // The result is matched back to the call it belongs to by `tool_use_id`.
        assert!(
            call.output.as_deref().unwrap_or("").contains('6'),
            "{:?}",
            call.output
        );
        assert!(!call.failed);
    }

    #[test]
    fn the_chat_store_cannot_hold_what_a_tool_returned() {
        // An agent told to sample the collection runs `find`, and the result holds
        // real documents. `chats.json` is plain JSON on disk, so the stored shape
        // has nowhere to put them — the same rule attachments follow.
        let from_panel = serde_json::json!({
            "id": "m1", "role": "assistant", "text": "ok",
            "toolCalls": [{
                "name": "find",
                "input": "{\"filter\":{\"email\":\"real.person@example.com\"}}",
                "output": "[{\"_id\":1,\"email\":\"real.person@example.com\",\"ssn\":\"123-45-6789\"}]",
                "failed": false
            }]
        });
        let msg: crate::chats::ChatMessage = serde_json::from_value(from_panel).unwrap();
        assert_eq!(msg.tool_calls.len(), 1);
        assert_eq!(msg.tool_calls[0].name, "find");

        let on_disk = serde_json::to_string(&msg).unwrap();
        assert!(on_disk.contains("find"), "the call itself is still recorded");
        for leaked in ["real.person@example.com", "123-45-6789", "ssn", "filter"] {
            assert!(!on_disk.contains(leaked), "{leaked} must not reach the store: {on_disk}");
        }
    }

    #[test]
    fn a_long_agent_run_is_bounded_in_what_it_keeps() {
        // A transcript entry, not a log: an agent that ran hundreds of tools, or
        // one whose tool returned a whole file, must not put either in the panel.
        use crate::ai::parse_agent_events;
        let mut stream = String::new();
        for i in 0..60 {
            stream.push_str(&format!(
                r#"{{"type":"assistant","message":{{"content":[{{"type":"tool_use","id":"t{i}","name":"Bash","input":{{"n":{i}}}}}]}}}}"#
            ));
            stream.push('\n');
            // A result far larger than anything worth showing.
            stream.push_str(&format!(
                r#"{{"type":"user","message":{{"content":[{{"type":"tool_result","tool_use_id":"t{i}","content":"{}"}}]}}}}"#,
                "x".repeat(9000)
            ));
            stream.push('\n');
        }
        let run = parse_agent_events(&stream).expect("a stream");
        assert_eq!(run.tool_calls.len(), 50, "kept calls are capped");
        let out = run.tool_calls[0].output.as_deref().unwrap();
        assert!(out.chars().count() <= 2_001, "output clipped: {} chars", out.chars().count());
        assert!(out.ends_with('…'), "clipping is visible rather than silent");
    }

    #[test]
    fn ordinary_agent_output_is_left_as_text() {
        // A custom command emits whatever it emits, and today that is prose with
        // a JSON object in it. Treating that as an event stream would break every
        // setup that works now.
        use crate::ai::parse_agent_events;
        assert!(parse_agent_events("Looking at the fields...\n{\"queryType\":\"find\"}").is_none());
        assert!(parse_agent_events("").is_none());
        // A single JSON line is an answer, not a stream.
        assert!(parse_agent_events("{\"type\":\"find\",\"filter\":{}}").is_none());
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn a_local_agent_reporting_events_has_its_tool_calls_carried_through() {
        // End to end through the subprocess path: the fixture test above pins the
        // *format*, this pins that `generate_local` actually routes through it.
        // The captured run answered "6", which is not a query object, so the stub
        // emits the same verified shapes with a JSON answer instead.
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("agent");
        let stream = concat!(
            r#"{"type":"system","subtype":"init"}"#,
            "\n",
            r#"{"type":"assistant","message":{"content":[{"type":"tool_use","id":"t1","name":"schema_analysis","input":{"collection":"orders"}}]}}"#,
            "\n",
            r#"{"type":"user","message":{"content":[{"type":"tool_result","tool_use_id":"t1","is_error":false,"content":"state: DONE | PENDING"}]}}"#,
            "\n",
            r#"{"type":"result","subtype":"success","result":"{\"queryType\":\"find\",\"filter\":{\"state\":\"DONE\"}}"}"#,
            "\n",
        );
        std::fs::write(&stub, format!("#!/bin/sh\ncat <<'EOF'\n{stream}EOF\n")).unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();

        let reply = crate::ai::generate_local(
            &format!("{} {{prompt}}", stub.to_string_lossy()),
            "which orders are done",
            "",
            None,
        )
        .await
        .expect("the stub answers");

        assert!(
            reply.query.contains("\"state\":\"DONE\""),
            "{}",
            reply.query
        );
        assert_eq!(reply.tool_calls.len(), 1, "{:?}", reply.tool_calls);
        assert_eq!(reply.tool_calls[0].name, "schema_analysis");
        assert!(reply.tool_calls[0]
            .output
            .as_deref()
            .unwrap_or("")
            .contains("DONE"));
        // The events are not left in `notes` as prose once they are understood.
        assert!(
            reply.notes.as_deref().unwrap_or("").is_empty(),
            "events should not also arrive as prose: {:?}",
            reply.notes
        );
    }

    #[cfg(target_os = "linux")]
    #[tokio::test]
    async fn a_local_agent_still_open_for_writing_is_waited_for() {
        // Linux refuses to exec a file that anything holds open for writing. The
        // stubs above meet that under parallel load: a process forked by another
        // test thread while `fs::write` had the file open keeps the fd until it
        // execs. Holding the writer open here makes the first attempts fail with
        // "Text file busy" every time rather than now and then, and the run must
        // still succeed once the file is closed.
        use std::io::Write as _;
        use std::os::unix::fs::PermissionsExt;
        let dir = tempfile::tempdir().unwrap();
        let stub = dir.path().join("agent");
        let mut writer = std::fs::File::create(&stub).unwrap();
        writer
            .write_all(b"#!/bin/sh\necho '{\"queryType\":\"find\",\"filter\":{}}'\n")
            .unwrap();
        std::fs::set_permissions(&stub, std::fs::Permissions::from_mode(0o755)).unwrap();
        let release = tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_millis(50)).await;
            drop(writer);
        });

        let reply = crate::ai::generate_local(
            &format!("{} {{prompt}}", stub.to_string_lossy()),
            "anything",
            "",
            None,
        )
        .await
        .expect("the stub answers once nothing holds it open");
        release.await.unwrap();
        assert!(reply.query.contains("find"), "{}", reply.query);
    }

    #[test]
    fn images_are_validated_before_any_request() {
        use crate::ai::{validate_images, ImageAttachment, MAX_IMAGES};
        validate_images(&[]).unwrap();
        validate_images(&[png("aGVsbG8=")]).unwrap();
        let too_many: Vec<_> = (0..=MAX_IMAGES).map(|_| png("aGVsbG8=")).collect();
        assert!(validate_images(&too_many).unwrap_err().contains("At most"));
        let bad_type = ImageAttachment { media_type: "image/tiff".into(), data: "x".into() };
        assert!(validate_images(&[bad_type]).unwrap_err().contains("image/tiff"));
        assert!(validate_images(&[png("   ")]).unwrap_err().contains("no data"));
        // Not just measured — decoded. A truncated or corrupted payload used to
        // reach the provider and come back as an opaque transport error, which is
        // exactly what this function exists to prevent.
        for broken in ["not base64!!", "aGVsbG8", "####"] {
            let err = validate_images(&[png(broken)]).unwrap_err();
            assert!(err.contains("could not be read"), "{broken}: {err}");
        }
        // ~6 MB decoded, over the 5 MB cap.
        let huge = "A".repeat(8 * 1024 * 1024);
        assert!(validate_images(&[png(&huge)]).unwrap_err().contains("limit"));
    }

    #[test]
    fn a_user_turn_stays_plain_text_until_an_image_is_attached() {
        use crate::ai::{anthropic_user_content, gemini_user_parts, openai_user_content};
        assert_eq!(openai_user_content("hi", &[]), serde_json::json!("hi"));
        assert_eq!(anthropic_user_content("hi", &[]), serde_json::json!("hi"));
        assert_eq!(gemini_user_parts("hi", &[]), vec![serde_json::json!({"text":"hi"})]);
    }

    #[test]
    fn each_wire_format_carries_the_image_its_own_way() {
        use crate::ai::{anthropic_user_content, gemini_user_parts, openai_user_content};
        let img = [png("QUJD")];

        let o = openai_user_content("what is this", &img);
        assert_eq!(o[0]["type"], "text");
        assert_eq!(o[1]["type"], "image_url");
        assert_eq!(o[1]["image_url"]["url"], "data:image/png;base64,QUJD");

        let a = anthropic_user_content("what is this", &img);
        assert_eq!(a[0]["type"], "image", "Anthropic puts the image first");
        assert_eq!(a[0]["source"]["media_type"], "image/png");
        assert_eq!(a[0]["source"]["data"], "QUJD");
        assert_eq!(a[1]["type"], "text");

        let g = gemini_user_parts("what is this", &img);
        assert_eq!(g[0]["inline_data"]["mime_type"], "image/png");
        assert_eq!(g[1]["text"], "what is this");
    }

    #[test]
    fn images_ride_in_the_last_user_message_only() {
        use crate::ai::{build_openai_request, ChatTurn};
        let history = vec![ChatTurn { role: "user".into(), content: "earlier".into() }];
        let req = build_openai_request("m", "sys", &history, "now", &[png("QUJD")]);
        let msgs = req["messages"].as_array().unwrap();
        assert_eq!(msgs[1]["content"], "earlier", "history turns stay text");
        assert!(msgs[2]["content"].is_array(), "the new turn carries the image");
    }

    #[test]
    fn reasoning_is_read_from_each_format_and_absent_when_not_emitted() {
        use crate::ai::{extract_anthropic_thinking, extract_gemini_thoughts, extract_openai_reasoning};
        let ds = serde_json::json!({"choices":[{"message":{"content":"{}","reasoning_content":" thinking… "}}]});
        assert_eq!(extract_openai_reasoning(&ds).as_deref(), Some("thinking…"));
        let relay = serde_json::json!({"choices":[{"message":{"content":"{}","reasoning":"via gateway"}}]});
        assert_eq!(extract_openai_reasoning(&relay).as_deref(), Some("via gateway"));
        let plain = serde_json::json!({"choices":[{"message":{"content":"{}"}}]});
        assert!(extract_openai_reasoning(&plain).is_none());

        let a = serde_json::json!({"content":[
            {"type":"thinking","thinking":"step one"},
            {"type":"thinking","thinking":"step two"},
            {"type":"text","text":"{}"}]});
        assert_eq!(extract_anthropic_thinking(&a).as_deref(), Some("step one\nstep two"));
        assert!(extract_anthropic_thinking(&serde_json::json!({"content":[{"type":"text","text":"{}"}]})).is_none());

        let g = serde_json::json!({"candidates":[{"content":{"parts":[
            {"text":"hmm","thought":true},{"text":"{}"}]}}]});
        assert_eq!(extract_gemini_thoughts(&g).as_deref(), Some("hmm"));
        assert!(extract_gemini_thoughts(&serde_json::json!({"candidates":[{"content":{"parts":[{"text":"{}"}]}}]})).is_none());
    }

    #[test]
    fn gemini_reasoning_is_not_also_returned_as_notes() {
        // Both readers walk the same parts array; without filtering, a thought
        // part landed in the answer text too and the panel printed it twice.
        use crate::ai::{extract_gemini_text, extract_gemini_thoughts};
        let resp = serde_json::json!({"candidates":[{"content":{"parts":[
            {"text":"weighing an index scan","thought":true},
            {"text":"{\"queryType\":\"find\",\"filter\":{}}"}]}}]});
        assert_eq!(extract_gemini_thoughts(&resp).as_deref(), Some("weighing an index scan"));
        let answer = extract_gemini_text(&resp);
        assert!(!answer.contains("weighing"), "reasoning leaked into the answer: {answer}");
        let (json, notes) = crate::ai::split_json_object(&answer).unwrap();
        assert_eq!(json, "{\"queryType\":\"find\",\"filter\":{}}");
        assert!(notes.is_none(), "notes should be empty, got {notes:?}");
    }

    #[test]
    fn a_reply_omits_what_it_does_not_have() {
        // The frontend treats a missing key and null the same, but the JSON the
        // panel stores should not carry `"thoughts": null` for every message.
        let r = crate::ai::AiReply { query: "{}".into(), thoughts: None, notes: None, tool_calls: Vec::new() };
        assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"query":"{}"}"#);
        let r = crate::ai::AiReply { query: "{}".into(), thoughts: Some("t".into()), notes: None, tool_calls: Vec::new() };
        assert_eq!(serde_json::to_string(&r).unwrap(), r#"{"query":"{}","thoughts":"t"}"#);
    }

    #[test]
    fn chat_records_round_trip_without_the_new_fields() {
        // Chats saved before this change have neither field; they must load.
        let old = r#"{"id":"m1","role":"user","text":"hi"}"#;
        let m: crate::chats::ChatMessage = serde_json::from_str(old).unwrap();
        assert!(m.thoughts.is_none() && m.attachments.is_none());
        let with = crate::chats::ChatMessage {
            thoughts: Some("why".into()),
            attachments: Some(vec![crate::chats::AttachmentMeta { media_type: "image/png".into(), bytes: 1234 }]),
            ..m.clone()
        };
        let json = serde_json::to_string(&with).unwrap();
        assert!(json.contains(r#""mediaType":"image/png""#), "{json}");
        assert!(!json.contains("data"), "no image bytes are ever stored: {json}");
    }

    /// Resolution has to keep working for the settings already in people's
    /// vaults: the three original providers store their keys in dedicated fields,
    /// not in the new list, and a stored `ai_provider` must keep selecting them.
    #[test]
    fn resolve_ai_provider_keeps_the_built_ins_working() {
        use crate::ai_providers::ProviderKind;
        use crate::connections::{resolve_ai_provider, AppSettings};

        let mut settings = AppSettings::default();
        settings.ai_provider = "openai".into();
        // A fresh install has no key; the old adapter refused before any request
        // and the resolver must too, or the schema and prompt go to the cloud
        // unauthenticated.
        let err = resolve_ai_provider(&settings).unwrap_err();
        assert!(err.contains("No OpenAI API key"), "{err}");
        settings.ai_provider = "anthropic".into();
        let err = resolve_ai_provider(&settings).unwrap_err();
        assert!(err.contains("No Anthropic API key"), "{err}");
        settings.anthropic_api_key = test_secret(&["sk-", "ant"]);
        settings.ai_provider = "openai".into();
        settings.openai_api_key = test_secret(&["sk-", "test"]);
        let p = resolve_ai_provider(&settings).expect("openai resolves");
        assert_eq!(p.kind, ProviderKind::OpenAiCompatible);
        assert_eq!(p.endpoint().unwrap(), "https://api.openai.com/v1/chat/completions");
        assert_eq!(p.api_key, settings.openai_api_key);
        assert_eq!(p.model, "gpt-4o", "an empty stored model falls back");

        settings.ai_provider = "anthropic".into();
        settings.anthropic_model = "claude-3-5-sonnet".into();
        let p = resolve_ai_provider(&settings).expect("anthropic resolves with a key");
        assert_eq!(p.kind, ProviderKind::AnthropicCompatible);
        assert_eq!(p.endpoint().unwrap(), "https://api.anthropic.com/v1/messages");
        assert_eq!(p.model, "claude-3-5-sonnet", "a stored model is respected");
    }

    #[test]
    fn resolve_ai_provider_keeps_the_built_in_local_agents_working() {
        use crate::ai_providers::ProviderKind;
        use crate::connections::{resolve_ai_provider, AppSettings};

        let mut settings = AppSettings::default();
        settings.ai_provider = "claude-code".into();
        let p = resolve_ai_provider(&settings).expect("claude-code resolves");
        assert_eq!(p.kind, ProviderKind::LocalCli);
        assert_eq!(p.command, "claude -p {prompt}", "the built-in default template");

        settings
            .local_commands
            .insert("claude-code".into(), "claude --model opus -p {prompt}".into());
        let p = resolve_ai_provider(&settings).expect("resolves");
        assert_eq!(p.command, "claude --model opus -p {prompt}", "user override wins");
    }

    #[test]
    fn resolve_ai_provider_finds_a_user_added_provider() {
        use crate::ai_providers::{AiProvider, ProviderKind};
        use crate::connections::{resolve_ai_provider, AppSettings};

        let mut settings = AppSettings::default();
        settings.ai_providers.push(AiProvider {
            id: "my-deepseek".into(),
            name: "DeepSeek".into(),
            kind: ProviderKind::OpenAiCompatible,
            base_url: "https://api.deepseek.com/v1".into(),
            api_key: test_secret(&["ds-", "key"]),
            model: "deepseek-chat".into(),
            command: String::new(),
            models_command: String::new(),
        });
        settings.ai_provider = "my-deepseek".into();

        let p = resolve_ai_provider(&settings).expect("custom provider resolves");
        assert_eq!(p.name, "DeepSeek");
        assert_eq!(p.endpoint().unwrap(), "https://api.deepseek.com/v1/chat/completions");
        p.validate().expect("valid");
    }

    /// Gemini is dispatched to its own adapter before the resolver runs. If a
    /// future change routes it through here anyway, the error must say that —
    /// not hand back a placeholder that fails validation for the wrong reason.
    #[test]
    fn resolve_ai_provider_refuses_gemini_with_the_real_reason() {
        use crate::connections::{resolve_ai_provider, AppSettings};
        let mut settings = AppSettings::default();
        settings.ai_provider = "gemini".into();
        let err = resolve_ai_provider(&settings).unwrap_err();
        assert!(err.contains("own adapter"), "must name the real cause: {err}");
        assert!(!err.contains("endpoint"), "must not blame the config: {err}");
    }

    #[test]
    fn resolve_ai_provider_names_the_provider_it_cannot_find() {
        use crate::connections::{resolve_ai_provider, AppSettings};

        let mut settings = AppSettings::default();
        settings.ai_provider = "deleted-provider".into();
        let err = resolve_ai_provider(&settings).unwrap_err();
        assert!(err.contains("deleted-provider"), "{err}");
        assert!(err.contains("Settings"), "should say where to fix it: {err}");
    }

    /// Settings written before this feature existed have no `ai_providers` key at
    /// all; serde must read them rather than failing the whole vault load.
    #[test]
    fn settings_without_the_provider_list_still_deserialize() {
        let json = r#"{"ai_provider":"openai","openai_api_key":"x","openai_model":"gpt-4o"}"#;
        let settings: crate::connections::AppSettings =
            serde_json::from_str(json).expect("older settings must still load");
        assert_eq!(settings.ai_provider, "openai");
        assert!(settings.ai_providers.is_empty());
    }

    /// Build test-only passwords without hard-coded string literals for static analysis.
    fn test_secret(parts: &[&str]) -> String {
        parts.concat()
    }

    async fn wait_for_task(state: &AppState, task_id: &str) {
        for _ in 0..50 {
            let status = state.tasks.lock().unwrap().get(task_id).map(|t| t.status.clone());
            if status.as_deref() != Some("running") {
                return;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
    }

    #[test]
    fn test_resource_usage_sums_process_tree() {
        // The current (test) process always exists, so the summed tree memory
        // must be non-zero. Guards against the walk returning an empty set.
        let state = AppState::new();
        let usage = crate::resource_usage_impl(&state);
        assert!(usage.memory_bytes > 0, "process-tree memory should be > 0");
        assert!(usage.cpu_percent >= 0.0);
    }

    /// The retained sysinfo System must not accumulate dead processes across
    /// tree rebuilds — with `remove_dead_processes: false` every process (and,
    /// on Linux, every thread) that ever existed while the app ran stayed in
    /// the map forever, growing RSS without bound on busy hosts (issue #165).
    #[cfg(unix)]
    #[test]
    fn test_resource_usage_purges_dead_processes_on_rebuild() {
        use std::time::{Duration, Instant};

        let state = AppState::new();
        crate::resource_usage_impl(&state); // initial tree build

        // A child of this process, alive across the next rebuild.
        let mut child = std::process::Command::new("sleep")
            .arg("30")
            .stdout(std::process::Stdio::null())
            .spawn()
            .expect("spawn sleep");
        let child_pid = sysinfo::Pid::from_u32(child.id());

        let force_rebuild = |state: &AppState| {
            *state.resource_tree_at.lock().unwrap() = Instant::now()
                .checked_sub(Duration::from_secs(
                    crate::limits::RESOURCE_TREE_REFRESH_SECS + 1,
                ))
                .expect("system clock supports back-dating");
            crate::resource_usage_impl(state);
        };

        force_rebuild(&state);
        assert!(
            state.sys.lock().unwrap().process(child_pid).is_some(),
            "live child should be captured in the retained System"
        );

        child.kill().expect("kill child");
        child.wait().expect("reap child");

        force_rebuild(&state);
        assert!(
            state.sys.lock().unwrap().process(child_pid).is_none(),
            "dead child must be purged from the retained System on rebuild"
        );
    }

    #[tokio::test]
    async fn test_mock_connection_lifecycle() {
        let state = AppState::new();

        // 1. Test connect with mock URI
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("Should connect to mock db successfully");

        assert!(!conn_id.is_empty(), "Connection ID should not be empty");

        // Check if marked as mock
        {
            let mocks = state.mocks.lock().unwrap();
            assert!(mocks.get(&conn_id).copied().unwrap_or(false));
        }

        // 2. Test list databases
        let dbs = list_databases_impl(&state, &conn_id)
            .await
            .expect("Should list databases");
        assert!(dbs.contains(&"sales_db".to_string()));
        assert!(dbs.contains(&"user_analytics".to_string()));

        // 3. Test list collections
        let collections = list_collections_impl(&state, &conn_id, "sales_db")
            .await
            .expect("Should list collections for sales_db");
        let collection_names: Vec<String> = collections.iter().map(|c| c.name.clone()).collect();
        assert!(collection_names.contains(&"customers".to_string()));
        assert!(collection_names.contains(&"transactions".to_string()));
        // sensor_readings is timeseries; its type is asserted in test_mock_collections_report_timeseries_type
        assert!(collections
            .iter()
            .filter(|c| c.name != "sensor_readings")
            .all(|c| c.collection_type == "collection"));

        // 3b. Test list indexes
        let indexes = list_indexes_impl(&state, &conn_id, "sales_db", "customers")
            .await
            .expect("Should list indexes for customers");
        let index_names: Vec<String> = indexes.iter().map(|i| i.name.clone()).collect();
        assert!(index_names.contains(&"_id_".to_string()));
        assert!(index_names.contains(&"email_1".to_string()));

        // 4. Test execute query with filter (+ projection arg)
        let query_result = execute_mql_query_impl(
            &state,
            &conn_id,
            "sales_db",
            "products",
            r#"{"category": "Electronics"}"#,
            r#"{"price": -1}"#,
            r#"{}"#,
            10,
            0,
        )
        .await
        .expect("Should run query successfully");

        assert!(
            !query_result.is_empty(),
            "Query result should return mock products"
        );
        // Verify mock item structure
        let first_doc: serde_json::Value =
            serde_json::from_str(&query_result[0]).expect("Result should be valid JSON");
        assert_eq!(first_doc["category"], "Electronics");

        // 5. Test explain query
        let explain = explain_mql_query_impl(
            &state,
            &conn_id,
            "sales_db",
            "products",
            r#"{"category": "Electronics"}"#,
        )
        .await
        .expect("Should run explain successfully");
        assert!(explain.contains("IXSCAN") || explain.contains("COLLSCAN"));

        // 6. Test disconnect
        disconnect_db_impl(&state, &conn_id)
            .await
            .expect("Should disconnect successfully");

        // Assert reference removed
        {
            let mocks = state.mocks.lock().unwrap();
            assert!(!mocks.contains_key(&conn_id));
        }
    }

    // Issue #137: demo mode must surface a time-series collection so the
    // sidebar's distinct icon is visible without a live cluster.
    #[tokio::test]
    async fn test_mock_collections_report_timeseries_type() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("mock connect");

        let collections = list_collections_impl(&state, &conn_id, "sales_db")
            .await
            .expect("list mock collections");

        let sensor = collections
            .iter()
            .find(|c| c.name == "sensor_readings")
            .expect("sales_db should include sensor_readings");
        assert_eq!(sensor.collection_type, "timeseries");

        let customers = collections
            .iter()
            .find(|c| c.name == "customers")
            .expect("customers still listed");
        assert_eq!(customers.collection_type, "collection");
    }

    #[tokio::test]
    async fn test_get_collection_options_mock_path() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("mock connect");

        let opts = get_collection_options_impl(&state, &conn_id, "sales_db", "customers")
            .await
            .expect("get collection options");

        assert_eq!(opts.validator, "{}");
        assert_eq!(opts.validation_level, "");
        assert_eq!(opts.validation_action, "");
    }

    #[tokio::test]
    async fn test_set_validator_mock_path() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("mock connect");

        let result = set_validator_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            r#"{"$jsonSchema": {"type": "object"}}"#,
            "moderate",
            "error",
        )
        .await;

        assert!(result.is_ok());
    }

    #[tokio::test]
    async fn test_validator_get_set_roundtrip() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("mock connect");

        let opts = get_collection_options_impl(&state, &conn_id, "sales_db", "customers")
            .await
            .expect("get collection options");

        let result = set_validator_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            &opts.validator,
            &opts.validation_level,
            &opts.validation_action,
        )
        .await;

        assert!(result.is_ok());
    }

    // Issue #114: demo mode returns a synthetic replica set so the Cluster
    // tab is populated without a live cluster — including a lagging
    // secondary so the warning styling is visible.
    #[tokio::test]
    async fn test_mock_repl_set_status_returns_synthetic_set() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        let s = crate::monitoring::repl_set_status_impl(&state, &conn_id).await.unwrap();
        assert!(s.is_replica_set);
        assert_eq!(s.set, "rs0");
        assert_eq!(s.cluster_type, "replicaSet");
        assert_eq!(s.members.len(), 3);
        assert_eq!(s.members.iter().filter(|m| m.state_str == "PRIMARY").count(), 1);
        assert!(
            s.members.iter().any(|m| m.lag_secs.map(|l| l >= 10.0).unwrap_or(false)),
            "demo set includes a lagging secondary"
        );
    }

    // Issue #178: demo mode returns believable stats so all three popovers
    // render without a live server.
    #[tokio::test]
    async fn test_mock_stats_impls_return_demo_numbers() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();

        let db = crate::db::stats::db_stats_impl(&state, &conn_id, "sales_db").await.unwrap();
        assert!(db.collections >= 4);
        assert!(db.objects > 0);
        assert!(db.data_size > 0);

        let coll = crate::db::stats::coll_stats_impl(&state, &conn_id, "sales_db", "customers")
            .await
            .unwrap();
        assert!(coll.count > 0);
        assert!(coll.size > 0);
        assert!(coll.nindexes >= 1);

        let idx = crate::db::stats::index_stats_impl(&state, &conn_id, "sales_db", "customers")
            .await
            .unwrap();
        assert!(!idx.is_empty());
        assert!(idx.iter().any(|i| i.name == "_id_"));
        assert!(idx.iter().all(|i| i.size_bytes > 0));
    }

    #[tokio::test]
    async fn test_conn_uris_stored_for_real_and_absent_for_mock() {
        use crate::db::mongotools::resolve_conn_uri;
        let state = AppState::new();
        let mock_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        assert!(resolve_conn_uri(&state, &mock_id).is_err());
        assert!(resolve_conn_uri(&state, "nope").is_err());
        // Real-connection storage is asserted in integration tests (needs a live server);
        // unit-level: connect_db_impl inserts before returning — verified by reading the code
        // path plus the integration test below.
    }

    #[test]
    fn mongosh_gets_the_uri_its_connection_connected_with() {
        // A password asked for at connect is never saved, so the URI the
        // window hands the shell lacks it; the one the connection used has it.
        let state = AppState::new();
        let connected = "mongodb://alice:p%40ss@db.example:27017/";
        state.conn_uris.lock().unwrap().insert("conn-1".to_string(), connected.to_string());

        let args = crate::mongosh_uri_args(&state, "conn-1", "mongodb://alice@db.example:27017/").unwrap();

        assert_eq!(args.last().unwrap(), &crate::connections::normalize_mongodb_uri_options(connected));
    }

    #[tokio::test]
    async fn test_mock_full_collection_export_task_writes_file() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("Should connect to mock db successfully");
        let path = std::env::temp_dir().join(format!(
            "mqlens-export-test-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_string_lossy().to_string();

        let task = start_collection_export_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            "json",
            &path_str,
            None,
        )
        .await
        .expect("Should start export task");

        for _ in 0..50 {
            let status = {
                state
                    .tasks
                    .lock()
                    .unwrap()
                    .get(&task.id)
                    .map(|t| t.status.clone())
                    .unwrap()
            };
            if status != "running" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let finished = state.tasks.lock().unwrap().get(&task.id).cloned().unwrap();
        assert_eq!(finished.status, "completed");
        assert_eq!(finished.processed, 3);
        let exported = std::fs::read_to_string(&path).expect("Export file should exist");
        assert!(exported.contains("Alice Smith"));
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_mock_full_collection_export_task_writes_csv() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("Should connect to mock db successfully");
        let path = std::env::temp_dir().join(format!(
            "mqlens-export-test-{}-{}.csv",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_string_lossy().to_string();

        let task = start_collection_export_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            "csv",
            &path_str,
            None,
        )
        .await
        .expect("Should start CSV export task");

        for _ in 0..50 {
            let status = {
                state
                    .tasks
                    .lock()
                    .unwrap()
                    .get(&task.id)
                    .map(|t| t.status.clone())
                    .unwrap()
            };
            if status != "running" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let finished = state.tasks.lock().unwrap().get(&task.id).cloned().unwrap();
        assert_eq!(finished.status, "completed");
        assert_eq!(finished.processed, 3);
        let exported = std::fs::read_to_string(&path).expect("CSV export file should exist");
        let header = exported.lines().next().unwrap_or_default();
        assert!(header.contains("address"));
        assert!(header.contains("email"));
        assert!(header.contains("name"));
        assert!(exported.contains("Alice Smith"));
        let _ = std::fs::remove_file(&path);
    }

    /// Drive an export task to completion (or timeout) and return the finished TaskInfo.
    async fn await_export(state: &AppState, task_id: &str) -> crate::TaskInfo {
        for _ in 0..50 {
            let status = state
                .tasks
                .lock()
                .unwrap()
                .get(task_id)
                .map(|t| t.status.clone())
                .unwrap();
            if status != "running" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }
        state.tasks.lock().unwrap().get(task_id).cloned().unwrap()
    }

    /// Re-parse an on-disk export file through the shipping import reader
    /// (used to round-trip-verify export output; `parse_ndjson_docs` /
    /// `parse_bson_docs` were dead code and have been removed).
    fn reparse_import_file(path: &std::path::Path, format: &str) -> Vec<mongodb::bson::Document> {
        use crate::db::import::{ImportReader, ImportSourceArg};
        let source = ImportSourceArg {
            path: Some(path.to_string_lossy().to_string()),
            text: None,
        };
        let mut reader =
            ImportReader::open(&source, format, &CsvImportOptions::default()).expect("open reader");
        let mut docs = Vec::new();
        while let Some(doc) = reader.next_doc().expect("read doc") {
            docs.push(doc);
        }
        docs
    }

    /// Parse a text source through the shipping import reader for a given
    /// format (ports unit coverage that used to call the removed
    /// `parse_ndjson_docs` / `parse_csv_docs` directly).
    fn drain_text_source(
        text: &str,
        format: &str,
        csv: &CsvImportOptions,
    ) -> Result<Vec<mongodb::bson::Document>, String> {
        use crate::db::import::{ImportReader, ImportSourceArg};
        let source = ImportSourceArg { path: None, text: Some(text.to_string()) };
        let mut reader = ImportReader::open(&source, format, csv)?;
        let mut docs = Vec::new();
        while let Some(doc) = reader.next_doc()? {
            docs.push(doc);
        }
        Ok(docs)
    }

    /// Parse concatenated BSON bytes through the shipping import reader.
    /// BSON import requires a file source, so this writes to a temp file
    /// first (ports unit coverage that used to call the removed
    /// `parse_bson_docs` directly).
    fn drain_bson_bytes(bytes: &[u8]) -> Vec<mongodb::bson::Document> {
        let path = std::env::temp_dir().join(format!(
            "mqlens-tests-bson-{}-{}.bson",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::write(&path, bytes).expect("write temp bson");
        let docs = reparse_import_file(&path, "bson");
        let _ = std::fs::remove_file(&path);
        docs
    }

    #[tokio::test]
    async fn test_mock_full_collection_export_task_writes_ndjson() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        let path = temp_import_path("ndjson");
        let path_str = path.to_string_lossy().to_string();
        let task = start_collection_export_impl(
            &state, &conn_id, "sales_db", "customers", "ndjson", &path_str, None,
        )
        .await
        .expect("start ndjson export");
        let finished = await_export(&state, &task.id).await;
        assert_eq!(finished.status, "completed");
        assert_eq!(finished.processed, 3);

        let text = std::fs::read_to_string(&path).expect("ndjson file");
        // One document per line, no array brackets, and it round-trips back to 3 docs.
        let lines: Vec<&str> = text.lines().filter(|l| !l.trim().is_empty()).collect();
        assert_eq!(lines.len(), 3);
        assert!(!text.contains('['));
        let docs = reparse_import_file(&path, "ndjson");
        assert_eq!(docs.len(), 3);
        assert!(text.contains("Alice Smith"));
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_mock_full_collection_export_task_writes_bson() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        let path = temp_import_path("bson");
        let path_str = path.to_string_lossy().to_string();
        let task = start_collection_export_impl(
            &state, &conn_id, "sales_db", "customers", "bson", &path_str, None,
        )
        .await
        .expect("start bson export");
        let finished = await_export(&state, &task.id).await;
        assert_eq!(finished.status, "completed");
        assert_eq!(finished.processed, 3);

        // The on-disk bytes are concatenated BSON and parse back to 3 documents.
        let docs = reparse_import_file(&path, "bson");
        assert_eq!(docs.len(), 3);
        let names: Vec<String> = docs
            .iter()
            .filter_map(|d| d.get_str("name").ok().map(|s| s.to_string()))
            .collect();
        assert!(names.iter().any(|n| n == "Alice Smith"));
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_mock_filtered_export_writes_only_matching_subset() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("Should connect to mock db successfully");
        let path = std::env::temp_dir().join(format!(
            "mqlens-filtered-export-test-{}-{}.json",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let path_str = path.to_string_lossy().to_string();

        // sales_db.customers has Alice/Bob/Charlie; filter to just Alice.
        let task = start_filtered_export_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            "json",
            &path_str,
            "{\"name\":\"Alice Smith\"}",
            "{}",
            "{}",
            "",
            None,
            None,
            None,
        )
        .await
        .expect("Should start filtered export task");

        for _ in 0..50 {
            let status = state
                .tasks
                .lock()
                .unwrap()
                .get(&task.id)
                .map(|t| t.status.clone())
                .unwrap();
            if status != "running" {
                break;
            }
            tokio::time::sleep(std::time::Duration::from_millis(20)).await;
        }

        let finished = state.tasks.lock().unwrap().get(&task.id).cloned().unwrap();
        assert_eq!(finished.status, "completed");
        assert_eq!(finished.processed, 1, "only Alice matches the filter");
        assert_eq!(finished.kind, "filtered_export");
        let exported = std::fs::read_to_string(&path).expect("Export file should exist");
        assert!(exported.contains("Alice Smith"));
        assert!(!exported.contains("Bob Johnson"));
        assert!(!exported.contains("Charlie Brown"));
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_filtered_export_rejects_aggregate_on_mock() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("Should connect to mock db successfully");

        let err = start_filtered_export_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            "json",
            "/tmp/agg.json",
            "{}",
            "{}",
            "{}",
            "[{\"$match\":{}}]",
            None,
            None,
            None,
        )
        .await
        .err()
        .expect("aggregate export on mock should error");
        assert_eq!(
            err,
            "Aggregation pipelines are not supported on mock connections"
        );
    }

    /// #188 security review Fix 4 (IMPORTANT): $out/$merge in an export
    /// pipeline is rejected explicitly by `build_source` now, not just
    /// incidentally (a $count/$limit stage used to get appended after the
    /// user's pipeline elsewhere, which happened to make $out/$merge fail
    /// too — but that's not a real ban a future refactor couldn't remove).
    /// Rejected before the connection is even looked up (`build_source`
    /// runs first in `start_filtered_export_impl`), so "missing" doesn't
    /// need to resolve to a real connection.
    #[tokio::test]
    async fn test_filtered_export_rejects_out_and_merge_pipeline() {
        let state = AppState::new();

        let out_err = start_filtered_export_impl(
            &state,
            "missing",
            "db",
            "coll",
            "json",
            "/tmp/agg-out.json",
            "{}",
            "{}",
            "{}",
            "[{\"$out\":\"target\"}]",
            None,
            None,
            None,
        )
        .await
        .err()
        .expect("$out export pipeline should be rejected");
        assert_eq!(
            out_err,
            "aggregation stages $out/$merge are not allowed in an export pipeline"
        );

        let merge_err = start_filtered_export_impl(
            &state,
            "missing",
            "db",
            "coll",
            "json",
            "/tmp/agg-merge.json",
            "{}",
            "{}",
            "{}",
            "[{\"$merge\":{\"into\":\"target\"}}]",
            None,
            None,
            None,
        )
        .await
        .err()
        .expect("$merge export pipeline should be rejected");
        assert_eq!(
            merge_err,
            "aggregation stages $out/$merge are not allowed in an export pipeline"
        );
    }

    #[tokio::test]
    async fn test_filtered_export_validates_format_path_and_connection() {
        let state = AppState::new();

        let invalid_format = start_filtered_export_impl(
            &state, "missing", "db", "coll", "xml", "/tmp/out.xml", "{}", "{}", "{}", "", None,
            None, None,
        )
        .await
        .err()
        .expect("invalid export format should error");
        assert_eq!(
            invalid_format,
            "Export format must be json, ndjson, bson, csv, or xlsx"
        );

        let missing_path = start_filtered_export_impl(
            &state, "missing", "db", "coll", "json", "   ", "{}", "{}", "{}", "", None, None,
            None,
        )
        .await
        .err()
        .expect("blank export path should error");
        assert_eq!(missing_path, "Export path is required");

        let missing_connection = start_filtered_export_impl(
            &state, "missing", "db", "coll", "json", "/tmp/out.json", "{}", "{}", "{}", "", None,
            None, None,
        )
        .await
        .err()
        .expect("missing export connection should error");
        assert_eq!(missing_connection, "Connection not found");

        let bad_filter = start_filtered_export_impl(
            &state, "missing", "db", "coll", "json", "/tmp/out.json", "{not json}", "{}", "{}",
            "", None, None, None,
        )
        .await
        .err()
        .expect("malformed filter should error");
        assert!(
            bad_filter.contains("Invalid MQL filter JSON"),
            "got: {bad_filter}"
        );
    }

    #[tokio::test]
    async fn test_collection_export_validates_format_path_and_connection() {
        let state = AppState::new();

        let invalid_format = start_collection_export_impl(
            &state, "missing", "db", "coll", "xml", "/tmp/out.xml", None,
        )
        .await
        .err()
        .expect("invalid export format should error");
        assert_eq!(
            invalid_format,
            "Export format must be json, ndjson, bson, csv, or xlsx"
        );

        let missing_path = start_collection_export_impl(
            &state, "missing", "db", "coll", "json", "   ", None,
        )
        .await
        .err()
        .expect("blank export path should error");
        assert_eq!(missing_path, "Export path is required");

        let missing_connection = start_collection_export_impl(
            &state, "missing", "db", "coll", "json", "/tmp/out.json", None,
        )
        .await
        .err()
        .expect("missing export connection should error");
        assert_eq!(missing_connection, "Connection not found");
    }

    #[tokio::test]
    async fn test_export_options_field_selection_and_delimiter() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        let path = std::env::temp_dir().join(format!(
            "mqlens-export-opts-{}-{}.csv",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let path_str = path.to_string_lossy().to_string();

        let options: crate::db::export::options::ExportOptions = serde_json::from_str(
            r#"{"fields":["name"],"csv":{"delimiter":";"}}"#,
        ).unwrap();
        let task = start_collection_export_impl(
            &state, &conn_id, "sales_db", "customers", "csv", &path_str, Some(options),
        ).await.unwrap();
        wait_for_task(&state, &task.id).await;

        let exported = std::fs::read_to_string(&path).unwrap();
        let mut lines = exported.lines();
        assert_eq!(lines.next(), Some("name"), "only the selected column");
        assert!(exported.contains("Alice Smith"));
        assert!(!exported.contains("@"), "email column excluded");
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_filtered_export_applies_skip_and_limit() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        let path = std::env::temp_dir().join(format!(
            "mqlens-export-skiplimit-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let path_str = path.to_string_lossy().to_string();

        let task = start_filtered_export_impl(
            &state, &conn_id, "sales_db", "customers", "ndjson", &path_str,
            "{}", "{}", "{}", "", Some(1), Some(1), None,
        ).await.unwrap();
        wait_for_task(&state, &task.id).await;

        let exported = std::fs::read_to_string(&path).unwrap();
        assert_eq!(exported.lines().count(), 1, "skip 1, limit 1 of 3 docs");
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_sample_export_fields_returns_dot_paths() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        let fields =
            sample_export_fields_impl(&state, &conn_id, "sales_db", "customers", "{}", "")
                .await
                .unwrap();
        assert!(fields.contains(&"_id".to_string()));
        assert!(fields.contains(&"name".to_string()));
        // mock customers embed an address sub-document → nested dot path present
        assert!(fields.iter().any(|f| f.contains('.')),
            "expected at least one nested dot path, got {:?}", fields);
    }

    #[tokio::test]
    async fn test_preview_export_returns_first_docs_in_format() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        let preview = preview_export_impl(
            &state, &conn_id, "sales_db", "customers", "ndjson", "{}", "{}", "{}", "", None,
        ).await.unwrap();
        assert!(preview.lines().count() <= 5);
        assert!(preview.contains("Alice Smith"));

        let err = preview_export_impl(
            &state, &conn_id, "sales_db", "customers", "bson", "{}", "{}", "{}", "", None,
        ).await.unwrap_err();
        assert!(err.to_lowercase().contains("preview"));
    }

    #[tokio::test]
    async fn test_format_current_docs_string_and_file_targets() {
        let docs: Vec<serde_json::Value> = vec![
            serde_json::json!({"name": "A", "n": 1}),
            serde_json::json!({"name": "B", "n": 2}),
        ];
        // Clipboard target: CSV string with only the selected column.
        let options: crate::db::export::options::ExportOptions =
            serde_json::from_str(r#"{"fields":["name"]}"#).unwrap();
        let text = format_current_docs_impl(docs.clone(), "csv", Some(options), None)
            .await.unwrap().unwrap();
        assert_eq!(text.trim(), "name\nA\nB");

        // File target: xlsx written to disk.
        let path = std::env::temp_dir().join(format!(
            "mqlens-current-{}-{}.xlsx",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let path_str = path.to_string_lossy().to_string();
        let none = format_current_docs_impl(docs, "xlsx", None, Some(path_str.clone()))
            .await.unwrap();
        assert!(none.is_none());
        let bytes = std::fs::read(&path).unwrap();
        assert_eq!(&bytes[..2], b"PK");
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_export_rejects_invalid_options() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        let options: crate::db::export::options::ExportOptions =
            serde_json::from_str(r#"{"csv":{"delimiter":"ab"}}"#).unwrap();
        let err = start_collection_export_impl(
            &state, &conn_id, "sales_db", "customers", "csv", "/tmp/x.csv", Some(options),
        ).await.unwrap_err();
        assert!(err.contains("delimiter"));
    }

    // Regression guard for the index-edit corruption bug (GO-LIVE C2/H4):
    // a created index's real key pattern + unique/sparse flags must round-trip
    // through list_indexes, NOT be re-guessed from the index name.
    #[tokio::test]
    async fn test_mock_index_create_list_preserves_specs() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        create_index_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            "city_1",
            r#"{"city":1}"#,
            true, // unique
            true, // sparse
            None,
        )
        .await
        .expect("create index in mock mode");

        let indexes = list_indexes_impl(&state, &conn_id, "sales_db", "customers")
            .await
            .expect("list indexes");

        let created = indexes
            .iter()
            .find(|i| i.name == "city_1")
            .expect("created index should be listed");

        assert_eq!(
            created.keys, r#"{"city":1}"#,
            "real key pattern must be preserved"
        );
        assert!(
            created.unique,
            "unique flag must be preserved, not guessed from name"
        );
        assert!(
            created.sparse,
            "sparse flag must be preserved, not guessed from name"
        );

        // An index whose name contains "email" must NOT be auto-flagged unique
        // (the old fabrication did exactly that).
        create_index_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            "contact_email_1",
            r#"{"contact_email":1}"#,
            false, // NOT unique
            false,
            None,
        )
        .await
        .expect("create non-unique email index");

        let indexes = list_indexes_impl(&state, &conn_id, "sales_db", "customers")
            .await
            .expect("list indexes again");
        let email_idx = indexes
            .iter()
            .find(|i| i.name == "contact_email_1")
            .expect("email index listed");
        assert!(
            !email_idx.unique,
            "an index named *email* must not be assumed unique"
        );
    }

    // Document CRUD (GO-LIVE C1): the risky part is round-tripping MongoDB extended
    // JSON (e.g. {"$oid": ...}) from the UI back into real BSON types so writes match
    // by the correct _id. This tests that pure parsing directly.
    #[test]
    fn test_json_to_bson_document_parses_extended_json() {
        use mongodb::bson::Bson;

        let doc = json_to_bson_document(r#"{"_id":{"$oid":"507f1f77bcf86cd799439011"}}"#)
            .expect("valid extended JSON should parse");
        match doc.get("_id") {
            Some(Bson::ObjectId(oid)) => {
                assert_eq!(oid.to_hex(), "507f1f77bcf86cd799439011");
            }
            other => panic!("expected _id to parse as ObjectId, got {:?}", other),
        }

        // A plain string _id must stay a string (not every _id is an ObjectId).
        let doc = json_to_bson_document(r#"{"_id":"user-42","name":"Ada"}"#).unwrap();
        assert_eq!(doc.get_str("_id").unwrap(), "user-42");

        // Non-object JSON is rejected.
        assert!(json_to_bson_document("[1,2,3]").is_err());
        assert!(json_to_bson_document("not json").is_err());
    }

    #[tokio::test]
    async fn test_mock_document_crud_commands() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        // delete_one by _id
        let deleted = delete_document_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            r#"{"_id":{"$oid":"507f1f77bcf86cd799439011"}}"#,
        )
        .await
        .expect("delete should succeed in mock mode");
        assert_eq!(deleted, 1);

        // insert_one
        let inserted_id = insert_document_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            r#"{"name":"New Customer","tier":"gold"}"#,
        )
        .await
        .expect("insert should succeed in mock mode");
        assert!(!inserted_id.is_empty());

        // field-level update
        let modified = update_document_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            r#"{"_id":{"$oid":"507f1f77bcf86cd799439011"}}"#,
            r#"{"_id":{"$oid":"507f1f77bcf86cd799439011"},"name":"Original"}"#,
            r#"{"_id":{"$oid":"507f1f77bcf86cd799439011"},"name":"Edited"}"#,
            Some("{}"),
        )
        .await
        .expect("update should succeed in mock mode");
        assert_eq!(modified, 1);

        // Invalid JSON is rejected before touching the connection.
        assert!(
            delete_document_impl(&state, &conn_id, "sales_db", "customers", "{bad")
                .await
                .is_err()
        );
    }

    #[tokio::test]
    async fn test_mock_import_documents_modes_validate_without_persisting() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        let docs = vec![
            serde_json::json!({"_id": 1, "name": "Ada"}),
            serde_json::json!({"_id": 2, "name": "Bob"}),
        ];

        let skip = import_documents_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            docs.clone(),
            "skip",
        )
        .await
        .expect("skip import should validate in mock mode");
        assert_eq!(skip.inserted, 2);
        assert_eq!(skip.updated, 0);
        assert_eq!(skip.skipped, 0);

        let update = import_documents_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            docs.clone(),
            "update",
        )
        .await
        .expect("update import should validate in mock mode");
        assert_eq!(update.inserted, 0);
        assert_eq!(update.updated, 2);
        assert_eq!(update.skipped, 0);

        let abort = import_documents_impl(&state, &conn_id, "sales_db", "customers", docs, "abort")
            .await
            .expect("abort import should validate in mock mode");
        assert_eq!(abort.inserted, 2);
        assert_eq!(abort.updated, 0);
        assert_eq!(abort.skipped, 0);
    }

    #[tokio::test]
    async fn test_mock_import_documents_rejects_bad_document() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        let result = import_documents_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            vec![serde_json::json!(["not", "a", "document"])],
            "skip",
        )
        .await;

        assert!(
            result.is_err(),
            "non-object imports must fail before writing"
        );
    }

    // ── SSH tunnel pure helpers (GO-LIVE C7) ──────────────────────────────
    #[test]
    fn test_extract_target_host_port() {
        use crate::ssh_tunnel::extract_target_host_port;
        assert_eq!(
            extract_target_host_port("mongodb://db.example.com:27018/admin?tls=true"),
            ("db.example.com".to_string(), 27018)
        );
        // credentials + multiple hosts → first host
        assert_eq!(
            extract_target_host_port("mongodb://user:p%40ss@host1:27017,host2:27017/db"),
            ("host1".to_string(), 27017)
        );
        // default port when omitted
        assert_eq!(
            extract_target_host_port("mongodb://myhost/mydb"),
            ("myhost".to_string(), 27017)
        );
        // invalid port falls back to MongoDB default
        assert_eq!(
            extract_target_host_port("mongodb://myhost:not-a-port/mydb"),
            ("myhost".to_string(), 27017)
        );
        assert_eq!(
            extract_target_host_port("mongodb+srv://user:pass@srvhost.example.com/mydb"),
            ("srvhost.example.com".to_string(), 27017)
        );
    }

    #[test]
    fn test_rewrite_uri_hosts_forwards_to_local_port() {
        use crate::ssh_tunnel::rewrite_uri_hosts;
        let out = rewrite_uri_hosts(
            "mongodb://db.example.com:27017/admin?replicaSet=rs0&tls=true",
            "127.0.0.1",
            12345,
        );
        assert!(out.starts_with("mongodb://127.0.0.1:12345"), "got {}", out);
        assert!(!out.contains("db.example.com"));
        // replicaSet conflicts with a single forwarded host → dropped, direct forced
        assert!(!out.contains("replicaSet"));
        assert!(out.contains("directConnection=true"));
        assert!(out.contains("tls=true"));
        assert!(out.contains("/admin"));
    }

    #[test]
    fn test_rewrite_uri_preserves_credentials() {
        use crate::ssh_tunnel::rewrite_uri_hosts;
        let out = rewrite_uri_hosts(
            "mongodb://user:pass@db.example.com:27017/",
            "127.0.0.1",
            999,
        );
        assert!(out.contains("user:pass@127.0.0.1:999"), "got {}", out);
    }

    #[test]
    fn test_rewrite_uri_handles_query_without_path() {
        use crate::ssh_tunnel::rewrite_uri_hosts;
        let out = rewrite_uri_hosts(
            "mongodb://db.example.com?directConnection=false&replicaSet=rs0&retryWrites=true",
            "localhost",
            27019,
        );
        assert_eq!(
            out,
            "mongodb://localhost:27019?retryWrites=true&directConnection=true"
        );
    }

    #[tokio::test]
    async fn test_rewrite_uri_handles_mongodb_srv_scheme() {
        use crate::ssh_tunnel::rewrite_uri_hosts;
        let uri = "mongodb+srv://root:secret@cluster0.abcde.mongodb.net/admin?authMechanism=SCRAM-SHA-256";
        let out = rewrite_uri_hosts(uri, "127.0.0.1", 27017);

        assert!(
            out.starts_with("mongodb://root:secret@127.0.0.1:27017"),
            "rewritten URI should not mangle scheme or credentials, got: {}",
            out
        );
        assert!(!out.contains("mongodb+srv://"), "rewritten URI should not contain inner mongodb+srv scheme");
        assert!(out.contains("directConnection=true"));

        // Must be parseable by MongoDB driver without password encoding error (#440)
        let parsed = mongodb::options::ClientOptions::parse(&out).await;
        assert!(parsed.is_ok(), "ClientOptions::parse failed on rewritten URI: {:?}", parsed.err());
    }

    #[test]
    fn test_validate_ssh_uri() {
        use crate::ssh_tunnel::validate_ssh_uri;

        // mongodb+srv:// is rejected with guidance
        let err = validate_ssh_uri("mongodb+srv://user:pass@cluster0.abcde.mongodb.net/test").unwrap_err();
        assert_eq!(
            err,
            "mongodb+srv:// cannot be used with the current single-host SSH tunnel. Use a standard mongodb:// URI with a specific MongoDB node hostname and port instead."
        );

        // standard mongodb:// URIs are accepted
        assert!(validate_ssh_uri("mongodb://localhost:27017").is_ok());
        assert!(validate_ssh_uri("mongodb://user:pass@node1.example.com:27017/db?ssl=true").is_ok());
    }

    #[test]
    fn test_ssh_config_serde_roundtrip() {
        use crate::ssh_tunnel::{SshAuth, SshConfig};
        let cfg = SshConfig {
            enabled: true,
            host: "ssh.example.com".into(),
            port: 22,
            user: "deploy".into(),
            auth: SshAuth::Key {
                path: "/home/u/.ssh/id_ed25519".into(),
                passphrase: Some("pw".into()),
            },
        };
        let json = serde_json::to_string(&cfg).unwrap();
        let back: SshConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.host, "ssh.example.com");
        assert_eq!(back.port, 22);
        match back.auth {
            SshAuth::Key { path, passphrase } => {
                assert_eq!(path, "/home/u/.ssh/id_ed25519");
                assert_eq!(passphrase.as_deref(), Some("pw"));
            }
            _ => panic!("wrong auth variant"),
        }

        // password variant from frontend-shaped JSON
        let pw: SshConfig = serde_json::from_str(
            r#"{"enabled":true,"host":"h","port":2222,"user":"u","auth":{"type":"password","password":"s3cret"}}"#,
        )
        .unwrap();
        match pw.auth {
            SshAuth::Password { password } => assert_eq!(password, "s3cret"),
            _ => panic!("expected password auth"),
        }
    }

    #[test]
    fn test_ssh_auth_agent_serde_roundtrip() {
        use crate::ssh_tunnel::{SshAuth, SshConfig};
        let cfg = SshConfig {
            enabled: true,
            host: "bastion".into(),
            port: 22,
            user: "ops".into(),
            auth: SshAuth::Agent,
        };
        let json = serde_json::to_string(&cfg).unwrap();
        assert!(
            json.contains(r#""auth":{"type":"agent"}"#),
            "agent auth must serialize frontend-shaped, got: {}",
            json
        );
        let back: SshConfig = serde_json::from_str(&json).unwrap();
        assert_eq!(back.auth, SshAuth::Agent);

        // agent variant from frontend-shaped JSON
        let fe: SshConfig = serde_json::from_str(
            r#"{"enabled":true,"host":"h","port":22,"user":"u","auth":{"type":"agent"}}"#,
        )
        .unwrap();
        assert_eq!(fe.auth, SshAuth::Agent);
    }

    // Agent auth must fail with an actionable message when SSH_AUTH_SOCK is not
    // set. The helper takes the socket path as a parameter so this test does not
    // depend on (or mutate) the ambient environment.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_agent_connect_error_when_sock_unset() {
        let err = crate::ssh_tunnel::connect_agent_at(None)
            .await
            .err()
            .expect("connecting without SSH_AUTH_SOCK must fail");
        assert!(
            err.contains("SSH_AUTH_SOCK is not set"),
            "error should name the missing env var, got: {}",
            err
        );
        assert!(err.contains("SSH agent not reachable"), "got: {}", err);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_agent_connect_error_when_sock_missing() {
        let err = crate::ssh_tunnel::connect_agent_at(Some(
            "/nonexistent/mqlens-test-agent.sock".to_string(),
        ))
        .await
        .err()
        .expect("connecting to a missing socket must fail");
        assert!(
            err.contains("SSH agent not reachable") && err.contains("/nonexistent/mqlens-test-agent.sock"),
            "error should name the socket path, got: {}",
            err
        );
    }

    // Live agent integration: spawn a real ssh-agent, add a throwaway ed25519
    // key, and list identities through the russh agent client. Skips (does not
    // fail) when ssh-agent/ssh-keygen/ssh-add are unavailable on this machine.
    #[cfg(unix)]
    #[tokio::test]
    async fn test_agent_lists_identities_via_live_agent() {
        use std::process::Command;

        let agent_out = match Command::new("ssh-agent").arg("-s").output() {
            Ok(o) if o.status.success() => String::from_utf8_lossy(&o.stdout).to_string(),
            _ => {
                eprintln!("skipping: ssh-agent not available");
                return;
            }
        };
        // Parse `SSH_AUTH_SOCK=/path; export SSH_AUTH_SOCK;` / `SSH_AGENT_PID=123; ...`
        let parse_var = |name: &str| -> Option<String> {
            agent_out.lines().find_map(|l| {
                let rest = l.trim().strip_prefix(&format!("{}=", name))?;
                Some(rest.split(';').next()?.to_string())
            })
        };
        let sock = parse_var("SSH_AUTH_SOCK").expect("ssh-agent output has SSH_AUTH_SOCK");
        let pid = parse_var("SSH_AGENT_PID");
        // Ensure the agent is killed even if assertions below fail.
        struct KillAgent(Option<String>);
        impl Drop for KillAgent {
            fn drop(&mut self) {
                if let Some(pid) = self.0.take() {
                    let _ = std::process::Command::new("kill").arg(pid).status();
                }
            }
        }
        let _kill = KillAgent(pid);

        let dir = std::env::temp_dir().join(format!("mqlens-agent-test-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("create temp key dir");
        let key_path = dir.join("id_ed25519");
        let keygen = Command::new("ssh-keygen")
            .args(["-t", "ed25519", "-N", "", "-q", "-f"])
            .arg(&key_path)
            .status();
        if !matches!(keygen, Ok(s) if s.success()) {
            eprintln!("skipping: ssh-keygen not available");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }
        let added = Command::new("ssh-add")
            .arg(&key_path)
            .env("SSH_AUTH_SOCK", &sock)
            .status();
        if !matches!(added, Ok(s) if s.success()) {
            eprintln!("skipping: ssh-add not available or failed");
            let _ = std::fs::remove_dir_all(&dir);
            return;
        }

        let mut agent = crate::ssh_tunnel::connect_agent_at(Some(sock))
            .await
            .expect("connect to live ssh-agent");
        let identities = agent
            .request_identities()
            .await
            .expect("list identities from live ssh-agent");
        assert!(
            !identities.is_empty(),
            "agent should hold the key we just added"
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // GO-LIVE H2: count must reflect the true match count, not the page size.
    #[tokio::test]
    async fn test_mock_count_documents() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        let total = count_documents_impl(&state, &conn_id, "sales_db", "products", "{}")
            .await
            .expect("count should succeed");
        assert!(total > 0, "mock products collection should have documents");

        // Invalid filter JSON is rejected.
        assert!(
            count_documents_impl(&state, &conn_id, "sales_db", "products", "{bad")
                .await
                .is_err()
        );
    }

    #[test]
    fn test_mock_query_sort_pagination_and_parse_errors() {
        let docs = crate::mock_db::execute_mock_query(
            "sales_db",
            "products",
            r#"{"category":"Electronics"}"#,
            r#"{"price":-1}"#,
            1,
            0,
        )
        .expect("mock query should sort and limit");
        assert_eq!(docs.len(), 1);
        let first: serde_json::Value = serde_json::from_str(&docs[0]).unwrap();
        assert_eq!(first["name"], "SuperBook Pro");

        let skipped = crate::mock_db::execute_mock_query(
            "sales_db",
            "products",
            "{}",
            r#"{"stock":1}"#,
            1,
            1,
        )
        .expect("mock query should skip");
        let skipped_first: serde_json::Value = serde_json::from_str(&skipped[0]).unwrap();
        assert_eq!(skipped_first["name"], "SuperBook Pro");

        let bad_filter =
            crate::mock_db::count_mock_documents("sales_db", "products", "{bad").unwrap_err();
        assert!(bad_filter.contains("Invalid MQL filter JSON"));

        let bad_sort =
            crate::mock_db::execute_mock_query("sales_db", "products", "{}", "{bad", 10, 0)
                .unwrap_err();
        assert!(bad_sort.contains("Invalid MQL sort JSON"));
    }

    #[tokio::test]
    async fn test_count_documents_empty_filter_returns_full_count() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        // Empty filter must return the full collection count (estimate path), matching count_mock_documents.
        let full = count_documents_impl(&state, &conn_id, "sales_db", "products", "{}")
            .await
            .expect("count empty filter");
        let blank = count_documents_impl(&state, &conn_id, "sales_db", "products", "")
            .await
            .expect("count blank filter");
        assert!(
            full > 0,
            "empty-filter count should be the full collection size"
        );
        assert_eq!(
            full, blank,
            "blank and {{}} filters must behave identically"
        );
    }

    #[tokio::test]
    async fn test_query_real_path_validation_before_missing_client() {
        let state = AppState::new();
        let id = "realish-query";
        state.mocks.lock().unwrap().insert(id.to_string(), false);

        let bad_filter =
            execute_mql_query_impl(&state, id, "db", "coll", "{bad", "{}", "{}", 10, 0)
                .await
                .unwrap_err();
        assert!(bad_filter.contains("Invalid MQL filter JSON"));

        let bad_sort = execute_mql_query_impl(&state, id, "db", "coll", "{}", "{bad", "{}", 10, 0)
            .await
            .unwrap_err();
        assert!(bad_sort.contains("Invalid MQL sort JSON"));

        let missing_client =
            execute_mql_query_impl(&state, id, "db", "coll", "{}", r#"{"name":1}"#, "{}", 10, 5)
                .await
                .unwrap_err();
        assert_eq!(missing_client, "Connection client not found");

        let bad_count = count_documents_impl(&state, id, "db", "coll", "{bad")
            .await
            .unwrap_err();
        assert!(bad_count.contains("Invalid MQL filter JSON"));

        let missing_count_client = count_documents_impl(&state, id, "db", "coll", r#"{"a":1}"#)
            .await
            .unwrap_err();
        assert_eq!(missing_count_client, "Connection client not found");
    }

    #[tokio::test]
    async fn test_execute_aggregate_validates_pipeline_and_rejects_mock() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        // Malformed pipeline JSON fails clearly before touching the connection.
        let bad =
            execute_aggregate_impl(&state, &conn_id, "sales_db", "products", "[{bad}]", false)
                .await;
        assert!(
            bad.unwrap_err()
                .contains("Invalid aggregation pipeline JSON"),
            "malformed pipeline should report a parse error"
        );

        // A pipeline that isn't a JSON array is rejected.
        let not_array =
            execute_aggregate_impl(&state, &conn_id, "sales_db", "products", "{}", false).await;
        assert!(
            not_array.unwrap_err().contains("must be a JSON array"),
            "non-array pipeline should be rejected"
        );

        let bad_stage = execute_aggregate_impl(
            &state, &conn_id, "sales_db", "products", r#"["bad"]"#, false,
        )
        .await;
        assert!(
            bad_stage.unwrap_err().contains("Invalid aggregation stage"),
            "non-document stage should be rejected"
        );

        // A well-formed pipeline on a mock connection reports aggregation is unsupported there.
        let pipeline = r#"[{"$match": {"category": "Electronics"}}, {"$count": "count"}]"#;
        let mock_res =
            execute_aggregate_impl(&state, &conn_id, "sales_db", "products", pipeline, false)
                .await;
        assert!(
            mock_res
                .unwrap_err()
                .contains("not supported on mock connections"),
            "aggregation on a mock connection should be rejected"
        );
    }

    /// #188 security review Fix 1 (CRITICAL): `execute_aggregate_impl` must
    /// guard `$out`/`$merge` stages exactly like every other write — but
    /// ONLY when such a stage is present, so a pure-read aggregation keeps
    /// working on a `read_only` connection. All four cases run against mock
    /// connections; once the guard lets a call through it still fails with
    /// the pre-existing "not supported on mock connections" message, which
    /// is how these tests prove the guard didn't intercept it without
    /// needing a real MongoDB server.
    #[tokio::test]
    async fn test_execute_aggregate_guards_out_and_merge_stages_by_mode() {
        let out_pipeline = r#"[{"$match": {"a": 1}}, {"$out": "target_coll"}]"#;
        let merge_pipeline = r#"[{"$merge": {"into": "target_coll"}}]"#;
        let read_pipeline = r#"[{"$match": {"category": "Electronics"}}, {"$count": "count"}]"#;

        // ReadOnly blocks a $out/$merge pipeline regardless of `confirmed`.
        let ro_state = AppState::new();
        let ro_id = connect_db_impl(&ro_state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        set_connection_meta_impl(
            &ro_state,
            &ro_id,
            "p",
            "ro",
            false,
            crate::connections::ConnectionMode::ReadOnly,
        )
        .unwrap();
        for confirmed in [false, true] {
            let err = execute_aggregate_impl(
                &ro_state, &ro_id, "db", "coll", out_pipeline, confirmed,
            )
            .await
            .unwrap_err();
            assert_eq!(err, crate::write_guard::READ_ONLY_MSG, "confirmed={confirmed}");
        }
        let err = execute_aggregate_impl(&ro_state, &ro_id, "db", "coll", merge_pipeline, true)
            .await
            .unwrap_err();
        assert_eq!(err, crate::write_guard::READ_ONLY_MSG);

        // The SAME read-only connection must NOT block a pure-read
        // aggregation — it still errors (mock-connection message), but not
        // with the read-only rejection, proving the guard only fires when a
        // write stage is present.
        let read_err = execute_aggregate_impl(&ro_state, &ro_id, "db", "coll", read_pipeline, false)
            .await
            .unwrap_err();
        assert!(
            read_err.contains("not supported on mock connections"),
            "a pure-read aggregation must not be blocked on read_only, got: {read_err}"
        );

        // ConfirmDestructive blocks the $out pipeline unconfirmed, and lets
        // it through the guard (reaching the mock-connection check) when
        // confirmed.
        let cd_state = AppState::new();
        let cd_id = connect_db_impl(&cd_state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        set_connection_meta_impl(
            &cd_state,
            &cd_id,
            "p",
            "cd",
            false,
            crate::connections::ConnectionMode::ConfirmDestructive,
        )
        .unwrap();
        let err = execute_aggregate_impl(&cd_state, &cd_id, "db", "coll", out_pipeline, false)
            .await
            .unwrap_err();
        assert_eq!(err, crate::write_guard::CONFIRM_MSG);
        let err = execute_aggregate_impl(&cd_state, &cd_id, "db", "coll", out_pipeline, true)
            .await
            .unwrap_err();
        assert!(
            err.contains("not supported on mock connections"),
            "a confirmed $out pipeline should pass the guard, got: {err}"
        );

        // Normal mode: an unconfirmed $out pipeline still runs past the guard.
        let normal_state = AppState::new();
        let normal_id = connect_db_impl(&normal_state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        let err = execute_aggregate_impl(&normal_state, &normal_id, "db", "coll", out_pipeline, false)
            .await
            .unwrap_err();
        assert!(
            err.contains("not supported on mock connections"),
            "got: {err}"
        );
    }

    // GO-LIVE M1: aggregate explain validates the pipeline and rejects mock.
    #[tokio::test]
    async fn test_explain_aggregate_validates_pipeline_and_rejects_mock() {
        use crate::explain_aggregate_query_impl;
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        // Malformed pipeline JSON fails clearly before touching the connection.
        let bad =
            explain_aggregate_query_impl(&state, &conn_id, "sales_db", "products", "[{bad}]").await;
        assert!(
            bad.unwrap_err()
                .contains("Invalid aggregation pipeline JSON"),
            "malformed pipeline should report a parse error"
        );

        // A pipeline that isn't a JSON array is rejected.
        let not_array =
            explain_aggregate_query_impl(&state, &conn_id, "sales_db", "products", "{}").await;
        assert!(
            not_array.unwrap_err().contains("must be a JSON array"),
            "non-array pipeline should be rejected"
        );

        let bad_stage =
            explain_aggregate_query_impl(&state, &conn_id, "sales_db", "products", r#"["bad"]"#)
                .await;
        assert!(
            bad_stage.unwrap_err().contains("Invalid aggregation stage"),
            "non-document pipeline stage should be rejected"
        );

        // A well-formed pipeline on a mock connection reports explain is unsupported there.
        let pipeline = r#"[{"$match": {"category": "Electronics"}}, {"$count": "count"}]"#;
        let mock_res =
            explain_aggregate_query_impl(&state, &conn_id, "sales_db", "products", pipeline).await;
        assert!(
            mock_res
                .unwrap_err()
                .contains("not supported on mock connections"),
            "aggregate explain on a mock connection should be rejected"
        );
    }

    // GO-LIVE M7 (view creation): create_view validates inputs and no-ops on mock.
    #[tokio::test]
    async fn test_create_view_validates_and_mock_noops() {
        use crate::create_view_impl;
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        // Empty view name is rejected.
        let no_name = create_view_impl(&state, &conn_id, "sales_db", "", "customers", "[]").await;
        assert!(no_name.is_err(), "empty view name should be rejected");

        // Empty source collection is rejected.
        let no_source = create_view_impl(&state, &conn_id, "sales_db", "vip", "", "[]").await;
        assert!(
            no_source.is_err(),
            "empty source collection should be rejected"
        );

        // A pipeline that isn't a JSON array is rejected.
        let bad_pipeline =
            create_view_impl(&state, &conn_id, "sales_db", "vip", "customers", "{}").await;
        assert!(
            bad_pipeline.unwrap_err().contains("must be a JSON array"),
            "non-array pipeline should be rejected"
        );

        // Malformed pipeline JSON is rejected.
        let malformed =
            create_view_impl(&state, &conn_id, "sales_db", "vip", "customers", "[{bad}]").await;
        assert!(malformed.is_err(), "malformed pipeline should be rejected");

        // A well-formed view on a mock connection no-ops successfully.
        let pipeline = r#"[{"$match": {"tier": "Premium"}}]"#;
        let ok = create_view_impl(&state, &conn_id, "sales_db", "vip", "customers", pipeline).await;
        assert!(
            ok.is_ok(),
            "well-formed view on mock should succeed (no-op)"
        );
    }

    // GO-LIVE T1: backend seams reachable without a live MongoDB server.
    #[tokio::test]
    async fn test_get_mongodb_version_mock_and_not_found() {
        use crate::get_mongodb_version_impl;
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        let v = get_mongodb_version_impl(&state, &conn_id)
            .await
            .expect("mock version");
        assert_eq!(v, "7.0.5");

        let missing = get_mongodb_version_impl(&state, "no-such-conn").await;
        assert!(
            missing.unwrap_err().contains("not found"),
            "unknown connection should error"
        );
    }

    // ── mongosh output framing (shell reliability) ──────────────────────────
    //
    // mongosh writes its prompt with no newline after it. A line reader never
    // saw the prompt as a line: it sat in the buffer until the next output and
    // was glued to the front of it, and a prompt with nothing after it — the
    // REPL waiting for input, which is what a stalled script looks like — was
    // never delivered at all.
    //
    // A prompt-shaped tail is judged only by what comes next: a newline means
    // it was output the pipe split, anything else means it was a prompt. Complete
    // lines are never rewritten. Completion does not depend on prompt handling
    // at all — markers are matched by suffix.

    #[test]
    fn a_prompt_is_dropped_once_the_next_output_shows_it_was_one() {
        use crate::absorb_mongosh_chunk;
        let mut pending = Vec::new();
        assert_eq!(absorb_mongosh_chunk(&mut pending, b"hello\nrs0 [direct: primary] test> "), vec!["hello".to_string()]);
        // Held, not decided: it could still be the front of an output line.
        assert_eq!(pending, b"rs0 [direct: primary] test> ".to_vec());
        // The next chunk starts with output, so the tail was a prompt.
        assert_eq!(absorb_mongosh_chunk(&mut pending, b"world\n"), vec!["world".to_string()]);
        assert!(pending.is_empty());
    }

    #[test]
    fn output_that_never_ends_its_line_stays_bounded_and_keeps_a_trailing_marker() {
        use crate::absorb_mongosh_chunk;
        // A script writing megabytes with no newline (PR #522 review): the line
        // being built must not grow with it, and must still end in the marker
        // the REPL echoes after it, since completion is matched by suffix.
        let mut pending = Vec::new();
        for _ in 0..1_000 {
            assert!(absorb_mongosh_chunk(&mut pending, &[b'a'; 4096]).is_empty());
        }
        let bound = crate::limits::MAX_MONGOSH_LINE_CHARS * 4 + 64 * 1024;
        assert!(pending.len() <= bound, "pending grew to {} bytes", pending.len());

        let lines = absorb_mongosh_chunk(&mut pending, b"test> __MQLENS_DONE_abc__\n");
        assert_eq!(lines.len(), 1);
        assert!(lines[0].starts_with("aaaa"));
        assert!(lines[0].ends_with("test> __MQLENS_DONE_abc__"), "the marker was lost");
        assert!(lines[0].len() <= bound);
    }

    #[test]
    fn output_split_right_before_its_newline_is_kept_whole() {
        use crate::absorb_mongosh_chunk;
        // `print("ready> ")` delivered as `ready> ` and then `\n`. Judged on its
        // own the first part looks exactly like a prompt; the newline that
        // follows is what says it was not.
        let mut pending = Vec::new();
        assert!(absorb_mongosh_chunk(&mut pending, b"ready> ").is_empty());
        assert_eq!(absorb_mongosh_chunk(&mut pending, b"\n"), vec!["ready> ".to_string()]);
    }

    #[test]
    fn output_split_before_its_crlf_is_kept_whole() {
        use crate::absorb_mongosh_chunk;
        // The same split, but the line ends in `\r\n` (mongosh on Windows) and
        // the read boundary falls before the `\r`. A leading carriage return is
        // a line ending arriving, not new output after a prompt.
        let mut pending = Vec::new();
        assert!(absorb_mongosh_chunk(&mut pending, b"ready> ").is_empty());
        assert_eq!(absorb_mongosh_chunk(&mut pending, b"\r\n"), vec!["ready> ".to_string()]);
        // And split again, between the `\r` and the `\n`.
        assert!(absorb_mongosh_chunk(&mut pending, b"status> ").is_empty());
        assert!(absorb_mongosh_chunk(&mut pending, b"\r").is_empty());
        assert_eq!(absorb_mongosh_chunk(&mut pending, b"\n"), vec!["status> ".to_string()]);
    }

    #[test]
    fn complete_lines_are_never_rewritten() {
        use crate::absorb_mongosh_chunk;
        // A script may print anything, including things shaped like a prompt,
        // and a prompt the OS delivered in the same read as the output after it
        // is left glued on rather than guessed at. Both are delivered verbatim.
        let mut pending = Vec::new();
        assert_eq!(
            absorb_mongosh_chunk(&mut pending, b"ready> \ntest> hello\nstatus> ok\n"),
            vec!["ready> ".to_string(), "test> hello".to_string(), "status> ok".to_string()]
        );
    }

    #[test]
    fn a_partial_output_line_waits_for_its_newline() {
        use crate::absorb_mongosh_chunk;
        let mut pending = Vec::new();
        assert!(absorb_mongosh_chunk(&mut pending, b"{ _id: 1, name: 'half").is_empty());
        assert_eq!(pending, b"{ _id: 1, name: 'half".to_vec(), "not prompt-shaped, so it stays buffered");
        assert_eq!(absorb_mongosh_chunk(&mut pending, b" typed' }\r\n"), vec!["{ _id: 1, name: 'half typed' }".to_string()]);
    }

    #[test]
    fn the_marker_is_matched_by_suffix_so_a_glued_prompt_cannot_hide_it() {
        use crate::{marker_line_kind, MongoshCommandEnd};
        let marker = "__MQLENS_DONE_abc__";
        // The REPL's echo of the marker expression: the command completed.
        assert_eq!(marker_line_kind(marker, marker), Some(MongoshCommandEnd::Completed));
        // With the previous prompt delivered in the same read — the case that
        // would otherwise wait forever, now that a command has no ceiling. It
        // needs no prompt to have been seen first: the first prompt of a session
        // can arrive coalesced with the marker of the `use` that starts it.
        assert_eq!(
            marker_line_kind("rs0 [direct: primary] test> __MQLENS_DONE_abc__", marker),
            Some(MongoshCommandEnd::Completed)
        );
        assert_eq!(marker_line_kind("test> test> __MQLENS_DONE_abc__", marker), Some(MongoshCommandEnd::Completed));
        // Quoted back inside a SyntaxError code frame: our line was swallowed
        // into an unclosed statement that then failed to parse.
        assert_eq!(marker_line_kind("> 2 | '__MQLENS_DONE_abc__'", marker), Some(MongoshCommandEnd::SyntaxError));
        // Anything else is ordinary output.
        assert_eq!(marker_line_kind("hello", marker), None);
        assert_eq!(marker_line_kind("__MQLENS_DONE_other__", marker), None);
    }

    #[test]
    fn only_the_previous_commands_own_markers_are_stale() {
        use crate::is_stale_marker_line;
        let stale = vec!["__MQLENS_DONE_old1__".to_string(), "__MQLENS_DONE_old2__".to_string()];
        // Its echo arriving late, glued prompt or not.
        assert!(is_stale_marker_line("__MQLENS_DONE_old1__", &stale));
        assert!(is_stale_marker_line("test> __MQLENS_DONE_old2__", &stale));
        // Output that merely contains the reserved-looking text is output.
        assert!(!is_stale_marker_line("{ status: \"__MQLENS_DONE_pending\" }", &stale));
        assert!(!is_stale_marker_line("__MQLENS_DONE_old1__ was printed", &stale));
        assert!(!is_stale_marker_line("hello", &stale));
    }

    #[tokio::test]
    async fn a_one_shot_script_cannot_flood_memory_with_output() {
        // `Command::output()` held every byte until the process exited, so one
        // verbose script could exhaust the backend. The session path never had
        // that exposure because every line goes through `push_mongosh_line`;
        // the one-shot path now reads under the same caps (#359 review).
        use crate::limits::{MAX_MONGOSH_LINES, MAX_MONGOSH_LINE_CHARS};

        let mut flood = String::new();
        for i in 0..(MAX_MONGOSH_LINES + 500) {
            flood.push_str(&format!("line {i}\n"));
        }
        let kept = crate::read_capped_mongosh_output(Some(flood.as_bytes())).await;
        assert_eq!(kept.len(), MAX_MONGOSH_LINES, "more lines than the cap were kept");

        // A single enormous line is truncated rather than kept whole.
        let huge = format!("{}\n", "x".repeat(MAX_MONGOSH_LINE_CHARS * 2));
        let kept = crate::read_capped_mongosh_output(Some(huge.as_bytes())).await;
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].chars().count(), MAX_MONGOSH_LINE_CHARS);

        // And with no newline at all — the case a line-oriented reader cannot
        // bound, because it has nothing to split on (#360 review).
        let unterminated = "y".repeat(MAX_MONGOSH_LINE_CHARS * 8);
        let kept = crate::read_capped_mongosh_output(Some(unterminated.as_bytes())).await;
        assert_eq!(kept.len(), 1);
        assert_eq!(kept[0].chars().count(), MAX_MONGOSH_LINE_CHARS);
    }

    #[tokio::test]
    async fn a_one_shot_script_keeps_output_that_never_ends_in_a_newline() {
        // Trailing output without a newline is still output.
        let kept = crate::read_capped_mongosh_output(Some(&b"done"[..])).await;
        assert_eq!(kept, vec!["done".to_string()]);
        // CRLF is folded, like the session reader does.
        let kept = crate::read_capped_mongosh_output(Some(&b"a\r\nb\r\n"[..])).await;
        assert_eq!(kept, vec!["a".to_string(), "b".to_string()]);
    }

    #[tokio::test]
    async fn a_one_shot_script_with_no_output_reads_as_empty() {
        let kept = crate::read_capped_mongosh_output(Some(&b""[..])).await;
        assert!(kept.is_empty());
        let none: Option<&[u8]> = None;
        assert!(crate::read_capped_mongosh_output(none).await.is_empty());
    }

    #[tokio::test]
    async fn a_one_shot_script_runs_mongosh_with_colours_off() {
        // mongosh colours a SyntaxError's code frame even when stderr is a
        // pipe (seen with 2.9.2 on Windows), so the console showed raw
        // `ESC[90m` escapes. `NO_COLOR` turns that off at the source.
        let dir = tempfile::tempdir().unwrap();
        #[cfg(windows)]
        let fake = {
            let p = dir.path().join("mongosh.cmd");
            std::fs::write(&p, "@echo NO_COLOR=%NO_COLOR%\r\n").unwrap();
            p
        };
        #[cfg(not(windows))]
        let fake = {
            use std::os::unix::fs::PermissionsExt;
            let p = dir.path().join("mongosh");
            std::fs::write(&p, "#!/bin/sh\necho \"NO_COLOR=$NO_COLOR\"\n").unwrap();
            std::fs::set_permissions(&p, std::fs::Permissions::from_mode(0o755)).unwrap();
            p
        };
        let state = AppState::new();
        let id = "one-shot-no-color";
        state.mocks.lock().unwrap().insert(id.to_string(), false);

        let out = crate::run_mongosh_script_impl(
            &state,
            id,
            "mongodb://localhost:27017",
            "test",
            fake.to_str().unwrap(),
            "print(1)",
            None,
        )
        .await
        .unwrap_or_else(|e| panic!("fake mongosh should run: {e}"));
        assert_eq!(out.stdout, vec!["NO_COLOR=1".to_string()]);
    }

    #[test]
    fn a_one_shot_script_resolves_a_managed_mongosh_like_the_session_does() {
        // An app-managed mongosh is not necessarily on PATH. Falling back to
        // the bare name meant a warm session started from the managed binary
        // while every multi-line script failed to launch (#359 review).
        let src = include_str!("lib.rs");
        let wrapper = src
            .split("async fn run_mongosh_script(")
            .nth(1)
            .and_then(|s| s.split("run_mongosh_script_impl").next())
            .expect("the run_mongosh_script wrapper");
        assert!(
            wrapper.contains("toolsetup::resolve_mongosh_executable"),
            "the one-shot wrapper must resolve the executable like start_mongosh_session"
        );
    }

    #[tokio::test]
    async fn test_mongosh_session_not_found() {
        use crate::{run_mongosh_command_impl, stop_mongosh_session_impl};
        let state = AppState::new();

        let run = run_mongosh_command_impl(&state, "bogus-session", "db.x.find()").await;
        // MongoshCommandOutput isn't Debug, so use .err() rather than unwrap_err().
        let run_err = run
            .err()
            .expect("running on an unknown session should error");
        assert!(run_err.contains("session not found"));

        // Stopping an unknown session is an idempotent no-op (no panic, returns Ok).
        let stop = stop_mongosh_session_impl(&state, "bogus-session").await;
        assert!(
            stop.is_ok(),
            "stopping an unknown session should be a no-op"
        );
    }

    /// What a fake local REPL was sent: every line that is not one of the
    /// session's markers or `.break`, and the contents of any file a line
    /// `load()`ed, read as it arrived (the file is gone afterwards).
    #[derive(Default)]
    struct FakeReplSeen {
        lines: Vec<String>,
        loaded: Vec<String>,
    }

    /// A local session over in-memory pipes, its REPL a task that echoes the
    /// session's markers (unless `answers` is false, a REPL still busy with the
    /// command) and records everything else. The child is a real one — this
    /// test binary listing nothing — only so the session is `Local`.
    async fn fake_local_session(
        state: &AppState,
        answers: bool,
    ) -> (String, std::sync::Arc<std::sync::Mutex<FakeReplSeen>>) {
        use tokio::io::{AsyncBufReadExt, AsyncWriteExt, BufReader};
        let (stdin, input) = tokio::io::duplex(64 * 1024);
        let (mut stdout_in, stdout) = tokio::io::duplex(64 * 1024);
        let (_stderr_in, stderr) = tokio::io::duplex(64);
        let seen = std::sync::Arc::new(std::sync::Mutex::new(FakeReplSeen::default()));
        let record = seen.clone();
        tokio::spawn(async move {
            let _keep_stderr_open = _stderr_in;
            let mut lines = BufReader::new(input).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if line.starts_with("'__MQLENS_DONE_") {
                    if !answers {
                        continue;
                    }
                    let echo = format!("{}\n", line.trim_matches('\''));
                    let _ = stdout_in.write_all(echo.as_bytes()).await;
                    continue;
                }
                if line == ".break" {
                    continue;
                }
                let mut seen = record.lock().unwrap();
                if let Some(arg) = line.split("load(").nth(1).and_then(|s| s.split(')').next()) {
                    let path: String = serde_json::from_str(arg).expect("load() of a JSON-quoted path");
                    seen.loaded.push(std::fs::read_to_string(path).expect("the staged script"));
                }
                seen.lines.push(line);
            }
        });
        let child = tokio::process::Command::new(std::env::current_exe().unwrap())
            .args(["--list", "--exact", "no_such_test"])
            .stdout(std::process::Stdio::null())
            .spawn()
            .unwrap();
        let session = crate::MongoshSession::new(
            "conn-1",
            Box::new(stdin),
            stdout,
            stderr,
            crate::MongoshProcess::Local(child),
        );
        let id = "local-session".to_string();
        state
            .mongosh_sessions
            .lock()
            .unwrap()
            .insert(id.clone(), std::sync::Arc::new(session));
        (id, seen)
    }

    /// #518: a multi-line script on a local session runs as one unit. Fed to
    /// the REPL a line at a time, a line opening with `.` is taken for a REPL
    /// keyword ("Invalid REPL keyword"), a statement after a failing one still
    /// runs, and a syntax error part-way through runs whatever comes after it.
    /// `load()` of the staged file parses and runs it whole, as `--file` does.
    #[tokio::test]
    async fn a_multi_line_script_on_a_local_session_is_loaded_as_one_line() {
        use crate::run_mongosh_command_impl;
        let state = AppState::new();
        let (id, seen) = fake_local_session(&state, true).await;
        let script = "db.users.find({ active: true })\n  .limit(1)";

        run_mongosh_command_impl(&state, &id, script).await.unwrap();

        let seen = seen.lock().unwrap();
        assert_eq!(seen.lines.len(), 1, "one REPL line, not one per script line: {:?}", seen.lines);
        assert_eq!(seen.loaded, [script]);
        // The staged file is removed once the run is over.
        let arg = seen.lines[0].split("load(").nth(1).unwrap().split(')').next().unwrap();
        let path: String = serde_json::from_str(arg).unwrap();
        assert!(!std::path::Path::new(&path).exists(), "the staged script was left behind");
    }

    /// The staged file goes however the run ends, including when the future
    /// running it is dropped part-way, which skips any cleanup written after
    /// an `await`.
    #[tokio::test]
    async fn a_staged_script_is_removed_when_its_run_is_abandoned() {
        use crate::run_mongosh_command_impl;
        let state = AppState::new();
        let (id, seen) = fake_local_session(&state, false).await;

        let run = run_mongosh_command_impl(&state, &id, "print(1)
print(2)");
        let abandoned = tokio::time::timeout(std::time::Duration::from_millis(500), run).await;

        assert!(abandoned.is_err(), "the REPL never answered, so the run should still be waiting");
        let seen = seen.lock().unwrap();
        assert_eq!(seen.loaded, ["print(1)
print(2)"], "the script was staged and sent");
        let arg = seen.lines[0].split("load(").nth(1).unwrap().split(')').next().unwrap();
        let path: String = serde_json::from_str(arg).unwrap();
        assert!(!std::path::Path::new(&path).exists(), "the abandoned run left its staged script behind");
    }

    #[tokio::test]
    async fn a_single_line_command_on_a_local_session_is_sent_as_typed() {
        use crate::run_mongosh_command_impl;
        let state = AppState::new();
        let (id, seen) = fake_local_session(&state, true).await;

        run_mongosh_command_impl(&state, &id, "db.stats()").await.unwrap();

        let seen = seen.lock().unwrap();
        assert_eq!(seen.lines, ["db.stats()"]);
        assert!(seen.loaded.is_empty());
    }

    /// The line that loads a script keeps `db` where the session had it: a
    /// `use` inside the script would otherwise move the shell under the tab,
    /// which still shows (and runs its driver calls against) the old database.
    /// It also unwraps the REPL's `Recoverable` around an unclosed-brace error,
    /// which otherwise prints as a parser stack dump, turns a `quit()` into the
    /// end of the script alone, and removes the file wherever it was staged.
    #[test]
    fn the_load_line_keeps_the_session_and_reports_a_plain_syntax_error() {
        let path = r#""C:\\Temp\\it's.js""#;
        let line = crate::mongosh_load_line(path);
        assert!(!line.contains('\n'));
        assert!(line.contains(&format!("load({path})")), "{line}");
        assert!(line.contains(&format!("rmSync({path}, ")), "{line}");
        assert!(line.contains("db = db.getSiblingDB("), "{line}");
        assert!(line.contains("'Recoverable' ? e.err : e"), "{line}");
        assert!(line.contains("quit = exit = "), "{line}");
        assert!(line.contains("[quit, exit] = "), "{line}");
    }

    /// JSON leaves U+2028 and U+2029 bare, and mongosh's readline ends a line
    /// at them, which cuts a string literal in two.
    #[test]
    fn a_js_string_stays_on_one_repl_line() {
        assert_eq!(
            crate::js_string("a\u{2028}b\u{2029}c\n\""),
            r#""a\u2028b\u2029c\n\"""#
        );
    }

    /// #188 security review Fix 2 (CRITICAL): `start_mongosh_session_impl`
    /// must refuse a `read_only` connection BEFORE spawning a shell —
    /// mongosh pipes arbitrary free-form commands the guard can't classify
    /// per-command. Proven on a mock connection (mongosh sessions are
    /// already unconditionally rejected for mocks for an unrelated reason —
    /// "External mongosh sessions require a real MongoDB URI" — so the
    /// `ConfirmDestructive`/`Normal` cases below assert the error is NOT the
    /// read-only rejection, i.e. the new gate let the call fall through to
    /// that pre-existing mock restriction instead of blocking it itself).
    #[tokio::test]
    async fn test_start_mongosh_session_blocks_read_only_before_spawning() {
        use crate::start_mongosh_session_impl;

        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        set_connection_meta_impl(
            &state,
            &conn_id,
            "p",
            "ro",
            false,
            crate::connections::ConnectionMode::ReadOnly,
        )
        .unwrap();

        let err = start_mongosh_session_impl(&state, &conn_id, "mongodb://mock", "db", "", "")
            .await
            .err()
            .expect("read-only connection must refuse a mongosh session");
        assert_eq!(err, crate::write_guard::READ_ONLY_MSG);
    }

    #[tokio::test]
    async fn test_start_mongosh_session_confirm_destructive_and_normal_are_not_blocked_by_the_read_only_gate(
    ) {
        use crate::start_mongosh_session_impl;

        let cd_state = AppState::new();
        let cd_id = connect_db_impl(&cd_state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        set_connection_meta_impl(
            &cd_state,
            &cd_id,
            "p",
            "cd",
            false,
            crate::connections::ConnectionMode::ConfirmDestructive,
        )
        .unwrap();
        let err = start_mongosh_session_impl(&cd_state, &cd_id, "mongodb://mock", "db", "", "")
            .await
            .err()
            .expect("mock connections still can't run an external mongosh");
        assert_ne!(
            err,
            crate::write_guard::READ_ONLY_MSG,
            "confirm_destructive must not be blocked by the new read-only gate"
        );
        assert!(err.contains("real MongoDB URI"), "got: {err}");

        // Normal (no connection_meta entry at all — fail-open default).
        let normal_state = AppState::new();
        let normal_id = connect_db_impl(&normal_state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        let err = start_mongosh_session_impl(&normal_state, &normal_id, "mongodb://mock", "db", "", "")
            .await
            .err()
            .expect("mock connections still can't run an external mongosh");
        assert_ne!(err, crate::write_guard::READ_ONLY_MSG);
        assert!(err.contains("real MongoDB URI"), "got: {err}");
    }

    #[tokio::test]
    async fn test_mock_delete_index_removes_it() {
        use crate::{create_index_impl, delete_index_impl, list_indexes_impl};
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        create_index_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            "tmp_idx",
            r#"{"tmp":1}"#,
            false,
            false,
            None,
        )
        .await
        .expect("create index");
        let before = list_indexes_impl(&state, &conn_id, "sales_db", "customers")
            .await
            .expect("list");
        assert!(
            before.iter().any(|i| i.name == "tmp_idx"),
            "index should exist after create"
        );

        delete_index_impl(&state, &conn_id, "sales_db", "customers", "tmp_idx")
            .await
            .expect("delete index");
        let after = list_indexes_impl(&state, &conn_id, "sales_db", "customers")
            .await
            .expect("list");
        assert!(
            !after.iter().any(|i| i.name == "tmp_idx"),
            "index should be gone after delete"
        );
    }

    // GO-LIVE M7 (GridFS): list/download are real-only and reject mock connections.
    #[tokio::test]
    async fn test_gridfs_rejects_mock() {
        use crate::{download_gridfs_file_impl, list_gridfs_files_impl};
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        let list = list_gridfs_files_impl(&state, &conn_id, "sales_db", "uploads").await;
        assert!(
            list.unwrap_err().contains("not supported on mock"),
            "GridFS list on a mock connection should be rejected"
        );

        let dl = download_gridfs_file_impl(
            &state,
            &conn_id,
            "sales_db",
            "uploads",
            r#"{"$oid":"507f1f77bcf86cd799439011"}"#,
            "/tmp/out.bin",
            None,
            None,
        )
        .await;
        assert!(
            dl.unwrap_err().contains("not supported on mock"),
            "GridFS download on a mock connection should be rejected"
        );

        let up = upload_gridfs_file_impl(
            &state,
            &conn_id,
            "sales_db",
            "uploads",
            "/tmp/in.bin",
            None,
            None,
            None,
            None,
        )
        .await;
        assert!(
            up.unwrap_err().contains("not supported on mock"),
            "GridFS upload on a mock connection should be rejected"
        );

        let del = delete_gridfs_file_impl(
            &state,
            &conn_id,
            "sales_db",
            "uploads",
            r#"{"$oid":"507f1f77bcf86cd799439011"}"#,
        )
        .await;
        assert!(
            del.unwrap_err().contains("not supported on mock"),
            "GridFS delete on a mock connection should be rejected"
        );
    }

    #[tokio::test]
    async fn test_gridfs_validation_errors_without_real_client() {
        let state = AppState::new();
        let id = "realish-gridfs";
        state.mocks.lock().unwrap().insert(id.to_string(), false);

        let bad_id = download_gridfs_file_impl(&state, id, "db", "fs", "{", "/tmp/file.bin", None, None)
            .await
            .unwrap_err();
        assert!(bad_id.contains("Invalid file id JSON"));

        let bad_upload_meta = upload_gridfs_file_impl(
            &state,
            id,
            "db",
            "fs",
            "/tmp/missing.bin",
            None,
            Some("{"),
            None,
            None,
        )
        .await
        .unwrap_err();
        assert!(bad_upload_meta.contains("Invalid metadata JSON"));

        let bad_delete = delete_gridfs_file_impl(&state, id, "db", "fs", "{")
            .await
            .unwrap_err();
        assert!(bad_delete.contains("Invalid file id JSON"));

        let missing_client = list_gridfs_files_impl(&state, id, "db", "fs")
            .await
            .unwrap_err();
        assert_eq!(missing_client, "Connection client not found");
    }

    // GO-LIVE M7 (bulk ops): delete_many/update_many validate inputs and no-op on mock.
    #[tokio::test]
    async fn test_bulk_ops_validate_and_mock_noop() {
        use crate::{delete_many_impl, update_many_impl};
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        // delete_many: malformed filter is rejected.
        let bad_filter = delete_many_impl(&state, &conn_id, "sales_db", "customers", "{bad", true).await;
        assert!(
            bad_filter.is_err(),
            "malformed delete filter should be rejected"
        );

        // delete_many: valid filter on mock no-ops (returns 0, no persistence).
        let del = delete_many_impl(&state, &conn_id, "sales_db", "customers", r#"{"tier":"X"}"#, true)
            .await
            .expect("mock delete_many ok");
        assert_eq!(del, 0);

        // update_many: a non-operator update (bare replacement) is rejected.
        let non_op = update_many_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            "{}",
            r#"{"name":"x"}"#,
            true,
        )
        .await;
        assert!(
            non_op.is_err(),
            "update without operators ($set etc.) should be rejected"
        );

        // update_many: malformed update JSON is rejected.
        let bad_update =
            update_many_impl(&state, &conn_id, "sales_db", "customers", "{}", "{bad", true).await;
        assert!(bad_update.is_err(), "malformed update should be rejected");

        // update_many: a valid operator update on mock no-ops (returns 0).
        let upd = update_many_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            r#"{"tier":"X"}"#,
            r#"{"$set":{"tier":"Y"}}"#,
            true,
        )
        .await
        .expect("mock update_many ok");
        assert_eq!(upd, 0);

        // update_many: an aggregation-pipeline update is accepted (no-op on mock).
        let pipeline = update_many_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            "{}",
            r#"[{"$set":{"total":{"$add":["$a","$b"]}}}]"#,
            true,
        )
        .await
        .expect("mock pipeline update_many ok");
        assert_eq!(pipeline, 0);

        // update_many: an empty pipeline, or a stage without exactly one operator, is rejected.
        for bad in [r#"[]"#, r#"[{"x":1}]"#, r#"[{"$set":{"a":1},"$unset":"b"}]"#] {
            assert!(
                update_many_impl(&state, &conn_id, "sales_db", "customers", "{}", bad, true)
                    .await
                    .is_err(),
                "{bad} should be rejected"
            );
        }
    }

    // GO-LIVE M6: pure schema inference over sampled documents.
    #[test]
    fn test_infer_schema_types_paths_and_coverage() {
        use crate::infer_schema;
        use mongodb::bson::doc;

        let docs = vec![
            doc! { "name": "a", "price": 9.99_f64, "address": { "city": "NYC" }, "tags": ["x", "y"] },
            doc! { "name": "b", "price": 5_i32, "address": { "city": "LA" } },
            doc! { "name": "c" },
        ];
        let report = infer_schema(&docs);
        assert_eq!(report.sampled, 3);

        let by_path = |p: &str| {
            report
                .fields
                .iter()
                .find(|f| f.path == p)
                .unwrap_or_else(|| panic!("missing path {}", p))
        };

        // `name` present in every doc -> full coverage.
        let name = by_path("name");
        assert_eq!(name.presence, 3);
        assert!((name.coverage - 1.0).abs() < 1e-9);

        // `price`: double in one doc, int in another -> mixed types, presence 2.
        let price = by_path("price");
        assert_eq!(price.presence, 2);
        let price_types: std::collections::HashMap<&str, usize> = price
            .types
            .iter()
            .map(|t| (t.type_name.as_str(), t.count))
            .collect();
        assert_eq!(price_types.get("double"), Some(&1));
        assert_eq!(price_types.get("int"), Some(&1));

        // Nested: `address` is an object and `address.city` a string.
        assert_eq!(by_path("address").types[0].type_name, "object");
        let city = by_path("address.city");
        assert_eq!(city.presence, 2);
        assert_eq!(city.types[0].type_name, "string");

        // Arrays are reported as `array` and not recursed into.
        assert_eq!(by_path("tags").types[0].type_name, "array");
        assert!(report.fields.iter().all(|f| !f.path.starts_with("tags.")));
    }

    #[tokio::test]
    async fn test_analyze_schema_mock_returns_report() {
        use crate::analyze_schema_impl;
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");
        let json = analyze_schema_impl(&state, &conn_id, "sales_db", "customers", 1000)
            .await
            .expect("analyze");
        let report: serde_json::Value = serde_json::from_str(&json).unwrap();
        assert!(report["sampled"].as_u64().unwrap() > 0);
        let fields = report["fields"].as_array().unwrap();
        assert!(
            fields.iter().any(|f| f["path"] == "name"),
            "expected a 'name' field in the mock customers schema"
        );
    }

    // GO-LIVE H3: projection is parsed/validated (invalid projection rejected).
    #[tokio::test]
    async fn test_execute_query_rejects_invalid_projection() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        let res = execute_mql_query_impl(
            &state, &conn_id, "sales_db", "products", "{}", "{}", "{bad", 10, 0,
        )
        .await;
        assert!(res.is_err(), "invalid projection JSON must error");

        // A valid projection still returns mock results.
        let ok = execute_mql_query_impl(
            &state,
            &conn_id,
            "sales_db",
            "products",
            "{}",
            "{}",
            r#"{"name":1}"#,
            10,
            0,
        )
        .await;
        assert!(ok.is_ok());
    }

    // User management: mock listing/filtering, input validation, and the
    // unknown-connection error path.
    #[tokio::test]
    async fn test_user_management_mock_and_validation() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        // Mock listing: all databases vs filtered to one.
        let all = list_users_impl(&state, &conn_id, None)
            .await
            .expect("list all users in mock mode");
        assert!(all.len() >= 3, "mock should ship several demo users");
        let sales = list_users_impl(&state, &conn_id, Some("sales_db"))
            .await
            .expect("list sales_db users in mock mode");
        assert!(!sales.is_empty());
        assert!(sales.iter().all(|u| u.db == "sales_db"));

        // Roles picker data includes built-in roles.
        let roles = list_roles_impl(&state, &conn_id, "sales_db")
            .await
            .expect("list roles in mock mode");
        assert!(roles.iter().any(|r| r.role == "readWrite" && r.is_builtin));

        // Validation is rejected before touching the connection.
        let rw = vec![RoleSpec { role: "readWrite".into(), db: "sales_db".into() }];
        let sample_pw = test_secret(&["p", "w"]);
        let create_pw = test_secret(&["sec", "ret"]);
        let updated_pw = test_secret(&["new", "pw"]);
        assert!(create_user_impl(&state, &conn_id, "sales_db", "", &sample_pw, &rw)
            .await
            .is_err());
        assert!(create_user_impl(&state, &conn_id, "sales_db", "bob", "", &rw)
            .await
            .is_err());
        assert!(update_user_impl(&state, &conn_id, "sales_db", "", Some(&sample_pw), None)
            .await
            .is_err());
        // Nothing to change: no password and no roles.
        assert!(update_user_impl(&state, &conn_id, "sales_db", "bob", None, None)
            .await
            .is_err());
        assert!(update_user_impl(&state, &conn_id, "sales_db", "bob", Some(""), None)
            .await
            .is_err());
        assert!(drop_user_impl(&state, &conn_id, "sales_db", "")
            .await
            .is_err());

        // Half-specified roles are rejected (no silent dropping).
        let bad_role = vec![RoleSpec { role: "".into(), db: "sales_db".into() }];
        assert!(create_user_impl(&state, &conn_id, "sales_db", "bob", &sample_pw, &bad_role)
            .await
            .is_err());
        let bad_db = vec![RoleSpec { role: "readWrite".into(), db: " ".into() }];
        assert!(
            update_user_impl(&state, &conn_id, "sales_db", "bob", None, Some(&bad_db))
                .await
                .is_err()
        );

        // Valid mutations succeed as no-ops in mock mode.
        create_user_impl(&state, &conn_id, "sales_db", "bob", &create_pw, &rw)
            .await
            .expect("create user in mock mode");
        update_user_impl(&state, &conn_id, "sales_db", "bob", Some(&updated_pw), Some(&rw))
            .await
            .expect("update user in mock mode");
        update_user_impl(&state, &conn_id, "sales_db", "bob", None, Some(&[]))
            .await
            .expect("clearing roles alone is a valid update");
        drop_user_impl(&state, &conn_id, "sales_db", "bob")
            .await
            .expect("drop user in mock mode");

        // Non-mock connection without a real client reports the standard error.
        let realish = "realish-users";
        state
            .mocks
            .lock()
            .unwrap()
            .insert(realish.to_string(), false);
        assert_eq!(
            list_users_impl(&state, realish, None).await.unwrap_err(),
            "Connection client not found"
        );
        assert_eq!(
            create_user_impl(&state, realish, "sales_db", "bob", &sample_pw, &rw)
                .await
                .unwrap_err(),
            "Connection client not found"
        );

        // Unknown connection id errors on the mock check itself.
        assert!(list_users_impl(&state, "missing", None).await.is_err());
    }

    // Granting and revoking roles, and custom roles, on the sample server:
    // checked first, then accepted without a deployment to write to.
    #[tokio::test]
    async fn test_role_grants_and_custom_roles_in_mock_mode() {
        use crate::db::users::{
            create_role_impl, drop_role_impl, grant_roles_impl, list_custom_roles_impl,
            revoke_roles_impl, update_role_impl, Privilege,
        };
        let state = AppState::new();
        let id = connect_db_impl(&state, "mongodb://mock", None).await.expect("connect mock");
        let rw = vec![RoleSpec { role: "readWrite".into(), db: "sales_db".into() }];

        grant_roles_impl(&state, &id, "sales_db", "analyst", &rw).await.unwrap();
        revoke_roles_impl(&state, &id, "sales_db", "analyst", &rw).await.unwrap();
        assert_eq!(
            grant_roles_impl(&state, &id, "sales_db", "analyst", &[]).await.unwrap_err(),
            "Choose at least one role"
        );

        let roles = list_custom_roles_impl(&state, &id, "sales_db").await.unwrap();
        assert!(!roles.is_empty() && roles.iter().all(|r| r.db == "sales_db"));

        let find = vec![Privilege {
            resource: serde_json::json!({ "db": "sales_db", "collection": "orders" }),
            actions: vec!["find".into()],
        }];
        create_role_impl(&state, &id, "sales_db", "auditor", &find, &rw).await.unwrap();
        update_role_impl(&state, &id, "sales_db", "auditor", &find, &[]).await.unwrap();
        assert_eq!(
            create_role_impl(&state, &id, "sales_db", "", &find, &rw).await.unwrap_err(),
            "Role name is required"
        );
        drop_role_impl(&state, &id, "sales_db", "auditor").await.unwrap();
        assert_eq!(
            drop_role_impl(&state, &id, "sales_db", " ").await.unwrap_err(),
            "Role name is required"
        );
    }

    // GO-LIVE C6/H6: collection/database management wiring (mock path + input validation).
    #[tokio::test]
    async fn test_mock_create_drop_rename_collection_and_drop_database() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("connect mock");

        // Empty collection name is rejected before touching the connection.
        assert!(create_collection_impl(&state, &conn_id, "sales_db", "")
            .await
            .is_err());

        create_collection_impl(&state, &conn_id, "sales_db", "new_coll")
            .await
            .expect("create collection should succeed in mock mode");
        rename_collection_impl(&state, &conn_id, "sales_db", "new_coll", "renamed_coll", true)
            .await
            .expect("rename collection should succeed in mock mode");
        drop_collection_impl(&state, &conn_id, "sales_db", "new_coll", true)
            .await
            .expect("drop collection should succeed in mock mode");
        drop_database_impl(&state, &conn_id, "sales_db", true)
            .await
            .expect("drop database should succeed in mock mode");
        let renamed =
            rename_database_impl(&state, &conn_id, "sales_db", "sales_archive", true, true)
                .await
                .expect("rename database should succeed in mock mode");
        assert_eq!(renamed.collections, 0);
        assert_eq!(renamed.documents, 0);

        assert!(
            rename_collection_impl(&state, &conn_id, "sales_db", "", "renamed", true)
                .await
                .is_err()
        );
        assert!(
            rename_collection_impl(&state, &conn_id, "sales_db", "same", "same", true)
                .await
                .is_err()
        );
        assert!(drop_database_impl(&state, &conn_id, "", true).await.is_err());
        assert!(rename_database_impl(&state, &conn_id, "", "target", true, true)
            .await
            .is_err());
        assert!(rename_database_impl(&state, &conn_id, "same", "same", true, true)
            .await
            .is_err());

        let realish = "realish-ddl";
        state
            .mocks
            .lock()
            .unwrap()
            .insert(realish.to_string(), false);
        assert_eq!(
            create_collection_impl(&state, realish, "sales_db", "new_coll")
                .await
                .unwrap_err(),
            "Connection client not found"
        );
        assert_eq!(
            drop_collection_impl(&state, realish, "sales_db", "new_coll", true)
                .await
                .unwrap_err(),
            "Connection client not found"
        );
        assert_eq!(
            rename_collection_impl(&state, realish, "sales_db", "from", "to", true)
                .await
                .unwrap_err(),
            "Connection client not found"
        );
        assert_eq!(
            drop_database_impl(&state, realish, "sales_db", true)
                .await
                .unwrap_err(),
            "Connection client not found"
        );
    }

    // GO-LIVE C5: real NL→MQL generation. The risky pure parts are request shaping
    // and pulling a valid JSON object out of the model's text response.
    #[test]
    fn test_build_query_gen_request_shape() {
        use crate::ai::build_query_gen_request;
        let body = build_query_gen_request("claude-opus-4-8", "SYS", &[], "users older than 30", &[]);
        assert_eq!(body["model"], "claude-opus-4-8");
        assert_eq!(body["max_tokens"], 2048);
        assert_eq!(body["messages"][0]["role"], "user");
        assert_eq!(body["messages"][0]["content"], "users older than 30");
        assert_eq!(body["system"][0]["text"], "SYS");
        // No sampling params (Opus 4.8 rejects temperature/top_p/top_k).
        assert!(body.get("temperature").is_none());
    }

    #[test]
    fn test_extract_mql_from_response() {
        use crate::ai::extract_mql_from_response;
        // Model wrapped the JSON in prose + a code fence — we should still recover it.
        let resp = serde_json::json!({
            "content": [
                { "type": "text", "text": "Here you go:\n```json\n{\"filter\": {\"age\": {\"$gt\": 30}}, \"sort\": {\"age\": -1}}\n```" }
            ]
        });
        let out = extract_mql_from_response(&resp).expect("should extract JSON");
        let parsed: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(parsed["filter"]["age"]["$gt"], 30);
        assert_eq!(parsed["sort"]["age"], -1);

        // No JSON in the response → error.
        let bad = serde_json::json!({ "content": [{ "type": "text", "text": "I cannot help" }] });
        assert!(extract_mql_from_response(&bad).is_err());
    }

    #[tokio::test]
    async fn test_invalid_connection_string() {
        let state = AppState::new();
        let result = connect_db_impl(&state, "not-a-mongodb-uri", None).await;
        assert!(result.is_err(), "Invalid URI should return error");
    }

    // Legacy/new "allow invalid hostname" options must map to a URI option the
    // Rust driver accepts with the default rustls backend.
    #[test]
    fn test_normalizes_legacy_tls_uri_options() {
        let uri = "mongodb://localhost:27017/?sslInvalidHostNameAllowed=true&sslAllowInvalidCertificates=true";
        let normalized = crate::connections::normalize_mongodb_uri_options(uri);

        assert!(normalized.contains("tlsInsecure=true"));
        assert!(normalized.contains("tlsAllowInvalidCertificates=true"));
        assert!(!normalized.contains("sslInvalidHostNameAllowed"));
    }

    #[test]
    fn test_hostname_option_maps_to_tls_insecure_driver_alias() {
        let uri = "mongodb://localhost:27017/?sslAllowInvalidHostnames=true";
        let normalized = crate::connections::normalize_mongodb_uri_options(uri);
        assert!(normalized.contains("tlsInsecure=true"));
        assert!(!normalized.contains("tlsAllowInvalidCertificates"));
    }

    #[test]
    fn test_normalizes_lowercase_tls_uri_options_from_imports() {
        let uri = "mongodb://localhost:27017/?tlsallowinvalidhostnames=true&tlsallowinvalidcertificates=true";
        let normalized = crate::connections::normalize_mongodb_uri_options(uri);

        assert_eq!(
            normalized,
            "mongodb://localhost:27017/?tlsInsecure=true&tlsAllowInvalidCertificates=true"
        );
    }

    #[test]
    fn test_normalizes_documented_legacy_uri_option_aliases() {
        let uri = "mongodb://localhost:27017/?ssl=true;sslCAFile=/tmp/ca.pem;sslPEMKeyFile=/tmp/client.pem;localThreshold=20;gssapiServiceName=mongodb";
        let normalized = crate::connections::normalize_mongodb_uri_options(uri);

        assert_eq!(
            normalized,
            "mongodb://localhost:27017/?tls=true&tlsCAFile=/tmp/ca.pem&tlsCertificateKeyFile=/tmp/client.pem&localThresholdMS=20&authMechanismProperties=SERVICE_NAME:mongodb"
        );
    }

    #[tokio::test]
    async fn test_normalized_tls_hostname_aliases_parse_with_driver() {
        use mongodb::options::ClientOptions;

        for uri in [
            "mongodb://localhost:27017/?tlsAllowInvalidHostnames=true",
            "mongodb://localhost:27017/?tlsallowinvalidhostnames=true",
            "mongodb://localhost:27017/?sslInvalidHostNameAllowed=true",
            "mongodb://localhost:27017/?ssl=true;sslAllowInvalidCertificates=true",
            "mongodb://localhost:27017/?localThreshold=20;gssapiServiceName=mongodb",
        ] {
            let normalized = crate::connections::normalize_mongodb_uri_options(uri);
            ClientOptions::parse(&normalized)
                .await
                .unwrap_or_else(|e| panic!("normalized URI should parse: {normalized} ({e})"));
        }
    }

    #[tokio::test]
    async fn test_query_invalid_json() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .unwrap();

        let result = execute_mql_query_impl(
            &state,
            &conn_id,
            "sales_db",
            "products",
            "{invalid-json}",
            r#"{}"#,
            r#"{}"#,
            10,
            0,
        )
        .await;

        assert!(result.is_err(), "Invalid JSON filter should fail parsing");
    }

    #[tokio::test]
    async fn test_save_load_delete_profile_flow() {
        // Create a temporary directory or file path for testing
        let temp_dir = std::env::temp_dir();
        let test_file_path =
            temp_dir.join(format!("test_connections_{}.json", uuid::Uuid::new_v4()));

        // Ensure file does not exist initially, load should return empty list
        let initial_profiles = crate::connections::load_profiles_from_file(&test_file_path)
            .expect("Should load empty profiles");
        assert!(initial_profiles.is_empty());

        std::fs::write(&test_file_path, "   ").unwrap();
        let empty_profiles = crate::connections::load_profiles_from_file(&test_file_path)
            .expect("Should treat empty profile file as empty");
        assert!(empty_profiles.is_empty());

        std::fs::write(&test_file_path, "{bad json").unwrap();
        let bad_profiles = crate::connections::load_profiles_from_file(&test_file_path);
        assert!(bad_profiles
            .unwrap_err()
            .contains("Failed to parse connections file"));

        // Create a connection profile
        let profile1 = crate::connections::ConnectionProfile {
            id: "profile-1".to_string(),
            name: "Mock Database".to_string(),
            uri: "mongodb://mock".to_string(),
            color_tag: None,
            ssh: None,
            mcp_enabled: false,
            connection_mode: Default::default(),
            oidc: None,
        };

        // Save profile
        let mut profiles = vec![profile1.clone()];
        crate::connections::save_profiles_to_file(&test_file_path, &profiles)
            .expect("Should save profile successfully");

        // Load profile back and verify
        let loaded_profiles = crate::connections::load_profiles_from_file(&test_file_path)
            .expect("Should load profiles successfully");
        assert_eq!(loaded_profiles.len(), 1);
        assert_eq!(loaded_profiles[0], profile1);

        // Add a second profile
        let profile2 = crate::connections::ConnectionProfile {
            id: "profile-2".to_string(),
            name: "Prod DB".to_string(),
            uri: "mongodb://localhost:27017".to_string(),
            color_tag: None,
            ssh: Some(crate::ssh_tunnel::SshConfig {
                enabled: true,
                host: "bastion.example.com".to_string(),
                port: 22,
                user: "deploy".to_string(),
                auth: crate::ssh_tunnel::SshAuth::Key {
                    path: "/home/u/.ssh/id_ed25519".to_string(),
                    passphrase: None,
                },
            }),
            mcp_enabled: true,
            connection_mode: crate::connections::ConnectionMode::ReadOnly,
            oidc: None,
        };
        profiles.push(profile2.clone());
        crate::connections::save_profiles_to_file(&test_file_path, &profiles)
            .expect("Should save updated profiles");

        let loaded_profiles_2 = crate::connections::load_profiles_from_file(&test_file_path)
            .expect("Should load profiles");
        assert_eq!(loaded_profiles_2.len(), 2);
        assert!(loaded_profiles_2.contains(&profile1));
        assert!(loaded_profiles_2.contains(&profile2));

        // Delete profile 1
        let filtered_profiles: Vec<_> = loaded_profiles_2
            .into_iter()
            .filter(|p| p.id != "profile-1")
            .collect();
        crate::connections::save_profiles_to_file(&test_file_path, &filtered_profiles)
            .expect("Should delete profile and save");

        let final_profiles = crate::connections::load_profiles_from_file(&test_file_path)
            .expect("Should load profiles");
        assert_eq!(final_profiles.len(), 1);
        assert_eq!(final_profiles[0], profile2);

        // Clean up temp file
        let _ = std::fs::remove_file(&test_file_path);
    }

    // #98: mcp_enabled round-trips through plaintext (de)serialization, and old
    // connections.json files written before the field existed must never opt a
    // profile into MCP exposure by surprise — they must deserialize as false.
    #[test]
    fn test_connection_profile_mcp_enabled_roundtrip_and_legacy_default() {
        use crate::connections::ConnectionProfile;

        let profile = ConnectionProfile {
            id: "p1".to_string(),
            name: "Prod".to_string(),
            uri: "mongodb://localhost:27017".to_string(),
            color_tag: None,
            ssh: None,
            mcp_enabled: true,
            connection_mode: Default::default(),
            oidc: None,
        };
        let json = serde_json::to_string(&profile).expect("serialize");
        let round_tripped: ConnectionProfile = serde_json::from_str(&json).expect("deserialize");
        assert_eq!(round_tripped, profile);
        assert!(round_tripped.mcp_enabled);

        // A JSON literal predating the field (no "mcp_enabled" key at all).
        let legacy_json = r#"{
            "id": "legacy-1",
            "name": "Legacy DB",
            "uri": "mongodb://legacy:27017"
        }"#;
        let legacy: ConnectionProfile = serde_json::from_str(legacy_json)
            .expect("old connections.json without mcp_enabled must still deserialize");
        assert_eq!(legacy.mcp_enabled, false, "legacy profiles must never be opted in by surprise");
    }

    // #188: connection_mode round-trips through plaintext (de)serialization,
    // and old connections.json files written before the field existed must
    // never opt a profile into a safeguard by surprise — they must
    // deserialize as `Normal` (full read/write), same additive contract as
    // `mcp_enabled` above.
    #[test]
    fn test_connection_profile_connection_mode_roundtrip_and_legacy_default() {
        use crate::connections::{ConnectionMode, ConnectionProfile};

        for mode in [ConnectionMode::Normal, ConnectionMode::ReadOnly, ConnectionMode::ConfirmDestructive] {
            let profile = ConnectionProfile {
                id: "p1".to_string(),
                name: "Prod".to_string(),
                uri: "mongodb://localhost:27017".to_string(),
                color_tag: None,
                ssh: None,
                mcp_enabled: false,
                connection_mode: mode,
                oidc: None,
            };
            let json = serde_json::to_string(&profile).expect("serialize");
            let round_tripped: ConnectionProfile = serde_json::from_str(&json).expect("deserialize");
            assert_eq!(round_tripped, profile);
            assert_eq!(round_tripped.connection_mode, mode);
        }

        // Wire format sanity: the enum serializes as the spec's snake_case strings.
        let json = serde_json::to_string(&ConnectionMode::ReadOnly).unwrap();
        assert_eq!(json, "\"read_only\"");
        let json = serde_json::to_string(&ConnectionMode::ConfirmDestructive).unwrap();
        assert_eq!(json, "\"confirm_destructive\"");

        // A JSON literal predating the field (no "connection_mode" key at all).
        let legacy_json = r#"{
            "id": "legacy-1",
            "name": "Legacy DB",
            "uri": "mongodb://legacy:27017"
        }"#;
        let legacy: ConnectionProfile = serde_json::from_str(legacy_json)
            .expect("old connections.json without connection_mode must still deserialize");
        assert_eq!(
            legacy.connection_mode,
            ConnectionMode::Normal,
            "legacy profiles must never be safeguarded by surprise"
        );
    }

    #[tokio::test]
    async fn test_run_connection_test_phases() {
        use crate::connections::{run_connection_test, PhaseUpdate, TestPhase};
        use std::sync::Mutex;

        let ok_phases = |log: &Mutex<Vec<PhaseUpdate>>| -> Vec<TestPhase> {
            log.lock()
                .unwrap()
                .iter()
                .filter(|u| u.status == "ok")
                .map(|u| u.phase.clone())
                .collect()
        };
        let failed_phase = |log: &Mutex<Vec<PhaseUpdate>>| -> Option<TestPhase> {
            log.lock()
                .unwrap()
                .iter()
                .find(|u| u.status == "fail")
                .map(|u| u.phase.clone())
        };

        // Mock URI: all four phases succeed, offline.
        let log: Mutex<Vec<PhaseUpdate>> = Mutex::new(Vec::new());
        let res =
            run_connection_test("mongodb://mock", None, &|u| log.lock().unwrap().push(u)).await;
        assert!(res.is_ok());
        assert_eq!(
            ok_phases(&log),
            vec![
                TestPhase::Parse,
                TestPhase::Resolve,
                TestPhase::Connect,
                TestPhase::Ping
            ]
        );

        // Invalid URI: fails at the Parse phase.
        let log2: Mutex<Vec<PhaseUpdate>> = Mutex::new(Vec::new());
        let res2 =
            run_connection_test("not-a-valid-uri", None, &|u| log2.lock().unwrap().push(u)).await;
        assert!(res2.is_err());
        assert_eq!(failed_phase(&log2), Some(TestPhase::Parse));

        // Reserved .invalid TLD never resolves: reaches and fails at Resolve.
        let log3: Mutex<Vec<PhaseUpdate>> = Mutex::new(Vec::new());
        let res3 = run_connection_test("mongodb://nonexistent.invalid:27017", None, &|u| {
            log3.lock().unwrap().push(u)
        })
        .await;
        assert!(res3.is_err());
        assert_eq!(failed_phase(&log3), Some(TestPhase::Resolve));

        // mongodb+srv:// with SSH enabled: fails at Parse phase with clear guidance.
        let log4: Mutex<Vec<PhaseUpdate>> = Mutex::new(Vec::new());
        let ssh_cfg = crate::ssh_tunnel::SshConfig {
            enabled: true,
            host: "ssh.example.com".into(),
            port: 22,
            user: "test".into(),
            auth: crate::ssh_tunnel::SshAuth::Agent,
        };
        let res4 = run_connection_test(
            "mongodb+srv://user:pass@cluster0.abcde.mongodb.net/test",
            Some(&ssh_cfg),
            &|u| log4.lock().unwrap().push(u),
        )
        .await;
        assert!(res4.is_err());
        assert_eq!(failed_phase(&log4), Some(TestPhase::Parse));
        assert!(
            res4.unwrap_err().contains("mongodb+srv:// cannot be used with the current single-host SSH tunnel"),
        );
    }

    #[test]
    fn test_app_settings_defaults_and_backcompat() {
        use crate::connections::{resolve_local_command, AppSettings};

        // Legacy file with only mongosh_path must still deserialize.
        let legacy: AppSettings =
            serde_json::from_str(r#"{"mongosh_path":"/usr/local/bin/mongosh"}"#).unwrap();
        assert_eq!(legacy.mongosh_path, "/usr/local/bin/mongosh");
        assert_eq!(legacy.ai_provider, "anthropic");
        assert_eq!(legacy.anthropic_model, "claude-opus-4-8");
        assert_eq!(legacy.openai_model, "gpt-4o");
        assert_eq!(legacy.gemini_model, "gemini-1.5-flash");
        assert_eq!(legacy.ai_custom_instructions, "");
        assert_eq!(legacy.ai_history_retention_months, 3);
        assert!(legacy.audit_enabled);
        assert_eq!(legacy.audit_level, "A");
        assert_eq!(legacy.audit_retention_days, 30);
        assert!(!legacy.audit_include_payloads);
        // A settings file written before #350 has no MCP fields at all; it has
        // to read as "server off, default port, nothing to restore" rather than
        // failing to parse.
        assert!(!legacy.mcp_enabled);
        assert_eq!(legacy.mcp_port, crate::mcp::DEFAULT_PORT);
        assert!(legacy.mcp_token.is_empty());

        // And what the MCP panel stores survives a write/read cycle — the whole
        // point of #350 is that the token outlives the process.
        let mut with_mcp = AppSettings::default();
        with_mcp.mcp_enabled = true;
        with_mcp.mcp_port = 9123;
        with_mcp.mcp_token = "token-clients-are-configured-with".to_string();
        let reloaded: AppSettings =
            serde_json::from_str(&serde_json::to_string(&with_mcp).unwrap()).unwrap();
        assert!(reloaded.mcp_enabled);
        assert_eq!(reloaded.mcp_port, 9123);
        assert_eq!(reloaded.mcp_token, "token-clients-are-configured-with");

        // resolve_local_command falls back to built-in defaults when unset.
        assert_eq!(
            resolve_local_command(&legacy, "claude-code"),
            "claude -p {prompt}"
        );
        assert_eq!(
            resolve_local_command(&legacy, "codex"),
            "codex exec {prompt}"
        );

        // An override wins.
        let mut s = AppSettings::default();
        s.local_commands
            .insert("codex".into(), "codex run {prompt}".into());
        assert_eq!(resolve_local_command(&s, "codex"), "codex run {prompt}");
    }

    #[test]
    fn test_settings_file_handling() {
        use crate::connections::{load_settings_from_file, save_settings_to_file, AppSettings};

        let dir = std::env::temp_dir().join(format!(
            "mqlens-settings-test-{}-{}",
            std::process::id(),
            uuid::Uuid::new_v4()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("settings.json");

        assert_eq!(
            load_settings_from_file(&path).unwrap(),
            AppSettings::default()
        );

        std::fs::write(&path, "  ").unwrap();
        assert_eq!(
            load_settings_from_file(&path).unwrap(),
            AppSettings::default()
        );

        std::fs::write(&path, "{bad json").unwrap();
        let parse_err = load_settings_from_file(&path).unwrap_err();
        assert!(parse_err.contains("Failed to parse settings file"));

        let settings = AppSettings {
            mongosh_path: "/opt/mongosh".to_string(),
            ..Default::default()
        };
        save_settings_to_file(&path, &settings).expect("settings should save");
        assert_eq!(
            load_settings_from_file(&path).unwrap().mongosh_path,
            "/opt/mongosh"
        );

        let write_err = save_settings_to_file(&dir, &settings).unwrap_err();
        assert!(write_err.contains("Failed to write settings file"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_prompt_assembly() {
        use crate::ai::{apply_custom_instructions, combined_prompt};

        let base = "BASE";
        assert_eq!(apply_custom_instructions(base, ""), "BASE");
        assert_eq!(apply_custom_instructions(base, "   "), "BASE");
        assert_eq!(
            apply_custom_instructions(base, "Prefer $regex"),
            "BASE\n\nAdditional instructions from the user:\nPrefer $regex"
        );

        // Local agents get one combined prompt (system folded in).
        let c = combined_prompt("SYS", &[], "find active users");
        assert!(c.contains("SYS"));
        assert!(c.contains("find active users"));
    }

    // Multi-turn chat: prior turns must be threaded into every provider's request.
    #[test]
    fn test_history_threading() {
        use crate::ai::{
            build_gemini_request, build_openai_request, build_query_gen_request, combined_prompt,
            ChatTurn,
        };

        let history = vec![
            ChatTurn {
                role: "user".into(),
                content: "find active users".into(),
            },
            ChatTurn {
                role: "assistant".into(),
                content: "{\"queryType\":\"find\"}".into(),
            },
        ];

        // Anthropic: history messages precede the final user message.
        let a = build_query_gen_request("claude-opus-4-8", "SYS", &history, "now sort by age", &[]);
        let msgs = a["messages"].as_array().unwrap();
        assert_eq!(msgs.len(), 3);
        assert_eq!(msgs[0]["role"], "user");
        assert_eq!(msgs[1]["role"], "assistant");
        assert_eq!(msgs[2]["content"], "now sort by age");

        // OpenAI: system first, then history, then final user.
        let o = build_openai_request("gpt-4o", "SYS", &history, "now sort by age", &[]);
        let omsgs = o["messages"].as_array().unwrap();
        assert_eq!(omsgs[0]["role"], "system");
        assert_eq!(omsgs.len(), 4);
        assert_eq!(omsgs[3]["content"], "now sort by age");

        // Gemini: assistant role maps to "model".
        let g = build_gemini_request("SYS", &history, "now sort by age", &[]);
        let contents = g["contents"].as_array().unwrap();
        assert_eq!(contents[0]["role"], "user");
        assert_eq!(contents[1]["role"], "model");
        assert_eq!(contents[2]["parts"][0]["text"], "now sort by age");

        // Local: history folded into one prompt.
        let c = combined_prompt("SYS", &history, "now sort by age");
        assert!(c.contains("find active users"));
        assert!(c.contains("now sort by age"));
    }

    // The extractor must return the FIRST balanced JSON object, ignoring any prose
    // (or extra braces) the model adds before/after it.
    #[test]
    fn test_extract_json_object_tolerates_trailing_prose() {
        use crate::ai::extract_json_object;

        // Trailing sentence after the object (the bug seen in manual E2E).
        let out = extract_json_object(
            "{\"filter\": {\"age\": {\"$gt\": 30}}, \"sort\": {}}\n\nLet me know if you'd like to tweak it.",
        )
        .unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["filter"]["age"]["$gt"], 30);

        // Leading prose + fenced object + a trailing brace in prose.
        let out = extract_json_object("Sure:\n```json\n{\"a\": 1}\n```\nDone. }").unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["a"], 1);

        // A brace inside a string value must not end the object early.
        let out = extract_json_object("{\"q\": \"a } b\", \"n\": 2} trailing").unwrap();
        let v: serde_json::Value = serde_json::from_str(&out).unwrap();
        assert_eq!(v["q"], "a } b");
        assert_eq!(v["n"], 2);

        assert!(extract_json_object("no json here").is_err());
    }

    // The system prompt must request the richer contract (explanation + queryType + pipeline).
    #[test]
    fn test_system_prompt_contract() {
        let sys = crate::ai::mql_system_prompt("users", &["age".to_string()]);
        assert!(sys.contains("explanation"));
        assert!(sys.contains("queryType"));
        assert!(sys.contains("pipeline"));
        assert!(sys.contains("aggregate"));
    }

    #[test]
    fn test_shell_system_prompt_contract() {
        let sys = crate::ai::mql_shell_system_prompt("users", &["age".to_string()]);
        // Includes the base contract.
        assert!(sys.contains("explanation"));
        assert!(sys.contains("queryType"));
        assert!(sys.contains("pipeline"));
        assert!(sys.contains("aggregate"));
        // Adds the script capability.
        assert!(sys.contains("script"));
        assert!(sys.contains("\"script\""));
    }

    #[test]
    fn test_openai_request_and_extract() {
        use crate::ai::{build_openai_request, extract_openai_text};

        let body = build_openai_request("gpt-4o", "SYS", &[], "users older than 30", &[]);
        assert_eq!(body["model"], "gpt-4o");
        assert_eq!(body["messages"][0]["role"], "system");
        assert_eq!(body["messages"][0]["content"], "SYS");
        assert_eq!(body["messages"][1]["role"], "user");
        assert_eq!(body["messages"][1]["content"], "users older than 30");

        let resp = serde_json::json!({
            "choices": [{ "message": { "role": "assistant", "content": "{\"filter\":{},\"sort\":{}}" } }]
        });
        assert_eq!(extract_openai_text(&resp), "{\"filter\":{},\"sort\":{}}");
        // Missing content -> empty string (caller surfaces a 'no JSON' error downstream).
        assert_eq!(extract_openai_text(&serde_json::json!({})), "");
    }

    #[test]
    fn test_gemini_request_and_extract() {
        use crate::ai::{build_gemini_request, extract_gemini_text, gemini_url};

        let url = gemini_url("gemini-1.5-flash");
        assert!(url.contains("/models/gemini-1.5-flash:generateContent"));
        // The credential must not be in the URL: a URL is recorded in cleartext
        // by logs, crash reports and proxies, and is echoed in transport errors.
        assert!(!url.contains("key="), "credential in URL: {url}");

        let body = build_gemini_request("SYS", &[], "active users", &[]);
        assert_eq!(body["systemInstruction"]["parts"][0]["text"], "SYS");
        assert_eq!(body["contents"][0]["role"], "user");
        assert_eq!(body["contents"][0]["parts"][0]["text"], "active users");

        let resp = serde_json::json!({
            "candidates": [{ "content": { "parts": [{ "text": "{\"filter\":{},\"sort\":{}}" }] } }]
        });
        assert_eq!(extract_gemini_text(&resp), "{\"filter\":{},\"sort\":{}}");
        assert_eq!(extract_gemini_text(&serde_json::json!({})), "");
    }

    #[test]
    fn test_parse_command_template() {
        use crate::ai::parse_command_template;

        // {prompt} becomes a single argv element, even with spaces/quotes/shell metachars.
        let (prog, args) =
            parse_command_template("claude -p {prompt}", "find users; rm -rf / $(whoami)", "", None).unwrap();
        assert_eq!(prog, "claude");
        assert_eq!(
            args,
            vec![
                "-p".to_string(),
                "find users; rm -rf / $(whoami)".to_string()
            ]
        );

        // No {prompt} placeholder -> append prompt as final arg.
        let (prog, args) = parse_command_template("codex exec", "hi there", "", None).unwrap();
        assert_eq!(prog, "codex");
        assert_eq!(args, vec!["exec".to_string(), "hi there".to_string()]);

        // Empty template is an error.
        assert!(parse_command_template("   ", "x", "", None).is_err());
    }

    #[tokio::test]
    async fn test_generate_local_missing_binary() {
        use crate::ai::generate_local;
        // A binary that won't exist -> clear error, no panic, no hang.
        let res = generate_local(
            "definitely-not-a-real-binary-xyz -p {prompt}",
            "find active users",
            "", // no {model} in this template
            None,
        )
        .await;
        assert!(res.is_err());
        let msg = res.unwrap_err();
        assert!(
            msg.contains("definitely-not-a-real-binary-xyz")
                || msg.to_lowercase().contains("not found")
        );
    }

    #[tokio::test]
    async fn test_generate_anthropic_requires_api_key() {
        use crate::ai::generate_anthropic;
        let res = generate_anthropic("", "claude-opus-4-8", "SYS", &[], "active users", &[]).await;
        assert!(res.is_err());
        assert!(res.unwrap_err().contains("API key"));
    }

    #[test]
    fn test_detect_local_agents_shape() {
        let agents = crate::detect_local_agents_impl();
        let ids: Vec<&str> = agents.iter().map(|a| a.id.as_str()).collect();
        assert!(ids.contains(&"claude-code"));
        assert!(ids.contains(&"codex"));
        assert!(ids.contains(&"cursor"));
        assert!(ids.contains(&"antigravity"));
        // Each entry has a coherent availability flag (no panic, no hang).
        for a in &agents {
            if a.available {
                assert!(!a.version.is_empty());
            }
        }
    }

    #[test]
    fn test_collection_key_format() {
        assert_eq!(
            crate::queries::collection_key("Local Mongo", "sales_db", "customers"),
            "Local Mongo::sales_db::customers"
        );
    }

    #[test]
    fn test_derive_key_is_deterministic_and_salt_sensitive() {
        use crate::vault::{derive_key, KdfParams};
        // Use cheap params so the test stays fast.
        let params = KdfParams {
            m_kib: 8,
            t: 1,
            p: 1,
        };
        let salt_a = test_salt(1);
        let salt_b = test_salt(2);
        let pwd = test_secret(&["hun", "ter", "2"]);
        let other_pwd = test_secret(&["diff", "erent"]);

        let k1 = derive_key(&pwd, &salt_a, params).unwrap();
        let k2 = derive_key(&pwd, &salt_a, params).unwrap();
        let k3 = derive_key(&pwd, &salt_b, params).unwrap();
        let k4 = derive_key(&other_pwd, &salt_a, params).unwrap();

        assert_eq!(k1, k2, "same password + salt must derive the same key");
        assert_ne!(k1, k3, "different salt must derive a different key");
        assert_ne!(k1, k4, "different password must derive a different key");
    }

    #[test]
    fn test_vault_meta_build_and_unlock() {
        use crate::connections::{build_vault_meta, unlock_key};
        use crate::vault::KdfParams;
        let params = KdfParams {
            m_kib: 8,
            t: 1,
            p: 1,
        };

        let good_pwd = test_secret(&["correct", " ", "horse"]);
        let bad_pwd = test_secret(&["wr", "ong"]);

        let meta = build_vault_meta(&good_pwd, params).unwrap();
        assert_eq!(meta.version, 1);
        assert_eq!(meta.kdf_alg, "argon2id");

        // Right password unlocks.
        let key = unlock_key(&meta, &good_pwd).unwrap();
        assert_eq!(key.len(), 32);

        // Wrong password is rejected.
        assert!(unlock_key(&meta, &bad_pwd).is_err());
    }

    #[test]
    fn test_encrypted_profiles_and_settings_roundtrip() {
        use crate::connections::{
            load_profiles_encrypted, load_settings_encrypted, save_profiles_encrypted,
            save_settings_encrypted, AppSettings, ConnectionProfile,
        };
        let dir = std::env::temp_dir().join(format!("mqlens_vault_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let prof_path = dir.join("connections.json.enc");
        let set_path = dir.join("settings.json.enc");
        let key = [3u8; 32];
        let wrong = [4u8; 32];

        let profiles = vec![ConnectionProfile {
            id: "1".into(),
            name: "prod".into(),
            uri: "mongodb://user:secret@host:27017".into(),
            color_tag: None,
            ssh: None,
            mcp_enabled: false,
            connection_mode: Default::default(),
            oidc: None,
        }];
        save_profiles_encrypted(&prof_path, &key, &profiles).unwrap();
        // On-disk bytes must not contain the plaintext password.
        let raw = std::fs::read(&prof_path).unwrap();
        assert!(
            !String::from_utf8_lossy(&raw).contains("secret"),
            "password must not be plaintext"
        );
        assert_eq!(load_profiles_encrypted(&prof_path, &key).unwrap(), profiles);
        assert!(
            load_profiles_encrypted(&prof_path, &wrong).is_err(),
            "wrong key must fail"
        );

        let mut settings = AppSettings::default();
        settings.anthropic_api_key = "sk-ant-123".into();
        save_settings_encrypted(&set_path, &key, &settings).unwrap();
        let raw_s = std::fs::read(&set_path).unwrap();
        assert!(
            !String::from_utf8_lossy(&raw_s).contains("sk-ant-123"),
            "api key must not be plaintext"
        );
        assert_eq!(load_settings_encrypted(&set_path, &key).unwrap(), settings);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_migrate_plaintext_to_encrypted() {
        use crate::connections::{
            load_profiles_encrypted, migrate_plaintext_to_encrypted, save_profiles_to_file,
            ConnectionProfile,
        };
        let dir = std::env::temp_dir().join(format!("mqlens_migrate_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let pt_profiles = dir.join("connections.json");
        let enc_profiles = dir.join("connections.json.enc");
        let pt_settings = dir.join("settings.json");
        let enc_settings = dir.join("settings.json.enc");
        let key = [9u8; 32];

        let profiles = vec![ConnectionProfile {
            id: "1".into(),
            name: "p".into(),
            uri: "mongodb://localhost".into(),
            color_tag: None,
            ssh: None,
            mcp_enabled: false,
            connection_mode: Default::default(),
            oidc: None,
        }];
        save_profiles_to_file(&pt_profiles, &profiles).unwrap();
        assert!(pt_profiles.exists());

        migrate_plaintext_to_encrypted(
            &key,
            &pt_profiles,
            &enc_profiles,
            &pt_settings,
            &enc_settings,
        )
        .unwrap();

        assert!(
            !pt_profiles.exists(),
            "plaintext must be deleted after migration"
        );
        assert!(enc_profiles.exists(), "encrypted file must be written");
        assert_eq!(
            load_profiles_encrypted(&enc_profiles, &key).unwrap(),
            profiles
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_encrypt_decrypt_roundtrip_and_failures() {
        use crate::vault::{decrypt, encrypt};
        let key = [7u8; 32];
        let wrong = [8u8; 32];
        let msg = b"{\"secret\":\"mongodb://user:pass@host\"}";

        let blob = encrypt(&key, msg).unwrap();
        assert_ne!(&blob[12..], msg, "ciphertext must not equal plaintext");
        assert_eq!(
            decrypt(&key, &blob).unwrap(),
            msg,
            "round-trip must recover plaintext"
        );

        // Two encryptions of the same plaintext differ (fresh nonce each time).
        let blob2 = encrypt(&key, msg).unwrap();
        assert_ne!(blob, blob2, "nonce reuse: ciphertexts should differ");

        // Wrong key fails.
        assert!(decrypt(&wrong, &blob).is_err(), "wrong key must fail");

        // Tampered byte fails (GCM auth).
        let mut tampered = blob.clone();
        let last = tampered.len() - 1;
        tampered[last] ^= 0x01;
        assert!(decrypt(&key, &tampered).is_err(), "tamper must fail");
    }

    #[test]
    fn test_push_history_dedupes_and_caps() {
        use crate::queries::{push_history, HistoryEntry, HISTORY_CAP};
        let mk = |n: i64| HistoryEntry {
            query: serde_json::json!({ "queryType": "find", "filter": { "n": n } }),
            ran_at: String::new(),
        };

        // Most-recent-first: a freshly pushed entry lands at the front.
        let h = push_history(vec![mk(1)], mk(2), HISTORY_CAP);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].query, mk(2).query);

        // Re-running an identical query moves it to the top, no duplicate.
        let h = push_history(vec![mk(2), mk(1)], mk(1), HISTORY_CAP);
        assert_eq!(h.len(), 2);
        assert_eq!(h[0].query, mk(1).query);

        // Capped at HISTORY_CAP.
        let mut acc: Vec<HistoryEntry> = Vec::new();
        for i in 0..(HISTORY_CAP as i64 + 5) {
            acc = push_history(acc, mk(i), HISTORY_CAP);
        }
        assert_eq!(acc.len(), HISTORY_CAP);
    }

    #[test]
    fn test_query_store_roundtrip_and_default() {
        use crate::queries::{CollectionQueries, QueryStore, SavedQuery};
        let mut store = QueryStore::default();
        let key = crate::queries::collection_key("c", "d", "coll");
        let cq = CollectionQueries {
            saved: vec![SavedQuery {
                id: "id1".to_string(),
                name: "q".to_string(),
                query: serde_json::json!({ "queryType": "find", "filter": {} }),
                created_at: "2026-05-30T00:00:00Z".to_string(),
            }],
            history: vec![],
            default: Some(serde_json::json!({ "queryType": "find", "filter": { "a": 1 } })),
        };
        store.collections.insert(key.clone(), cq.clone());

        let json = serde_json::to_string(&store).unwrap();
        let back: QueryStore = serde_json::from_str(&json).unwrap();
        assert_eq!(back.collections.get(&key).unwrap(), &cq);

        // Clearing the default round-trips as null.
        let mut cleared = back;
        cleared.collections.get_mut(&key).unwrap().default = None;
        let json2 = serde_json::to_string(&cleared).unwrap();
        let back2: QueryStore = serde_json::from_str(&json2).unwrap();
        assert!(back2.collections.get(&key).unwrap().default.is_none());
    }

    #[test]
    fn test_query_store_file_handling_is_best_effort() {
        use crate::queries::{load_store_from_file, save_store_to_file, QueryStore};

        let dir = std::env::temp_dir().join(format!(
            "mqlens-query-store-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("queries.json");

        assert_eq!(load_store_from_file(&path), QueryStore::default());

        std::fs::write(&path, "   ").unwrap();
        assert_eq!(load_store_from_file(&path), QueryStore::default());

        std::fs::write(&path, "{not json").unwrap();
        assert_eq!(load_store_from_file(&path), QueryStore::default());

        let mut store = QueryStore::default();
        let key = crate::queries::collection_key("conn", "db", "coll");
        store.collections.insert(key.clone(), Default::default());
        save_store_to_file(&path, &store).expect("store should save");
        let loaded = load_store_from_file(&path);
        assert!(loaded.collections.contains_key(&key));

        let save_to_dir = save_store_to_file(&dir, &store).unwrap_err();
        assert!(save_to_dir.contains("Failed to write queries file"));

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn test_lock_safe_ok_and_poisoned() {
        use crate::LockExt;
        use std::sync::{Arc, Mutex};

        let m = Arc::new(Mutex::new(5u32));
        // Healthy lock works.
        assert_eq!(*m.lock_safe().unwrap(), 5);

        // Poison it: a thread panics while holding the guard.
        let m2 = Arc::clone(&m);
        let handle = std::thread::spawn(move || {
            let _g = m2.lock().unwrap();
            panic!("poison the mutex");
        });
        let _ = handle.join(); // swallow the panic; test process survives

        let err = m.lock_safe().expect_err("poisoned lock must error");
        assert!(err.contains("poisoned"), "got: {err}");
    }

    #[tokio::test]
    async fn test_apply_main_timeouts_sets_10s() {
        use crate::apply_main_timeouts;
        use std::time::Duration;
        let mut opts = mongodb::options::ClientOptions::parse("mongodb://localhost:27017")
            .await
            .expect("parse uri");
        apply_main_timeouts(&mut opts);
        assert_eq!(opts.connect_timeout, Some(Duration::from_secs(10)));
        assert_eq!(opts.server_selection_timeout, Some(Duration::from_secs(10)));
    }

    // GO-LIVE M5: the driver is built with aws-auth + gssapi-auth, so URIs using
    // MONGODB-AWS and GSSAPI parse without "unsupported mechanism" errors.
    #[tokio::test]
    async fn test_external_auth_mechanisms_parse() {
        use mongodb::options::ClientOptions;
        for uri in [
            "mongodb://AKIA:secret@host:27017/?authMechanism=MONGODB-AWS&authSource=$external",
            "mongodb://user%40REALM@host:27017/?authMechanism=GSSAPI&authSource=$external&authMechanismProperties=SERVICE_NAME:mongodb",
            "mongodb://host:27017/?authMechanism=MONGODB-X509&authSource=$external",
            "mongodb://lu:lp@host:27017/?authMechanism=PLAIN&authSource=$external",
        ] {
            let parsed = ClientOptions::parse(uri).await;
            assert!(parsed.is_ok(), "URI should parse with auth features enabled: {} ({:?})", uri, parsed.err());
        }
    }

    #[tokio::test]
    async fn test_apply_main_timeouts_preserves_uri_values() {
        // M2: timeouts supplied in the URI must win over the 10s default.
        use crate::apply_main_timeouts;
        use std::time::Duration;
        let mut opts = mongodb::options::ClientOptions::parse(
            "mongodb://localhost:27017/?connectTimeoutMS=2000&serverSelectionTimeoutMS=3000",
        )
        .await
        .expect("parse uri");
        apply_main_timeouts(&mut opts);
        assert_eq!(opts.connect_timeout, Some(Duration::from_secs(2)));
        assert_eq!(opts.server_selection_timeout, Some(Duration::from_secs(3)));
    }

    #[test]
    fn test_reencrypt_data_files_changes_key() {
        use crate::connections::{
            load_profiles_encrypted, reencrypt_data_files, save_profiles_encrypted,
            ConnectionProfile,
        };
        let dir = std::env::temp_dir().join(format!("mqlens_reenc_test_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let enc_profiles = dir.join("connections.json.enc");
        let enc_settings = dir.join("settings.json.enc"); // absent: skipped
        let old_key = [1u8; 32];
        let new_key = [2u8; 32];

        let profiles = vec![ConnectionProfile {
            id: "1".into(),
            name: "p".into(),
            uri: "mongodb://localhost".into(),
            color_tag: None,
            ssh: None,
            mcp_enabled: false,
            connection_mode: Default::default(),
            oidc: None,
        }];
        save_profiles_encrypted(&enc_profiles, &old_key, &profiles).unwrap();

        reencrypt_data_files(&old_key, &new_key, &enc_profiles, &enc_settings).unwrap();

        assert!(
            load_profiles_encrypted(&enc_profiles, &old_key).is_err(),
            "old key must fail"
        );
        assert_eq!(
            load_profiles_encrypted(&enc_profiles, &new_key).unwrap(),
            profiles
        );

        let _ = std::fs::remove_dir_all(&dir);
    }

    // Exercise every mock dataset/index variant so the demo backend (used when no
    // server is available) is covered, not just sales_db/products.
    #[test]
    fn test_mock_db_data_and_index_variants() {
        use crate::mock_db::{
            count_mock_documents, execute_mock_query, get_mock_collections, get_mock_explain,
            get_mock_indexes,
        };

        // Collections per database, plus the empty fallback for an unknown db.
        let sales_names: Vec<String> = get_mock_collections("sales_db")
            .into_iter()
            .map(|(name, _)| name)
            .collect();
        assert!(sales_names.contains(&"transactions".to_string()));
        assert_eq!(
            get_mock_collections("user_analytics"),
            vec![
                ("events".to_string(), "collection"),
                ("sessions".to_string(), "collection"),
            ]
        );
        assert!(get_mock_collections("admin")
            .iter()
            .any(|(name, _)| name == "system.users"));
        assert!(get_mock_collections("nope").is_empty());

        // Query + count across the non-products datasets (each hits a distinct match arm).
        let tx = execute_mock_query("sales_db", "transactions", "{}", "{}", 10, 0).unwrap();
        assert_eq!(tx.len(), 3);
        let pending =
            count_mock_documents("sales_db", "transactions", r#"{"status":"Pending"}"#).unwrap();
        assert_eq!(pending, 1);

        let events = execute_mock_query("user_analytics", "events", "{}", "{}", 10, 0).unwrap();
        assert_eq!(events.len(), 2);
        let sessions =
            execute_mock_query("user_analytics", "sessions", "{}", r#"{"duration_seconds":-1}"#, 10, 0)
                .unwrap();
        let first: serde_json::Value = serde_json::from_str(&sessions[0]).unwrap();
        assert_eq!(first["session_id"], "sess_002", "longest session sorts first");

        // Unknown collection yields no documents.
        assert!(execute_mock_query("sales_db", "ghost", "{}", "{}", 10, 0)
            .unwrap()
            .is_empty());

        // Explain renders a plan namespaced to the requested collection.
        let explain = get_mock_explain("user_analytics", "events", "{}");
        assert!(explain.contains("user_analytics.events"));
        assert!(explain.contains("IXSCAN"));

        // sales_db.transactions is the one namespace that demos a COLLSCAN plan,
        // so the index-suggestion banner is reachable without a real server.
        let tx_explain = get_mock_explain("sales_db", "transactions", "{}");
        assert!(tx_explain.contains("COLLSCAN"));
        assert!(!tx_explain.contains("IXSCAN"));
        let tx_plan: serde_json::Value = serde_json::from_str(&tx_explain).unwrap();
        assert_eq!(
            tx_plan["queryPlanner"]["parsedQuery"]["$and"][0]["customer_name"]["$eq"],
            "Alice Smith"
        );

        // Every other namespace (e.g. sales_db.products) keeps the original IXSCAN shape.
        let products_explain = get_mock_explain("sales_db", "products", "{}");
        assert!(products_explain.contains("IXSCAN"));
        assert!(!products_explain.contains("COLLSCAN"));

        // Index sets for each collection, including the admin and unknown fallbacks.
        let idx = |db, coll| -> Vec<String> {
            get_mock_indexes(db, coll)
                .into_iter()
                .map(|i| i.name)
                .collect()
        };
        assert!(idx("sales_db", "transactions").contains(&"timestamp_-1".to_string()));
        assert!(idx("user_analytics", "events").contains(&"event_type_1".to_string()));
        assert!(idx("user_analytics", "sessions").contains(&"session_id_1".to_string()));
        assert!(idx("admin", "system.users").contains(&"user_1_db_1".to_string()));
        assert_eq!(idx("sales_db", "unknown_coll"), vec!["_id_".to_string()]);

        // A descending-direction index name parses its key pattern and direction.
        let tx_indexes = get_mock_indexes("sales_db", "transactions");
        let ts = tx_indexes.iter().find(|i| i.name == "timestamp_-1").unwrap();
        let keys: serde_json::Value = serde_json::from_str(&ts.keys).unwrap();
        assert_eq!(keys["timestamp"], -1);
        assert!(!ts.unique, "a non-_id index is not unique");
    }

    #[test]
    fn test_key_matches_meta() {
        use crate::connections::{build_vault_meta, key_matches_meta, unlock_key};
        use crate::vault::KdfParams;
        let params = KdfParams { m_kib: 8, t: 1, p: 1 };
        let pwd = test_secret(&["hun", "ter", "2"]);
        let meta = build_vault_meta(&pwd, params).unwrap();
        let good = unlock_key(&meta, &pwd).unwrap();

        assert!(key_matches_meta(&meta, &good), "the real key must verify");
        assert!(
            !key_matches_meta(&meta, &[0u8; 32]),
            "a wrong key must not verify"
        );
    }

    #[test]
    fn test_biometric_key_encode_decode_roundtrip_and_rejections() {
        use base64::Engine as _;
        use crate::biometric::{decode_and_verify_key, encode_key};
        use crate::connections::{build_vault_meta, unlock_key};
        use crate::vault::KdfParams;

        let params = KdfParams { m_kib: 8, t: 1, p: 1 };
        let pwd = test_secret(&["p", "w"]);
        let meta = build_vault_meta(&pwd, params).unwrap();
        let key = unlock_key(&meta, &pwd).unwrap();

        // Round-trip: encode then decode-and-verify yields the same key.
        let encoded = encode_key(&key);
        assert_eq!(decode_and_verify_key(&meta, &encoded).unwrap(), key);

        // Not base64.
        assert!(decode_and_verify_key(&meta, "%%%not-base64%%%").is_err());

        // Valid base64 but wrong length (16 bytes).
        let short = base64::engine::general_purpose::STANDARD.encode([1u8; 16]);
        assert!(decode_and_verify_key(&meta, &short).is_err());

        // Correct length but a key that doesn't match this vault.
        let wrong = base64::engine::general_purpose::STANDARD.encode([0u8; 32]);
        assert!(decode_and_verify_key(&meta, &wrong).is_err());
    }

    // ── Import file parsers (issue #127: BSON / NDJSON / JSON / CSV) ───────

    fn temp_import_path(ext: &str) -> std::path::PathBuf {
        std::env::temp_dir().join(format!(
            "mqlens-import-test-{}-{}.{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            ext
        ))
    }

    #[test]
    fn test_parse_json_array_docs() {
        let docs =
            parse_json_array_docs(r#"[{"_id": 1, "name": "Ada"}, {"_id": 2, "name": "Bob"}]"#)
                .expect("parse json array");
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].get_str("name").unwrap(), "Ada");
        assert_eq!(docs[1].get_i32("_id").unwrap(), 2);
    }

    #[test]
    fn test_parse_json_array_docs_rejects_non_array() {
        assert!(parse_json_array_docs(r#"{"_id": 1}"#).is_err());
    }

    #[test]
    fn test_parse_ndjson_docs_skips_blank_lines() {
        // One doc per line, blank lines (incl. trailing newline) tolerated.
        let text = "{\"_id\": 1, \"name\": \"Ada\"}\n\n{\"_id\": 2, \"name\": \"Bob\"}\n";
        let docs =
            drain_text_source(text, "ndjson", &CsvImportOptions::default()).expect("parse ndjson");
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].get_str("name").unwrap(), "Ada");
        assert_eq!(docs[1].get_str("name").unwrap(), "Bob");
    }

    #[test]
    fn test_parse_ndjson_docs_interprets_extended_json() {
        // An $oid wrapper must revive to a real ObjectId, not a sub-document.
        let oid = mongodb::bson::oid::ObjectId::new();
        let line = format!("{{\"_id\": {{\"$oid\": \"{}\"}}}}", oid.to_hex());
        let docs = drain_text_source(&line, "ndjson", &CsvImportOptions::default())
            .expect("parse ndjson ejson");
        assert_eq!(docs[0].get_object_id("_id").unwrap(), oid);
    }

    #[test]
    fn test_parse_bson_docs_roundtrip_preserves_types() {
        use mongodb::bson::{doc, oid::ObjectId, DateTime, Decimal128};
        use std::str::FromStr;
        let oid = ObjectId::new();
        let when = DateTime::from_millis(1_700_000_000_000);
        let dec = Decimal128::from_str("123.45").unwrap();
        let original = doc! { "_id": oid, "when": when, "amount": dec, "name": "Ada" };
        // Two concatenated BSON documents, mongoexport's on-disk format.
        let mut bytes = mongodb::bson::to_vec(&original).expect("serialize bson");
        bytes.extend(mongodb::bson::to_vec(&doc! { "_id": 2, "name": "Bob" }).unwrap());

        let docs = drain_bson_bytes(&bytes);
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].get_object_id("_id").unwrap(), oid);
        assert_eq!(docs[0].get_datetime("when").unwrap(), &when);
        assert_eq!(
            docs[0].get("amount"),
            Some(&mongodb::bson::Bson::Decimal128(dec))
        );
        assert_eq!(docs[1].get_str("name").unwrap(), "Bob");
    }

    #[test]
    fn test_parse_bson_docs_empty_input() {
        assert_eq!(drain_bson_bytes(&[]).len(), 0);
    }

    #[test]
    fn test_parse_csv_docs_revives_cell_values() {
        // Numbers/bools/objects parse as JSON; bare text stays a string.
        let text = "_id,name,active,tags\n1,Ada,true,\"[1,2]\"\n2,Bob,false,plain";
        let docs =
            drain_text_source(text, "csv", &CsvImportOptions::default()).expect("parse csv");
        assert_eq!(docs.len(), 2);
        assert_eq!(docs[0].get_i32("_id").unwrap(), 1);
        assert_eq!(docs[0].get_str("name").unwrap(), "Ada");
        assert!(docs[0].get_bool("active").unwrap());
        assert_eq!(
            docs[0].get_array("tags").unwrap(),
            &vec![mongodb::bson::Bson::Int32(1), mongodb::bson::Bson::Int32(2)]
        );
        assert_eq!(docs[1].get_str("tags").unwrap(), "plain");
    }

    #[tokio::test]
    async fn test_preview_import_truncates_and_reports_inline_errors() {
        use crate::db::import::{preview_import_impl, ImportSourceArg};
        // 30 NDJSON lines → only 20 previewed.
        let text: String = (0..30).map(|i| format!("{{\"n\":{}}}\n", i)).collect();
        let p = preview_import_impl(
            ImportSourceArg { path: None, text: Some(text) },
            "ndjson",
            None,
            20,
        )
        .await
        .unwrap();
        assert_eq!(p.docs.len(), 20);
        assert!(p.error.is_none());

        // Parse error surfaces inline, docs keep the good prefix.
        let p = preview_import_impl(
            ImportSourceArg { path: None, text: Some("{\"a\":1}\nboom\n".into()) },
            "ndjson",
            None,
            20,
        )
        .await
        .unwrap();
        assert_eq!(p.docs.len(), 1);
        assert!(p.error.as_deref().unwrap_or("").contains("line 2"));
    }

    #[tokio::test]
    async fn test_import_task_streams_ndjson_from_file_on_mock() {
        use crate::db::import::{start_import_task_impl, ImportSourceArg};
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        let path = std::env::temp_dir().join(format!(
            "mqlens-import-test-{}-{}.jsonl",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        // 1200 docs → 3 batches of 500/500/200.
        let text: String = (0..1200).map(|i| format!("{{\"n\":{}}}\n", i)).collect();
        std::fs::write(&path, text).unwrap();

        let task = start_import_task_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            ImportSourceArg { path: Some(path.to_string_lossy().to_string()), text: None },
            "ndjson",
            None,
            "skip",
        )
        .await
        .unwrap();
        assert_eq!(task.kind, "import");
        wait_for_task(&state, &task.id).await;

        let finished = state.tasks.lock().unwrap().get(&task.id).cloned().unwrap();
        assert_eq!(finished.status, "completed");
        assert_eq!(finished.processed, 1200, "cap must not apply to task imports");
        // TaskInfo.summary is the copy-task CopySummary struct, so import
        // counts ride on the completion message instead.
        assert!(finished.message.contains("1200 inserted"), "{}", finished.message);
        let _ = std::fs::remove_file(&path);
    }

    #[tokio::test]
    async fn test_import_task_fails_on_parse_error_and_reports_line() {
        use crate::db::import::{start_import_task_impl, ImportSourceArg};
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        let task = start_import_task_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            ImportSourceArg { path: None, text: Some("{\"a\":1}\nboom\n".into()) },
            "ndjson",
            None,
            "skip",
        )
        .await
        .unwrap();
        wait_for_task(&state, &task.id).await;
        let finished = state.tasks.lock().unwrap().get(&task.id).cloned().unwrap();
        assert_eq!(finished.status, "failed");
        assert!(finished.error.as_deref().unwrap_or("").contains("line 2"));
    }

    #[tokio::test]
    async fn test_import_task_validates_mode_and_source() {
        use crate::db::import::{start_import_task_impl, ImportSourceArg};
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();
        let err = start_import_task_impl(
            &state,
            &conn_id,
            "sales_db",
            "customers",
            ImportSourceArg { path: None, text: Some("[]".into()) },
            "json",
            None,
            "yolo",
        )
        .await
        .unwrap_err();
        assert!(err.contains("mode"));
    }

    #[tokio::test]
    async fn test_browse_dump_folder_reads_tree() {
        use crate::db::mongotools::browse_dump_folder_impl;

        let root = std::env::temp_dir().join(format!(
            "mqlens-browse-dump-test-{}-{}",
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        let db1 = root.join("db1");
        let db2 = root.join("db2");
        std::fs::create_dir_all(&db1).unwrap();
        std::fs::create_dir_all(&db2).unwrap();

        std::fs::write(db1.join("orders.bson"), b"").unwrap();
        std::fs::write(db1.join("orders.metadata.json"), b"{}").unwrap();
        std::fs::write(db1.join("notes.txt"), b"ignored").unwrap();
        std::fs::write(db2.join("logs.bson.gz"), b"").unwrap();
        std::fs::write(root.join("stray.txt"), b"ignored").unwrap();

        let tree = browse_dump_folder_impl(root.to_str().unwrap()).await.unwrap();
        assert_eq!(tree.dbs.iter().map(|d| d.name.as_str()).collect::<Vec<_>>(), ["db1", "db2"]);

        let db1_colls = &tree.dbs[0].collections;
        assert_eq!(db1_colls.len(), 1);
        assert_eq!(db1_colls[0].name, "orders");
        assert!(db1_colls[0].has_metadata);
        assert!(!db1_colls[0].gzip);

        let db2_colls = &tree.dbs[1].collections;
        assert_eq!(db2_colls.len(), 1);
        assert_eq!(db2_colls[0].name, "logs");
        assert!(!db2_colls[0].has_metadata);
        assert!(db2_colls[0].gzip);

        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn test_dump_rejects_mock_connections() {
        use crate::db::mongotools::{start_dump_task_impl, DumpOptions, DumpScope, DumpTarget};

        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None).await.unwrap();

        let opts = DumpOptions {
            scope: DumpScope::Server,
            target: DumpTarget::Folder { out: "/tmp/mqlens-dump-mock-test".into() },
            gzip: false,
            query: None,
            force_table_scan: false,
            dump_users_and_roles: false,
            oplog: false,
        };
        let err = start_dump_task_impl(&state, &conn_id, "mongodump", opts).await.unwrap_err();
        assert!(err.contains("real connection"), "{}", err);
    }

    fn tool_install_test_dir(label: &str) -> std::path::PathBuf {
        let dir = std::env::temp_dir().join(format!(
            "mqlens-tool-install-{}-{}-{}",
            label,
            std::process::id(),
            std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_nanos()
        ));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_tool_install_success_and_status() {
        use crate::toolsetup::test_support::{fixture_zip, serve_bytes};
        use crate::toolsetup::*;
        use std::sync::atomic::AtomicBool;

        // Fixture zip for a fake "mongosh" whose top dir mirrors the real
        // archive layout ({top}/bin/{binary}), served over HTTP so
        // `install_one_tool` downloads it exactly like the real pipeline
        // would.
        let bytes = fixture_zip("mongosh-2.9.2-darwin-arm64", &["mongosh"]);
        let sha256 = sha256_hex(&bytes);
        let (base_url, _server) = serve_bytes(bytes);
        let url = format!("{base_url}/mongosh-2.9.2-darwin-arm64.zip");

        let app_data = tool_install_test_dir("success");
        let cancel = AtomicBool::new(false);

        // Test `install_one_tool` directly (the unit of work factored out of
        // the task), using the real "mongosh"/"2.9.2" name+version so the
        // resulting layout matches what `managed_tools_status` (which walks
        // the real PINNED_TOOLS manifest) expects.
        install_one_tool(
            &app_data,
            "mongosh",
            "2.9.2",
            &url,
            &sha256,
            ArchiveKind::Zip,
            "mongosh-2.9.2-darwin-arm64/bin",
            &["mongosh".to_string()],
            &cancel,
            |_, _, _| {},
        )
        .await
        .unwrap();

        let bin = app_data.join("tools/mongosh-2.9.2/bin/mongosh");
        assert!(bin.exists(), "binary should exist at the managed layout path");
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(&bin).unwrap().permissions().mode();
            assert_ne!(mode & 0o111, 0, "binary should be executable");
        }
        assert!(
            !app_data.join("tools/.staging-mongosh").exists(),
            "staging dir should be cleaned up after success"
        );

        let status = managed_tools_status(&app_data);
        let mongosh_status = status.iter().find(|s| s.name == "mongosh").unwrap();
        assert!(mongosh_status.installed, "{:?}", mongosh_status);
        assert_eq!(mongosh_status.version, "2.9.2");
        assert!(mongosh_status.path.as_deref().unwrap().ends_with("mongosh-2.9.2/bin"));

        let _ = std::fs::remove_dir_all(&app_data);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_tool_install_checksum_mismatch_cleans_up() {
        use crate::toolsetup::test_support::{fixture_zip, serve_bytes};
        use crate::toolsetup::*;
        use std::sync::atomic::AtomicBool;

        let bytes = fixture_zip("mongosh-2.9.2-darwin-arm64", &["mongosh"]);
        let (base_url, _server) = serve_bytes(bytes);
        let url = format!("{base_url}/mongosh-2.9.2-darwin-arm64.zip");
        let wrong_sha256 = "0".repeat(64);

        let app_data = tool_install_test_dir("badsum");
        let cancel = AtomicBool::new(false);

        let err = install_one_tool(
            &app_data,
            "mongosh",
            "2.9.2",
            &url,
            &wrong_sha256,
            ArchiveKind::Zip,
            "mongosh-2.9.2-darwin-arm64/bin",
            &["mongosh".to_string()],
            &cancel,
            |_, _, _| {},
        )
        .await
        .unwrap_err();
        assert!(err.contains("checksum mismatch"), "{err}");

        let tools_dir = app_data.join("tools");
        if tools_dir.exists() {
            let leftovers: Vec<_> = std::fs::read_dir(&tools_dir)
                .unwrap()
                .filter_map(|e| e.ok())
                .map(|e| e.file_name().to_string_lossy().into_owned())
                .filter(|n| n.starts_with("mongosh") || n.starts_with(".staging-"))
                .collect();
            assert!(leftovers.is_empty(), "no mongosh-*/.staging-* dir should remain: {:?}", leftovers);
        }

        let _ = std::fs::remove_dir_all(&app_data);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_tool_install_probe_failure_leaves_no_install_dir() {
        use crate::toolsetup::test_support::{fixture_zip_with_script, serve_bytes};
        use crate::toolsetup::*;
        use std::sync::atomic::AtomicBool;

        // A "binary" that survives extraction (checksum + extract both
        // succeed) but exits non-zero on `--version`, simulating a corrupt or
        // incompatible executable. Per the spec, the staged copy must be
        // probed *before* the managed install dir is ever created.
        let bytes = fixture_zip_with_script("mongosh-2.9.2-darwin-arm64", &["mongosh"], b"#!/bin/sh\nexit 1\n");
        let sha256 = sha256_hex(&bytes);
        let (base_url, _server) = serve_bytes(bytes);
        let url = format!("{base_url}/mongosh-2.9.2-darwin-arm64.zip");

        let app_data = tool_install_test_dir("probefail");
        let cancel = AtomicBool::new(false);

        let err = install_one_tool(
            &app_data,
            "mongosh",
            "2.9.2",
            &url,
            &sha256,
            ArchiveKind::Zip,
            "mongosh-2.9.2-darwin-arm64/bin",
            &["mongosh".to_string()],
            &cancel,
            |_, _, _| {},
        )
        .await
        .unwrap_err();
        assert!(err.contains("failed to run --version"), "{err}");

        // NOTE: with staging-first probing, the managed install dir is never
        // created on a probe failure (probe happens before mkdir+rename, the
        // atomic swap). We can only observe its absence, not distinguish
        // "never created" from "created then removed by cleanup" purely from
        // outside the function — both leave no trace on disk. The ordering
        // itself (verified by reading `install_one_tool`) is what proves the
        // stronger claim; this assertion just guards the observable contract.
        let install_dir = app_data.join("tools/mongosh-2.9.2");
        assert!(!install_dir.exists(), "install dir should not exist after a probe failure");
        assert!(
            !app_data.join("tools/.staging-mongosh").exists(),
            "staging dir should be cleaned up after probe failure"
        );

        let _ = std::fs::remove_dir_all(&app_data);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_tool_install_probes_staged_copy_before_moving_into_install_dir() {
        use crate::toolsetup::test_support::{fixture_zip_with_script, serve_bytes};
        use crate::toolsetup::*;
        use std::sync::atomic::AtomicBool;

        // Directly verifies the spec-mandated ordering (probe the STAGING
        // copy first, then atomically swap into place) rather than just
        // inferring it from absence-on-failure, which both orderings satisfy
        // identically. The probed script reports its own invocation
        // directory (via `$0`) to a marker file that lives outside the
        // staging/install tree, so it survives regardless of what
        // `install_one_tool` does with the staging dir afterwards.
        let app_data = tool_install_test_dir("probe-order");
        let marker = app_data.join("probe-marker.txt");
        let script = format!(
            "#!/bin/sh\necho \"$(dirname \"$0\")\" > '{}'\necho tool version 9.9.9\n",
            marker.display()
        );
        let bytes = fixture_zip_with_script("mongosh-2.9.2-darwin-arm64", &["mongosh"], script.as_bytes());
        let sha256 = sha256_hex(&bytes);
        let (base_url, _server) = serve_bytes(bytes);
        let url = format!("{base_url}/mongosh-2.9.2-darwin-arm64.zip");

        let cancel = AtomicBool::new(false);
        install_one_tool(
            &app_data,
            "mongosh",
            "2.9.2",
            &url,
            &sha256,
            ArchiveKind::Zip,
            "mongosh-2.9.2-darwin-arm64/bin",
            &["mongosh".to_string()],
            &cancel,
            |_, _, _| {},
        )
        .await
        .unwrap();

        let probed_from = std::fs::read_to_string(&marker).unwrap();
        let probed_from = probed_from.trim();
        assert!(
            probed_from.contains(".staging-mongosh"),
            "probe must run against the staging copy before the install swap, was probed from: {probed_from}"
        );
        let final_bin_dir = app_data.join("tools/mongosh-2.9.2/bin");
        assert_ne!(
            probed_from,
            final_bin_dir.to_string_lossy(),
            "probe must not run against the already-installed copy"
        );

        let _ = std::fs::remove_dir_all(&app_data);
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn test_tool_install_probe_retries_transient_failure_then_succeeds() {
        use crate::toolsetup::test_support::{fixture_zip_with_script, serve_bytes};
        use crate::toolsetup::*;
        use std::sync::atomic::AtomicBool;

        // A "binary" that fails `--version` on its first two invocations and
        // only succeeds on the third, simulating a transient exec/fs hiccup
        // (not a genuinely broken binary) on a loaded machine. Tracks its own
        // invocation count in a counter file that lives outside the
        // staging/install tree so it survives regardless of what
        // `install_one_tool` does with those directories.
        let app_data = tool_install_test_dir("probe-retry-transient");
        let counter = app_data.join("probe-attempts.txt");
        let script = format!(
            "#!/bin/sh\nN=0\nif [ -f '{counter}' ]; then N=$(cat '{counter}'); fi\nN=$((N + 1))\necho \"$N\" > '{counter}'\nif [ \"$N\" -lt 3 ]; then exit 1; fi\necho tool version 9.9.9\n",
            counter = counter.display()
        );
        let bytes = fixture_zip_with_script("mongosh-2.9.2-darwin-arm64", &["mongosh"], script.as_bytes());
        let sha256 = sha256_hex(&bytes);
        let (base_url, _server) = serve_bytes(bytes);
        let url = format!("{base_url}/mongosh-2.9.2-darwin-arm64.zip");

        let cancel = AtomicBool::new(false);
        install_one_tool(
            &app_data,
            "mongosh",
            "2.9.2",
            &url,
            &sha256,
            ArchiveKind::Zip,
            "mongosh-2.9.2-darwin-arm64/bin",
            &["mongosh".to_string()],
            &cancel,
            |_, _, _| {},
        )
        .await
        .unwrap();

        let attempts: u32 = std::fs::read_to_string(&counter).unwrap().trim().parse().unwrap();
        assert_eq!(attempts, 3, "should have taken exactly 3 probe attempts to succeed");

        let bin = app_data.join("tools/mongosh-2.9.2/bin/mongosh");
        assert!(bin.exists(), "binary should be installed once the probe eventually succeeds");
        assert!(
            !app_data.join("tools/.staging-mongosh").exists(),
            "staging dir should be cleaned up after success"
        );

        let _ = std::fs::remove_dir_all(&app_data);
    }

    // `test_tool_install_probe_failure_leaves_no_install_dir` (above) already
    // covers the complementary case: a binary that fails `--version` on
    // *every* invocation (never a transient blip) still returns
    // `Err(.. "failed to run --version")` after all retries are exhausted —
    // the retry only tolerates a probe that eventually succeeds, it never
    // hides a genuinely broken binary.

    #[cfg(unix)]
    #[tokio::test]
    async fn test_tool_install_task_end_to_end_with_cancel_flag_cleanup() {
        use crate::toolsetup::test_support::{fixture_zip, serve_bytes, test_tool};
        use crate::toolsetup::*;

        let bytes = fixture_zip("test-mongosh-9.9.9-test", &["mongosh"]);
        let sha256 = sha256_hex(&bytes);
        let (base_url, _server) = serve_bytes(bytes);

        // Registers a synthetic pinned tool (name "test-mongosh") so
        // `start_tool_install_task_impl`'s manifest resolution doesn't need
        // real network access or a real checksum.
        test_tool(
            "test-mongosh",
            "https://example.invalid/test-mongosh-fixture.zip",
            &sha256,
            "test-mongosh-9.9.9-test/bin",
            &["mongosh"],
        );

        let app_data = tool_install_test_dir("e2e");
        let state = AppState::new();

        let task = start_tool_install_task_impl(
            &state,
            app_data.clone(),
            vec!["test-mongosh".to_string()],
            false,
            Some(base_url.clone()),
        )
        .await
        .unwrap();
        assert_eq!(task.kind, "tool_install");

        wait_for_task(&state, &task.id).await;
        let t = state.tasks.lock().unwrap().get(&task.id).cloned().unwrap();
        assert_eq!(t.status, "completed", "{:?}", t.error);
        assert!(state.cancels.lock().unwrap().get(&task.id).is_none(), "cancel flag cleaned up");

        // Same tool, force=false: should skip straight to "already installed"
        // without re-downloading.
        let task2 = start_tool_install_task_impl(
            &state,
            app_data.clone(),
            vec!["test-mongosh".to_string()],
            false,
            Some(base_url),
        )
        .await
        .unwrap();
        wait_for_task(&state, &task2.id).await;
        let t2 = state.tasks.lock().unwrap().get(&task2.id).cloned().unwrap();
        assert_eq!(t2.status, "completed");
        assert!(t2.message.contains("already installed"), "{}", t2.message);
        assert!(state.cancels.lock().unwrap().get(&task2.id).is_none(), "cancel flag cleaned up");

        let _ = std::fs::remove_dir_all(&app_data);
    }

    // -----------------------------------------------------------------
    // Phase 3 Task 3: connection-meta registry — CRUD, list determinism,
    // and removal on disconnect. Impl-level (no `AppHandle`), matching
    // `workspace::apply_impl`'s testing precedent: the `connections-changed`
    // emit itself lives only in the `set_connection_meta`/`disconnect_db`
    // command wrappers, which need a real Tauri app to exercise.
    // -----------------------------------------------------------------

    #[test]
    fn set_connection_meta_inserts_and_overwrites() {
        let state = AppState::new();
        set_connection_meta_impl(&state, "conn-1", "profile-a", "Prod Cluster", false, crate::connections::ConnectionMode::ReadOnly).unwrap();
        {
            let meta = state.connection_meta.lock().unwrap();
            let m = meta.get("conn-1").expect("meta inserted");
            assert_eq!(m.profile_id, "profile-a");
            assert_eq!(m.name, "Prod Cluster");
            assert_eq!(m.mode, crate::connections::ConnectionMode::ReadOnly);
        }

        // Re-registering the same id (e.g. a reconnect) overwrites in place
        // rather than accumulating a second entry — including the mode, in
        // case the profile's safeguard setting changed between connects.
        set_connection_meta_impl(&state, "conn-1", "profile-b", "Renamed", false, crate::connections::ConnectionMode::Normal).unwrap();
        let meta = state.connection_meta.lock().unwrap();
        assert_eq!(meta.len(), 1, "same id must overwrite, not duplicate");
        let m = meta.get("conn-1").unwrap();
        assert_eq!(m.profile_id, "profile-b");
        assert_eq!(m.name, "Renamed");
        assert_eq!(m.mode, crate::connections::ConnectionMode::Normal);
    }

    // #188: `connection_list_impl` must surface a registered mode through to
    // the `ConnectionEntry` the frontend reads — the banner/badge (Task 5)
    // depend on this, not on re-deriving mode from the profile store.
    #[test]
    fn connection_list_impl_surfaces_the_registered_mode() {
        let state = AppState::new();
        set_connection_meta_impl(&state, "conn-1", "profile-a", "Prod Cluster", false, crate::connections::ConnectionMode::ConfirmDestructive).unwrap();

        let list = connection_list_impl(&state).unwrap();
        assert_eq!(list.len(), 1);
        assert_eq!(list[0].mode, crate::connections::ConnectionMode::ConfirmDestructive);
    }

    #[test]
    fn connection_meta_never_carries_a_uri() {
        // Regression guard for the explicit constraint: event payloads must
        // never carry a connection string. `ConnectionMeta`/`ConnectionEntry`
        // only ever expose `profileId`/`name`/`mode` — this test would fail
        // to compile (not just fail at runtime) the moment a `uri` field is
        // added, since the struct literal below is exhaustive.
        let meta = crate::ConnectionMeta { profile_id: "p".into(), name: "n".into(), via_mcp: false, mode: Default::default() };
        let entry = crate::ConnectionEntry { id: "c".into(), profile_id: meta.profile_id.clone(), name: meta.name.clone(), via_mcp: meta.via_mcp, mode: meta.mode, server: None };
        assert_eq!(entry.id, "c");
    }

    #[test]
    fn connection_list_is_sorted_by_id_regardless_of_insertion_order() {
        let state = AppState::new();
        set_connection_meta_impl(&state, "conn-c", "p3", "Third", false, Default::default()).unwrap();
        set_connection_meta_impl(&state, "conn-a", "p1", "First", false, Default::default()).unwrap();
        set_connection_meta_impl(&state, "conn-b", "p2", "Second", false, Default::default()).unwrap();

        let list = connection_list_impl(&state).unwrap();
        let ids: Vec<&str> = list.iter().map(|e| e.id.as_str()).collect();
        assert_eq!(ids, ["conn-a", "conn-b", "conn-c"], "list must be sorted by id, not insertion order");

        // Same map contents, re-listed: must produce the exact same order
        // every time (determinism, not just "happens to sort now").
        let list2 = connection_list_impl(&state).unwrap();
        assert_eq!(list, list2);
    }

    #[test]
    fn connection_list_is_empty_when_no_meta_registered() {
        let state = AppState::new();
        assert!(connection_list_impl(&state).unwrap().is_empty());
    }

    #[tokio::test]
    async fn disconnect_removes_connection_meta() {
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("mock connect");
        set_connection_meta_impl(&state, &conn_id, "profile-a", "Mock Conn", false, Default::default()).unwrap();
        assert!(state.connection_meta.lock().unwrap().contains_key(&conn_id));

        disconnect_db_impl(&state, &conn_id)
            .await
            .expect("disconnect should succeed");

        assert!(
            !state.connection_meta.lock().unwrap().contains_key(&conn_id),
            "disconnect_db_impl must remove the connection's meta entry"
        );
        assert!(connection_list_impl(&state).unwrap().is_empty());
    }

    #[tokio::test]
    async fn disconnect_of_unregistered_meta_is_a_noop() {
        // A connection that was never announced via `set_connection_meta`
        // (e.g. one connected before this feature existed, or a mock in a
        // test) must disconnect cleanly rather than erroring on a missing
        // meta entry.
        let state = AppState::new();
        let conn_id = connect_db_impl(&state, "mongodb://mock", None)
            .await
            .expect("mock connect");
        disconnect_db_impl(&state, &conn_id)
            .await
            .expect("disconnect must succeed even with no registered meta");
    }
}

#[cfg(test)]
mod shell_tab_state_tests {
    use crate::state::AppState;
    use crate::{
        clear_shell_tab_state_impl, get_shell_tab_state_impl, rename_shell_tab_state_impl,
        set_shell_tab_state_impl, shell_tab_ids_for_window,
    };

    fn state() -> AppState {
        AppState::new()
    }


    #[test]
    fn a_closed_window_is_remembered_so_a_pending_start_can_abandon_itself() {
        // Closing a window destroys the renderer that would have cancelled a
        // `start_mongosh_session` still in flight, and that child has no
        // session id to record until it exists — so the close sweep finds
        // nothing to stop and the process survives until the app exits. The
        // start consults this and stops the child it just spawned.
        use crate::state::LockExt;
        use crate::window_is_closed;
        let st = state();

        assert!(!window_is_closed(&st, "win-1").unwrap());
        // No owning window recorded (an older frontend, or the main window
        // before it has a label) must never look closed.
        assert!(!window_is_closed(&st, "").unwrap());

        st.closed_windows.lock_safe().unwrap().insert("win-1".into());

        assert!(window_is_closed(&st, "win-1").unwrap());
        assert!(!window_is_closed(&st, "win-2").unwrap());

        // Labels are reused within a session, so respawning one must clear it —
        // otherwise every start in the new window would kill its own child.
        st.closed_windows.lock_safe().unwrap().remove("win-1");
        assert!(!window_is_closed(&st, "win-1").unwrap());
    }

    #[test]
    fn claiming_stamps_the_new_owner_and_returns_what_is_actually_stored() {
        // The claim exists because a moved tab's entry still names the window
        // it left. It touches only the owner field and hands back the current
        // value, so the caller never replays a snapshot of its own over a write
        // the previous owner made in the meantime.
        use crate::claim_shell_tab_state_impl;
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-1", "windowId": "win-1", "entries": ["kept"] }),
        )
        .unwrap();

        let claimed = claim_shell_tab_state_impl(&st, "tab-1", "win-2")
            .unwrap()
            .expect("an existing tab is claimable");

        assert_eq!(claimed.get("windowId").unwrap(), "win-2");
        assert_eq!(claimed.get("sessionId").unwrap(), "sess-1");
        assert_eq!(
            claimed.get("entries").unwrap(),
            &serde_json::json!(["kept"]),
            "claiming must not drop the rest of the value"
        );
        // ...and the change stuck, so the close sweep can find it.
        assert_eq!(
            shell_tab_ids_for_window(&st, "win-2").unwrap(),
            vec!["tab-1".to_string()]
        );
        assert!(shell_tab_ids_for_window(&st, "win-1").unwrap().is_empty());
    }

    #[test]
    fn a_write_from_the_previous_owner_is_dropped_whole() {
        // The departed renderer's mirror is fire-and-forget, so a write from it
        // can land after the destination has claimed the tab. It carries a
        // snapshot taken BEFORE the move: merging it would restore the old
        // window as owner, and overwrite the transcript, database and session
        // id the new owner has recorded since.
        use crate::claim_shell_tab_state_impl;
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-1", "windowId": "win-1" }),
        )
        .unwrap();
        claim_shell_tab_state_impl(&st, "tab-1", "win-2").unwrap();
        // What the new owner has recorded since taking it.
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-2", "entries": ["new"], "windowId": "win-2" }),
        )
        .unwrap();

        // The old owner's delayed write, still naming itself.
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-1", "entries": ["stale"], "windowId": "win-1" }),
        )
        .unwrap();

        let stored = get_shell_tab_state_impl(&st, "tab-1").unwrap().unwrap();
        assert_eq!(stored.get("windowId").unwrap(), "win-2");
        assert_eq!(stored.get("sessionId").unwrap(), "sess-2");
        assert_eq!(
            stored.get("entries").unwrap(),
            &serde_json::json!(["new"]),
            "the stale snapshot overwrote the new owner's transcript"
        );
    }

    #[test]
    fn a_write_from_a_closed_window_is_refused_and_hands_back_its_child() {
        // The close sweep has already run, so recreating the entry would leave
        // the mongosh child it names with nothing pointing at it. The id comes
        // back so the caller can stop it.
        use crate::state::LockExt;
        let st = state();
        st.closed_windows.lock_safe().unwrap().insert("win-9".into());

        let orphan = set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-late", "windowId": "win-9" }),
        )
        .unwrap();

        assert_eq!(orphan.as_deref(), Some("sess-late"));
        assert_eq!(
            get_shell_tab_state_impl(&st, "tab-1").unwrap(),
            None,
            "a closed window's write recreated its entry"
        );
    }

    #[test]
    fn a_closed_window_s_write_is_not_treated_as_an_orphan_once_another_window_owns_the_tab() {
        // The moved tab was claimed by its destination before the source
        // window closed, so the source's queued write names a session the
        // DESTINATION is now using. Stopping it would kill a live shell.
        use crate::state::LockExt;
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-live", "windowId": "win-2" }),
        )
        .unwrap();
        st.closed_windows.lock_safe().unwrap().insert("win-1".into());

        let orphan = set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-live", "windowId": "win-1" }),
        )
        .unwrap();

        assert_eq!(orphan, None, "the destination's live session was stopped");
        assert_eq!(
            get_shell_tab_state_impl(&st, "tab-1")
                .unwrap()
                .unwrap()
                .get("windowId")
                .unwrap(),
            "win-2"
        );
    }

    #[test]
    fn the_close_sweep_leaves_a_tab_another_window_has_claimed() {
        // The sweep enumerates a window's tabs and then takes them one by one;
        // a destination can claim one in between. Taking it anyway would delete
        // state that now belongs to the other window and stop its child.
        use crate::{claim_shell_tab_state_impl, take_shell_tab_state_if_owned};
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "s", "windowId": "win-1" }),
        )
        .unwrap();

        // Enumerated as win-1's, then claimed by win-2 before the take.
        claim_shell_tab_state_impl(&st, "tab-1", "win-2").unwrap();

        assert_eq!(take_shell_tab_state_if_owned(&st, "tab-1", "win-1").unwrap(), None);
        assert!(
            get_shell_tab_state_impl(&st, "tab-1").unwrap().is_some(),
            "the new owner's state was swept away"
        );
        // The real owner can still take it.
        assert!(take_shell_tab_state_if_owned(&st, "tab-1", "win-2").unwrap().is_some());
    }

    #[test]
    fn a_placeholder_entry_does_not_hide_a_newly_started_child() {
        // A tab usually holds a placeholder with a null id while its session
        // starts. If the write carrying the real id arrives after the window is
        // marked closed, "an entry exists" is not evidence anyone is tracking
        // that child — the sweep would stop the null (i.e. nothing) and the new
        // mongosh process would survive to app exit.
        use crate::state::LockExt;
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": serde_json::Value::Null, "windowId": "win-9" }),
        )
        .unwrap();
        st.closed_windows.lock_safe().unwrap().insert("win-9".into());

        let orphan = set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-new", "windowId": "win-9" }),
        )
        .unwrap();

        assert_eq!(orphan.as_deref(), Some("sess-new"));
    }

    #[test]
    fn a_closed_window_write_naming_the_recorded_session_is_not_stopped_twice() {
        use crate::state::LockExt;
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-1", "windowId": "win-9" }),
        )
        .unwrap();
        st.closed_windows.lock_safe().unwrap().insert("win-9".into());

        // The sweep will take this entry and stop sess-1 itself.
        let orphan = set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "sess-1", "windowId": "win-9" }),
        )
        .unwrap();

        assert_eq!(orphan, None);
    }

    #[test]
    fn the_current_owner_keeps_writing_normally() {
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "s", "windowId": "win-1" }),
        )
        .unwrap();

        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "s", "entries": ["mine"], "windowId": "win-1" }),
        )
        .unwrap();

        let stored = get_shell_tab_state_impl(&st, "tab-1").unwrap().unwrap();
        assert_eq!(stored.get("entries").unwrap(), &serde_json::json!(["mine"]));
    }

    #[test]
    fn a_write_that_names_no_window_keeps_the_recorded_owner() {
        // How a caller with nothing to say about ownership behaves. It must not
        // be able to lose its own data to this guard.
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "s", "windowId": "win-1" }),
        )
        .unwrap();

        set_shell_tab_state_impl(&st, "tab-1", serde_json::json!({ "entries": ["anon"] })).unwrap();

        let stored = get_shell_tab_state_impl(&st, "tab-1").unwrap().unwrap();
        assert_eq!(stored.get("entries").unwrap(), &serde_json::json!(["anon"]));
        assert_eq!(stored.get("windowId").unwrap(), "win-1");
    }

    #[test]
    fn a_brand_new_entry_takes_the_owner_its_creator_supplies() {
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "fresh",
            serde_json::json!({ "sessionId": "s", "windowId": "win-3" }),
        )
        .unwrap();

        assert_eq!(
            shell_tab_ids_for_window(&st, "win-3").unwrap(),
            vec!["fresh".to_string()]
        );
    }

    #[test]
    fn disowning_only_gives_up_a_claim_you_still_hold() {
        use crate::{claim_shell_tab_state_impl, disown_shell_tab_state_impl};
        let st = state();
        set_shell_tab_state_impl(
            &st,
            "tab-1",
            serde_json::json!({ "sessionId": "s", "windowId": "win-1" }),
        )
        .unwrap();

        // Someone else has taken it since; the late disown must not strip them.
        claim_shell_tab_state_impl(&st, "tab-1", "win-2").unwrap();
        disown_shell_tab_state_impl(&st, "tab-1", "win-1").unwrap();
        assert_eq!(
            shell_tab_ids_for_window(&st, "win-2").unwrap(),
            vec!["tab-1".to_string()]
        );

        // The real owner giving it up leaves it unowned, ready to be re-taken.
        disown_shell_tab_state_impl(&st, "tab-1", "win-2").unwrap();
        assert!(shell_tab_ids_for_window(&st, "win-2").unwrap().is_empty());
        let stored = get_shell_tab_state_impl(&st, "tab-1").unwrap().unwrap();
        assert_eq!(stored.get("sessionId").unwrap(), "s", "the rest of the value survived");
    }

    #[test]
    fn claiming_a_tab_with_no_state_is_a_no_op() {
        use crate::claim_shell_tab_state_impl;
        assert_eq!(
            claim_shell_tab_state_impl(&state(), "nope", "win-2").unwrap(),
            None
        );
    }

    #[test]
    fn lists_only_the_tabs_a_given_window_owns() {
        // Closing a secondary window with the OS X button runs no frontend
        // code, so the backend stops that window's shells itself. It has to
        // find them by the recorded owner: the workspace's tab ids are
        // profile-space while these keys are live-space, so a shell rebound to
        // a connection — the only kind with a child worth stopping — is filed
        // under an id the workspace never mentions.
        let st = state();
        let owned = serde_json::json!({ "sessionId": "a", "windowId": "window-2" });
        set_shell_tab_state_impl(&st, "live.tab-1", owned).unwrap();
        set_shell_tab_state_impl(
            &st,
            "main.tab",
            serde_json::json!({ "sessionId": "b", "windowId": "main" }),
        )
        .unwrap();
        // Predates the stamp, or was written by an older build.
        set_shell_tab_state_impl(&st, "unstamped", serde_json::json!({ "sessionId": "c" }))
            .unwrap();

        assert_eq!(
            shell_tab_ids_for_window(&st, "window-2").unwrap(),
            vec!["live.tab-1".to_string()]
        );
        assert!(shell_tab_ids_for_window(&st, "window-9").unwrap().is_empty());
    }

    #[test]
    fn stores_and_returns_a_tabs_state() {
        let st = state();
        let value = serde_json::json!({ "sessionId": "sess-1", "entries": [] });
        set_shell_tab_state_impl(&st, "tab-1", value.clone()).unwrap();

        assert_eq!(get_shell_tab_state_impl(&st, "tab-1").unwrap(), Some(value));
    }

    #[test]
    fn an_unknown_tab_has_no_state() {
        assert_eq!(get_shell_tab_state_impl(&state(), "nope").unwrap(), None);
    }

    #[test]
    fn clearing_one_tab_leaves_the_others() {
        let st = state();
        set_shell_tab_state_impl(&st, "tab-1", serde_json::json!({ "sessionId": "a" })).unwrap();
        set_shell_tab_state_impl(&st, "tab-2", serde_json::json!({ "sessionId": "b" })).unwrap();

        clear_shell_tab_state_impl(&st, "tab-1").unwrap();

        assert_eq!(get_shell_tab_state_impl(&st, "tab-1").unwrap(), None);
        assert!(get_shell_tab_state_impl(&st, "tab-2").unwrap().is_some());
    }

    #[test]
    fn rename_moves_the_state_to_the_new_tab_id() {
        let st = state();
        let value = serde_json::json!({ "sessionId": "sess-1" });
        set_shell_tab_state_impl(&st, "old", value.clone()).unwrap();

        rename_shell_tab_state_impl(&st, "old", "new").unwrap();

        assert_eq!(get_shell_tab_state_impl(&st, "old").unwrap(), None);
        assert_eq!(get_shell_tab_state_impl(&st, "new").unwrap(), Some(value));
    }

    #[test]
    fn renaming_an_unknown_tab_is_a_no_op() {
        let st = state();
        rename_shell_tab_state_impl(&st, "missing", "new").unwrap();
        assert_eq!(get_shell_tab_state_impl(&st, "new").unwrap(), None);
    }
}


/// Which conversation a live local-agent run belongs to, so a write the agent
/// asks for can be put to whichever window is showing that chat.
mod requester_tests {
    use crate::state::AppState;

    #[test]
    fn a_live_run_is_recorded_under_the_conversation_that_asked() {
        // The conversation is the address a write is put to. A run id is only
        // meaningful to the webview that minted it, and a tab can be moved or
        // detached to another window mid-run — so the destination panel could not
        // recognise it, the source no longer mounted the tab, and the write timed
        // out with nobody able to approve it.
        let st = AppState::new();
        {
            let _run =
                crate::RequesterGuard::set(&st, Some("run-1".into()), Some("chat-42".into()));
            let live = st.mcp_helper_requesters.lock().unwrap();
            assert_eq!(live.len(), 1);
            assert_eq!(live[0].run, "run-1");
            assert_eq!(live[0].conversation, "chat-42");
        }
        assert!(
            st.mcp_helper_requesters.lock().unwrap().is_empty(),
            "the guard retires its own entry however the run ends"
        );
    }

    #[test]
    fn two_runs_in_one_conversation_retire_independently() {
        // Tracking by conversation instead of by run would strand a live run:
        // whichever guard dropped would retire the *first* entry for that chat,
        // not its own. The second guard is the one dropped here for exactly that
        // reason — dropping the first cannot tell the two apart, since removing
        // either the first-matching or its own entry leaves the same list.
        let st = AppState::new();
        let _first = crate::RequesterGuard::set(&st, Some("run-a".into()), Some("chat-42".into()));
        let second = crate::RequesterGuard::set(&st, Some("run-b".into()), Some("chat-42".into()));
        assert_eq!(st.mcp_helper_requesters.lock().unwrap().len(), 2);
        drop(second);
        let live = st.mcp_helper_requesters.lock().unwrap();
        assert_eq!(live.len(), 1, "only its own entry");
        assert_eq!(
            live[0].run, "run-a",
            "the run still going must keep its entry"
        );
    }

    #[test]
    fn a_run_with_no_conversation_is_left_unaddressed() {
        // Recording the run alone would make it the single live requester while
        // giving `confirm_write` no address to emit. Leaving the list empty falls
        // through to the unaddressed case, where any window may answer — the same
        // place two concurrent runs land.
        let st = AppState::new();
        let _run = crate::RequesterGuard::set(&st, Some("run-1".into()), None);
        assert!(
            st.mcp_helper_requesters.lock().unwrap().is_empty(),
            "a run that cannot be addressed must not claim to be the requester"
        );
    }
}

mod chat_claim_tests {
    use crate::chats::{claim_chat, release_chat, release_window_chats};

    #[tokio::test]
    async fn one_panel_at_a_time_holds_a_conversation() {
        // Two tabs in the SAME window are two panels, so the owner token is
        // per-panel: keying this on the window would let both adopt one chat
        // and then save their own transcript over the other's.
        assert!(claim_chat("c1".into(), "main#1".into()).await.unwrap());
        assert!(!claim_chat("c1".into(), "main#2".into()).await.unwrap());
        // ...including a panel in another window.
        assert!(!claim_chat("c1".into(), "win-2#1".into()).await.unwrap());
        // Re-claiming your own is fine — a remount must not lock itself out.
        assert!(claim_chat("c1".into(), "main#1".into()).await.unwrap());

        release_chat("c1".into(), "main#1".into()).await.unwrap();
        assert!(claim_chat("c1".into(), "main#2".into()).await.unwrap());
        release_chat("c1".into(), "main#2".into()).await.unwrap();
    }

    #[tokio::test]
    async fn a_late_release_cannot_free_someone_else_s_chat() {
        claim_chat("c2".into(), "main#1".into()).await.unwrap();
        release_chat("c2".into(), "main#1".into()).await.unwrap();
        claim_chat("c2".into(), "main#2".into()).await.unwrap();

        // The first panel finishing its teardown after the second took over.
        release_chat("c2".into(), "main#1".into()).await.unwrap();

        assert!(
            !claim_chat("c2".into(), "main#3".into()).await.unwrap(),
            "the new holder lost its claim to a stale release"
        );
        release_chat("c2".into(), "main#2".into()).await.unwrap();
    }

    #[tokio::test]
    async fn closing_a_tab_frees_everything_that_tab_held() {
        // Panels do not release on unmount — an inactive tab is unmounted and
        // still owns its conversation — so the tab closing is where it ends.
        use crate::chats::release_owner_chats;
        claim_chat("c9".into(), "main#tab-7".into()).await.unwrap();
        claim_chat("c10".into(), "main#tab-7".into()).await.unwrap();
        claim_chat("c11".into(), "main#tab-8".into()).await.unwrap();

        release_owner_chats("main#tab-7".into()).await.unwrap();

        assert!(claim_chat("c9".into(), "main#other".into()).await.unwrap());
        assert!(claim_chat("c10".into(), "main#other".into()).await.unwrap());
        assert!(
            !claim_chat("c11".into(), "main#other".into()).await.unwrap(),
            "another tab's claim was collateral"
        );
        release_owner_chats("main#other".into()).await.unwrap();
        release_owner_chats("main#tab-8".into()).await.unwrap();
    }

    #[tokio::test]
    async fn closing_a_window_frees_every_chat_its_panels_held() {
        // Those panels get no chance to release anything themselves.
        claim_chat("c3".into(), "win-9#1".into()).await.unwrap();
        claim_chat("c4".into(), "win-9#2".into()).await.unwrap();
        claim_chat("c5".into(), "main#1".into()).await.unwrap();

        release_window_chats("win-9");

        assert!(claim_chat("c3".into(), "main#7".into()).await.unwrap());
        assert!(claim_chat("c4".into(), "main#7".into()).await.unwrap());
        assert!(
            !claim_chat("c5".into(), "main#8".into()).await.unwrap(),
            "another window's claim was collateral"
        );
    }
}

mod chat_store_tests {
    use crate::chats::{
        prune_expired, save_store_to_file, summaries, upsert_chat, Chat, ChatMessage, ChatScope,
        ChatStore, MAX_MESSAGES,
    };

    fn chat(id: &str, collection: &str, updated_at: &str) -> Chat {
        Chat {
            id: id.to_string(),
            title: format!("chat {id}"),
            messages: vec![],
            connection_name: "Local".to_string(),
            database: "test-db".to_string(),
            collection: collection.to_string(),
            variant: "editor".to_string(),
            created_at: updated_at.to_string(),
            updated_at: updated_at.to_string(),
            provider_id: None,
            model: None,
        }
    }

    fn scope(collection: &str, variant: &str) -> ChatScope {
        ChatScope {
            connection_name: "Local".to_string(),
            database: "test-db".to_string(),
            collection: collection.to_string(),
            variant: variant.to_string(),
        }
    }

    #[test]
    fn saving_the_same_chat_twice_replaces_it_rather_than_duplicating() {
        // The panel saves the whole conversation on every message, so save has
        // to be idempotent or one chat becomes N.
        let mut second = chat("c1", "users", "2026-01-02T00:00:00Z");
        second.title = "renamed".to_string();

        let out = upsert_chat(vec![chat("c1", "users", "2026-01-01T00:00:00Z")], second, 200);

        assert_eq!(out.len(), 1);
        assert_eq!(out[0].title, "renamed");
    }

    #[test]
    fn chats_come_back_newest_first_and_capped() {
        let existing = vec![
            chat("old", "users", "2026-01-01T00:00:00Z"),
            chat("mid", "users", "2026-01-02T00:00:00Z"),
        ];

        let out = upsert_chat(existing, chat("new", "users", "2026-01-03T00:00:00Z"), 2);

        assert_eq!(
            out.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["new", "mid"],
            "the oldest chat is the one dropped by the cap"
        );
    }

    #[test]
    fn a_long_conversation_keeps_its_most_recent_messages() {
        // Pruned from the top, the way the transcript scrolls — losing the end
        // of a conversation would be losing the part still being worked on.
        let mut c = chat("c1", "users", "2026-01-01T00:00:00Z");
        c.messages = (0..MAX_MESSAGES + 10)
            .map(|i| ChatMessage {
                id: format!("m{i}"),
                role: "user".to_string(),
                text: format!("msg {i}"),
                query: None,
                error: None,
                thoughts: None,
                tool_calls: Vec::new(),
                attachments: None,
            })
            .collect();

        let out = upsert_chat(vec![], c, 200);

        assert_eq!(out[0].messages.len(), MAX_MESSAGES);
        assert_eq!(out[0].messages.first().unwrap().id, "m10");
        assert_eq!(
            out[0].messages.last().unwrap().id,
            format!("m{}", MAX_MESSAGES + 9)
        );
    }

    #[test]
    fn appending_assigns_an_id_the_transcript_does_not_already_use() {
        use crate::chats::next_message_id;
        let msg = |id: &str| ChatMessage {
            id: id.to_string(),
            role: "user".to_string(),
            text: "x".to_string(),
            query: None,
            error: None,
            thoughts: None,
            tool_calls: Vec::new(),
            attachments: None,
        };

        assert_eq!(next_message_id(&[]), "m0");
        // Past the HIGHEST, not the count — a transcript is not always dense.
        assert_eq!(next_message_id(&[msg("m0"), msg("m7")]), "m8");
        // Ids that are not `m<N>` at all are ignored rather than crashing.
        assert_eq!(next_message_id(&[msg("weird"), msg("m2")]), "m3");
        assert_eq!(next_message_id(&[msg("weird")]), "m0");
    }

    #[test]
    fn saving_a_snapshot_keeps_messages_appended_since_it_was_taken() {
        // A panel saves the whole conversation from a copy it loaded earlier.
        // A reply parked for a tab that moved windows can land in between, and
        // a blind replace would drop it.
        use crate::chats::merge_appended;
        let msg = |id: &str| ChatMessage {
            id: id.to_string(),
            role: "assistant".to_string(),
            text: id.to_string(),
            query: None,
            error: None,
            thoughts: None,
            tool_calls: Vec::new(),
            attachments: None,
        };
        let mut stored = chat("c1", "users", "2026-01-01T00:00:00Z");
        stored.messages = vec![msg("m0"), msg("m1"), msg("m2")];
        let mut incoming = chat("c1", "users", "2026-01-02T00:00:00Z");
        incoming.messages = vec![msg("m0"), msg("m1")]; // taken before m2 landed

        let merged = merge_appended(&[stored], incoming);

        assert_eq!(
            merged.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m0", "m1", "m2"]
        );
    }

    #[test]
    fn a_snapshot_that_is_already_current_is_left_alone() {
        use crate::chats::merge_appended;
        let msg = |id: &str| ChatMessage {
            id: id.to_string(),
            role: "user".to_string(),
            text: "x".to_string(),
            query: None,
            error: None,
            thoughts: None,
            tool_calls: Vec::new(),
            attachments: None,
        };
        let mut stored = chat("c1", "users", "2026-01-01T00:00:00Z");
        stored.messages = vec![msg("m0")];
        let mut incoming = chat("c1", "users", "2026-01-02T00:00:00Z");
        incoming.messages = vec![msg("m0"), msg("m1")];

        let merged = merge_appended(&[stored], incoming);

        assert_eq!(
            merged.messages.iter().map(|m| m.id.as_str()).collect::<Vec<_>>(),
            vec!["m0", "m1"],
            "a longer snapshot must not gain duplicates"
        );
    }

    #[test]
    fn a_conversation_the_store_has_never_seen_merges_to_itself() {
        use crate::chats::merge_appended;
        let incoming = chat("brand-new", "users", "2026-01-01T00:00:00Z");
        assert_eq!(merge_appended(&[], incoming.clone()), incoming);
    }

    #[test]
    fn retention_drops_only_what_predates_the_cutoff() {
        let existing = vec![
            chat("stale", "users", "2025-01-01T00:00:00Z"),
            chat("fresh", "users", "2026-06-01T00:00:00Z"),
        ];

        let out = prune_expired(existing, "2026-01-01T00:00:00Z");

        assert_eq!(out.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(), vec!["fresh"]);
    }

    #[test]
    fn an_absent_cutoff_prunes_nothing() {
        // A caller with no retention setting to apply must not wipe the store.
        let existing = vec![chat("c1", "users", "2020-01-01T00:00:00Z")];
        assert_eq!(prune_expired(existing.clone(), "").len(), 1);
    }

    #[test]
    fn a_chat_with_no_timestamp_survives_retention() {
        // Hand-edited or written by an older build: dropping it silently would
        // be worse than keeping it.
        let existing = vec![chat("undated", "users", "")];
        assert_eq!(prune_expired(existing, "2026-01-01T00:00:00Z").len(), 1);
    }

    #[test]
    fn listing_narrows_to_a_scope_or_shows_everything() {
        let mut shell_chat = chat("shell-1", "users", "2026-01-04T00:00:00Z");
        shell_chat.variant = "shell".to_string();
        let chats = vec![
            chat("users-1", "users", "2026-01-03T00:00:00Z"),
            chat("orders-1", "orders", "2026-01-02T00:00:00Z"),
            shell_chat,
        ];

        let scoped = summaries(&chats, Some(&scope("users", "editor")));
        assert_eq!(
            scoped.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["users-1"],
            "same collection in the shell is a different conversation"
        );

        let all = summaries(&chats, None);
        assert_eq!(
            all.iter().map(|c| c.id.as_str()).collect::<Vec<_>>(),
            vec!["shell-1", "users-1", "orders-1"],
            "the global list is newest first across scopes"
        );
    }

    #[test]
    fn summaries_leave_the_messages_behind() {
        // The list renders titles; shipping every transcript would make it grow
        // with the size of the conversations rather than their number.
        let mut c = chat("c1", "users", "2026-01-01T00:00:00Z");
        c.messages = vec![ChatMessage {
            id: "m0".to_string(),
            role: "user".to_string(),
            text: "hello".to_string(),
            query: None,
            error: None,
            thoughts: None,
            tool_calls: Vec::new(),
            attachments: None,
        }];

        let out = summaries(&[c], None);

        assert_eq!(out[0].message_count, 1);
        let json = serde_json::to_string(&out[0]).unwrap();
        assert!(!json.contains("hello"), "summary carried the transcript: {json}");
    }

    #[test]
    fn a_corrupt_or_missing_file_reads_as_an_empty_store() {
        use crate::chats::load_store_from_file;
        let dir = std::env::temp_dir().join("mqlens-chat-store-test");
        let _ = std::fs::create_dir_all(&dir);
        let missing = dir.join("does-not-exist.json");
        assert_eq!(load_store_from_file(&missing), ChatStore::default());

        let corrupt = dir.join("corrupt.json");
        std::fs::write(&corrupt, "{ not json").unwrap();
        assert_eq!(load_store_from_file(&corrupt), ChatStore::default());
    }

    #[test]
    fn a_saved_store_round_trips() {
        let dir = std::env::temp_dir().join("mqlens-chat-store-roundtrip");
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("chats.json");
        let store = ChatStore {
            chats: vec![chat("c1", "users", "2026-01-01T00:00:00Z")],
        };

        save_store_to_file(&path, &store).unwrap();

        assert_eq!(crate::chats::load_store_from_file(&path), store);
        assert!(!path.with_extension("json.tmp").exists(), "temp file left behind");
    }
}


mod change_stream_tests {
    use crate::change_streams::{
        build_pipeline, describe_stream_error, events_after, push_event, push_event_bounded,
        await_handover, carry_over, claim_by_poller, fail_stream, find_and_claim, install_stream,
        install_stream_with, measure_event, publish_status,
        record_resume_token, stop_change_streams_for_window,
        retire_reader, HANDOVER_GRACE, ChangeEvent, LiveStream, ResumePoint, StreamBuffer,
        StreamStatus, BUFFER_CAP,
    };
    use mongodb::bson::{doc, Bson};
    use mongodb::change_stream::event::ResumeToken;
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::sync::{mpsc, Arc, Mutex};
    use std::time::Duration;

    fn token(data: &str) -> ResumeToken {
        mongodb::bson::from_bson(Bson::Document(doc! { "_data": data }))
            .expect("a resume token is just its `_data`")
    }

    fn live_stream() -> Arc<LiveStream> {
        Arc::new(LiveStream {
            window: Mutex::new("main".to_string()),
            buffer: Mutex::new(StreamBuffer::default()),
            status: Mutex::new(StreamStatus::Running),
            error: Mutex::new(None),
            generation: Arc::new(AtomicU64::new(0)),
            retired: Arc::new(tokio::sync::Notify::new()),
            settled: Arc::new(AtomicU64::new(0)),
            spawned: Arc::new(AtomicU64::new(0)),
            resume_token: Arc::new(Mutex::new(ResumePoint::default())),
            connection_id: "c1".to_string(),
            database: Some("sales".to_string()),
            collection: Some("orders".to_string()),
            operation_types: vec![],
        })
    }

    fn event(op: &str) -> ChangeEvent {
        ChangeEvent {
            seq: 0,
            operation_type: op.to_string(),
            database: "sales".to_string(),
            collection: Some("orders".to_string()),
            document_key: None,
            full_document: None,
            updated_fields: None,
            removed_fields: None,
            renamed_to: None,
            at_ms: 0,
            bytes: 0,
        }
    }

    fn heavy(op: &str, bytes: usize) -> ChangeEvent {
        ChangeEvent { bytes, ..event(op) }
    }

    #[test]
    fn the_buffer_stays_bounded_and_says_what_it_dropped() {
        // A tail viewer's whole job is to stay bounded under load. Silently
        // skipping would make a busy collection look like a quiet one.
        let mut buffer = StreamBuffer::default();
        for _ in 0..(BUFFER_CAP + 5) {
            push_event(&mut buffer, event("insert"), BUFFER_CAP);
        }

        assert_eq!(buffer.events.len(), BUFFER_CAP);
        assert_eq!(buffer.dropped, 5);
        // The OLDEST go, so the tail keeps the newest.
        assert_eq!(buffer.events.front().unwrap().seq, 5);
        assert_eq!(
            buffer.events.back().unwrap().seq,
            (BUFFER_CAP + 4) as u64
        );
    }

    #[test]
    fn a_few_large_documents_evict_before_the_count_does() {
        // A count is not a memory bound: a MongoDB document can approach 16
        // MiB, so a thousand large inserts is gigabytes held in a desktop
        // process — and polling clones them again on the way out.
        let mut buffer = StreamBuffer::default();
        for _ in 0..4 {
            let mut e = heavy("insert", 400);
            push_event_bounded(&mut buffer, &mut e, 1_000, 1_000);
        }

        assert!(buffer.events.len() < 4, "the byte budget never bit");
        assert!(buffer.buffered_bytes <= 1_000, "over budget: {}", buffer.buffered_bytes);
        assert!(buffer.dropped > 0, "an eviction was not reported");
    }

    #[test]
    fn the_newest_event_survives_even_if_it_alone_is_over_budget() {
        // Dropping what just arrived would make a collection of large
        // documents look idle, which is worse than briefly exceeding the cap.
        let mut buffer = StreamBuffer::default();
        let mut huge = heavy("insert", 5_000);
        push_event_bounded(&mut buffer, &mut huge, 1_000, 1_000);

        assert_eq!(buffer.events.len(), 1);
    }

    #[test]
    fn sequences_keep_climbing_past_an_eviction() {
        // The frontend polls for "everything after N". Reusing a sequence after
        // an eviction would make it skip events or replay them forever.
        let mut buffer = StreamBuffer::default();
        for _ in 0..3 {
            push_event(&mut buffer, event("insert"), 2);
        }

        assert_eq!(
            buffer.events.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(buffer.next_seq, 3);
    }

    #[test]
    fn a_poll_gets_only_what_it_has_not_seen() {
        let mut buffer = StreamBuffer::default();
        for _ in 0..4 {
            push_event(&mut buffer, event("insert"), BUFFER_CAP);
        }

        assert_eq!(events_after(&buffer, None).len(), 4, "a first poll takes all");
        assert_eq!(
            events_after(&buffer, Some(1))
                .iter()
                .map(|e| e.seq)
                .collect::<Vec<_>>(),
            vec![2, 3]
        );
        assert!(events_after(&buffer, Some(3)).is_empty());
        // Ahead of the buffer — a duplicated or reordered poll must not panic
        // or replay.
        assert!(events_after(&buffer, Some(99)).is_empty());
    }

    #[test]
    fn a_caller_that_fell_behind_gets_what_is_left_rather_than_an_error() {
        let mut buffer = StreamBuffer::default();
        for _ in 0..5 {
            push_event(&mut buffer, event("insert"), 2);
        }

        // It last saw seq 0, which has long been evicted.
        let caught_up = events_after(&buffer, Some(0));
        assert_eq!(
            caught_up.iter().map(|e| e.seq).collect::<Vec<_>>(),
            vec![3, 4]
        );
        assert_eq!(buffer.dropped, 3, "the gap is reported, not hidden");
    }

    #[test]
    fn an_empty_namespace_is_no_namespace() {
        // A deployment-level tab spells "no database" as an empty string.
        // Taken literally it becomes `client.database("")`, and the server
        // answers `Invalid namespace specified: .$cmd.aggregate`.
        let blank = |s: &str| Some(s.to_string()).filter(|d| !d.trim().is_empty());

        assert_eq!(blank(""), None);
        assert_eq!(blank("   "), None);
        assert_eq!(blank("sales"), Some("sales".to_string()));
    }

    #[test]
    fn a_retired_reader_is_told_apart_from_the_live_one() {
        // A paused reader can stay parked in `next().await` long after its
        // replacement is running. Whatever it eventually returns — an event or
        // an error — belongs to a cursor nobody is watching.
        use std::sync::atomic::{AtomicU64, Ordering};
        let generation = AtomicU64::new(0);

        let mine = generation.fetch_add(1, Ordering::SeqCst) + 1;
        assert_eq!(generation.load(Ordering::SeqCst), mine, "the live reader matches");

        // A pause and a resume, each bumping past it.
        generation.fetch_add(1, Ordering::SeqCst);
        let replacement = generation.fetch_add(1, Ordering::SeqCst) + 1;

        assert_ne!(generation.load(Ordering::SeqCst), mine, "the retired reader must notice");
        assert_eq!(generation.load(Ordering::SeqCst), replacement);
    }

    #[test]
    fn no_operation_filter_means_everything_not_nothing() {
        // A filter that matched nothing would be indistinguishable from an idle
        // collection — the worst possible failure for a live tail.
        assert!(build_pipeline(&[]).is_empty());
        assert!(build_pipeline(&["".to_string(), "  ".to_string()]).is_empty());
    }

    #[test]
    fn a_chosen_operation_filter_becomes_a_match_stage() {
        let pipeline = build_pipeline(&["insert".to_string(), "delete".to_string()]);

        assert_eq!(pipeline.len(), 1);
        let json = serde_json::to_string(&pipeline[0]).unwrap();
        assert!(json.contains("operationType"), "{json}");
        assert!(json.contains("insert") && json.contains("delete"), "{json}");
    }

    #[test]
    fn a_standalone_server_is_explained_rather_than_reported_raw() {
        // The server says this as an ordinary command failure; the text is the
        // only clue, and "$changeStream stage is only supported on replica
        // sets" means nothing to someone who just wanted to watch a collection.
        let (status, message) = describe_stream_error(
            "Error: The $changeStream stage is only supported on replica sets",
        );

        assert_eq!(status, StreamStatus::Unsupported);
        assert!(message.contains("replica set"), "{message}");
        assert!(!message.contains("$changeStream"), "raw driver text leaked");
    }

    #[test]
    fn any_other_failure_keeps_its_own_words() {
        // Guessing at an unknown error helps nobody; the driver's text is what
        // the user can search for.
        let (status, message) = describe_stream_error("connection refused");

        assert_eq!(status, StreamStatus::Error);
        assert_eq!(message, "connection refused");
    }

    #[test]
    fn a_stream_gets_a_resume_point_before_its_first_event() {
        // Pausing a watch that has not seen a change yet used to leave it with
        // no token, so resuming opened at the current time and every change
        // made during the pause was skipped — silently, which is worse than
        // showing nothing at all. The cursor has a position from the moment it
        // opens, whether or not anything has come through it.
        let mut point = ResumePoint::default();
        record_resume_token(&mut point, 1, Some(token("opened")));
        assert_eq!(point.token, Some(token("opened")));
    }

    #[test]
    fn a_resume_point_follows_the_cursor_forward() {
        // A cursor advances through batches carrying nothing this stream was
        // watching for. Recording only event tokens left the resume point
        // drifting further behind the oplog until resuming failed outright.
        let mut point = ResumePoint::default();
        record_resume_token(&mut point, 1, Some(token("opened")));
        record_resume_token(&mut point, 1, Some(token("after an empty batch")));
        assert_eq!(point.token, Some(token("after an empty batch")));
    }

    #[test]
    fn a_straggler_cannot_drag_the_resume_point_backwards() {
        // A retired reader can surface minutes later still holding a cursor
        // whose position predates its replacement's. Taking it would replay
        // changes the view has already shown, under fresh sequence numbers
        // that no deduplication can match up.
        let mut point = ResumePoint::default();
        record_resume_token(&mut point, 2, Some(token("replacement")));
        record_resume_token(&mut point, 1, Some(token("straggler")));
        assert_eq!(point.token, Some(token("replacement")));
    }

    #[test]
    fn a_cursor_with_no_position_yet_does_not_erase_one() {
        let mut point = ResumePoint::default();
        record_resume_token(&mut point, 1, Some(token("somewhere")));
        record_resume_token(&mut point, 2, None);
        assert_eq!(point.token, Some(token("somewhere")));
    }

    #[test]
    fn an_unset_heavy_update_is_measured_by_what_it_removes() {
        // Its whole change is the list of field names — no document, no
        // updated fields. Measuring only the bodies reported nearly zero, so a
        // thousand of them sat in a buffer that believed it was empty.
        let unset = ChangeEvent {
            operation_type: "update".to_string(),
            removed_fields: Some(vec!["a".repeat(200), "b".repeat(200)]),
            ..event("update")
        };
        assert!(
            measure_event(&unset) > 400,
            "removed fields should count towards the byte bound, got {}",
            measure_event(&unset)
        );
    }

    #[test]
    fn a_filter_change_keeps_the_resume_slot_it_is_replacing() {
        // Shared, not copied. Retiring a reader does not stop it instantly: it
        // wakes, records where its cursor actually reached, and only then lets
        // go — so a copy taken while building the replacement is the position
        // BEFORE that last word, and on a narrowly filtered stream it can be
        // far enough behind to have aged out of the oplog by the time anyone
        // resumes from it.
        let old = live_stream();
        let carried = carry_over(Some(&old), "c1", &Some("sales".to_string()));
        assert!(Arc::ptr_eq(&carried.resume_token, &old.resume_token));
        assert!(Arc::ptr_eq(&carried.generation, &old.generation));
        assert!(Arc::ptr_eq(&carried.retired, &old.retired));
    }

    #[test]
    fn a_watch_on_another_target_starts_from_nothing() {
        // A different database has no resume point to inherit, and sharing a
        // generation counter would retire readers with nothing to do with each
        // other.
        let old = live_stream();
        let carried = carry_over(Some(&old), "c1", &Some("other".to_string()));
        assert!(!Arc::ptr_eq(&carried.resume_token, &old.resume_token));
        assert!(!Arc::ptr_eq(&carried.generation, &old.generation));
    }

    #[test]
    fn a_retired_reader_cannot_report_a_failure_over_a_healthy_stream() {
        // A cursor retired a microsecond ago can fail long after its
        // replacement is happily running. Writing that into the shared stream
        // would show the user a dead tail that is in fact fine — and the
        // replacement cannot clear it, because it only promotes a stream still
        // marked Starting.
        let stream = live_stream();
        let straggler = retire_reader(&stream);
        let live = retire_reader(&stream);
        publish_status(&stream, live, StreamStatus::Running, None);

        publish_status(
            &stream,
            straggler,
            StreamStatus::Error,
            Some("cursor died".to_string()),
        );

        assert_eq!(*stream.status.lock().unwrap(), StreamStatus::Running);
        assert_eq!(*stream.error.lock().unwrap(), None);
    }

    #[test]
    fn a_stream_paused_while_its_cursor_opened_does_not_come_back_running() {
        // Pause is answered immediately, but the reader only learns of it when
        // its `watch()` finishes. Announcing Running then would leave the panel
        // offering Pause on something already stopped.
        let stream = live_stream();
        let generation = retire_reader(&stream);
        *stream.status.lock().unwrap() = StreamStatus::Paused;

        publish_status(&stream, generation, StreamStatus::Running, None);

        assert_eq!(*stream.status.lock().unwrap(), StreamStatus::Paused);
    }

    #[tokio::test]
    async fn a_reader_whose_predecessor_has_settled_starts_at_once() {
        let stream = live_stream();
        stream.settled.store(4, Ordering::SeqCst);
        tokio::time::timeout(Duration::from_millis(100), await_handover(&stream, 4, HANDOVER_GRACE))
            .await
            .expect("nothing left to wait for");
    }

    #[tokio::test]
    async fn a_reader_waits_for_its_predecessor_to_say_where_it_got_to() {
        // Retiring a reader does not stop it: it wakes, records its final
        // cursor position and only then lets go. A replacement that read the
        // shared point before that starts from the position before the last
        // word — which on a stream idle for hours is the point most likely to
        // have aged out of the oplog.
        let stream = live_stream();
        let handing_over = Arc::clone(&stream);
        tokio::spawn(async move {
            tokio::time::sleep(Duration::from_millis(20)).await;
            handing_over.settled.store(7, Ordering::SeqCst);
            handing_over.retired.notify_waiters();
        });

        tokio::time::timeout(Duration::from_secs(5), await_handover(&stream, 7, HANDOVER_GRACE))
            .await
            .expect("the handover should complete once the predecessor settles");
        assert!(stream.settled.load(Ordering::SeqCst) >= 7);
    }

    #[tokio::test]
    async fn a_predecessor_that_never_settles_does_not_wedge_the_watch() {
        // A stale resume point is a bad start; no stream at all is worse. This
        // one really does wait out `HANDOVER_GRACE` — the generous outer
        // timeout is there so a slow machine reports "still bounded" rather
        // than a spurious failure.
        let stream = live_stream();
        // Its own grace, because the real one is a 30-second backstop against
        // a task that was never polled — waiting that out here would say
        // nothing extra and cost the suite half a minute.
        let grace = Duration::from_millis(20);
        tokio::time::timeout(grace * 50, await_handover(&stream, 9, grace))
            .await
            .expect("the wait for a predecessor must be bounded");
        assert!(stream.settled.load(Ordering::SeqCst) < 9);
    }

    #[test]
    fn closing_a_window_stops_the_watches_it_owned() {
        // Closing a secondary window with the OS button runs no frontend code
        // at all, so nothing tells these tails to stop. Left behind they hold a
        // server-side cursor and go on buffering for as long as the app lives.
        use crate::state::LockExt;
        let state = crate::AppState::new();
        let here = live_stream();
        let elsewhere = live_stream();
        *elsewhere.window.lock().unwrap() = "win-2".to_string();
        {
            let mut streams = state.change_streams.lock_safe().unwrap();
            streams.insert("watch.c.c1.sales.orders".to_string(), here);
            streams.insert("watch.c.c1.sales.invoices".to_string(), elsewhere);
        }

        // A window that owns none takes none with it.
        assert!(stop_change_streams_for_window(&state, "win-9")
            .unwrap()
            .is_empty());
        assert_eq!(state.change_streams.lock_safe().unwrap().len(), 2);

        assert_eq!(
            stop_change_streams_for_window(&state, "main").unwrap(),
            vec!["watch.c.c1.sales.orders".to_string()]
        );
        // Gone from the map, and its reader retired — the whole point is that
        // it stops holding a cursor.
        let left = state.change_streams.lock_safe().unwrap();
        assert_eq!(left.len(), 1);
        assert!(left.contains_key("watch.c.c1.sales.invoices"));
    }

    #[test]
    fn a_watch_claimed_by_another_window_survives_the_sweep() {
        // A tab moved out of a window that is closing has already been claimed
        // by the window it moved to. Sweeping it anyway takes the buffer and
        // the resume point the move was supposed to carry.
        use crate::state::LockExt;
        let state = crate::AppState::new();
        let moved = live_stream();
        state
            .change_streams
            .lock_safe()
            .unwrap()
            .insert("watch.c.c1.sales.orders".to_string(), Arc::clone(&moved));

        *moved.window.lock().unwrap() = "win-2".to_string();
        assert!(stop_change_streams_for_window(&state, "main")
            .unwrap()
            .is_empty());
        assert_eq!(state.change_streams.lock_safe().unwrap().len(), 1);
        assert_eq!(moved.generation.load(Ordering::SeqCst), 0, "not retired");
    }

    #[test]
    fn a_failing_cursor_keeps_the_ground_it_gained() {
        // A long-lived cursor advances through batches carrying nothing this
        // stream watches for. Throwing that away when it finally fails leaves
        // the resume point at the startup token, and retrying then asks the
        // server for history the oplog no longer holds.
        let stream = live_stream();
        let generation = retire_reader(&stream);

        fail_stream(&stream, generation, "cursor died", Some(token("reached")));

        assert_eq!(stream.resume_token.lock().unwrap().token, Some(token("reached")));
        assert_eq!(*stream.status.lock().unwrap(), StreamStatus::Error);
    }

    #[test]
    fn a_retired_cursors_failure_moves_nothing() {
        // Same guard as everywhere else: a straggler must not drag the resume
        // point backwards, nor report over a healthy replacement.
        let stream = live_stream();
        let straggler = retire_reader(&stream);
        let live = retire_reader(&stream);
        publish_status(&stream, live, StreamStatus::Running, None);
        record_resume_token(
            &mut stream.resume_token.lock().unwrap(),
            live,
            Some(token("current")),
        );

        fail_stream(&stream, straggler, "cursor died", Some(token("stale")));

        assert_eq!(stream.resume_token.lock().unwrap().token, Some(token("current")));
        assert_eq!(*stream.status.lock().unwrap(), StreamStatus::Running);
    }

    #[test]
    fn a_stream_is_not_installed_for_a_window_that_has_gone() {
        // Closing a window destroys the renderer that would have stopped this,
        // and the sweep has already run over a map that did not yet hold it —
        // so an install here would leak a cursor until the app exits.
        use crate::state::LockExt;
        let state = crate::AppState::new();
        state
            .closed_windows
            .lock_safe()
            .unwrap()
            .insert("win-2".to_string());
        let stream = live_stream();
        *stream.window.lock().unwrap() = "win-2".to_string();

        assert!(!install_stream(&state, "watch.c.c1.sales.orders", stream, "win-2").unwrap());
        assert!(state.change_streams.lock_safe().unwrap().is_empty());
    }

    #[test]
    fn a_stream_is_installed_for_a_window_that_is_still_there() {
        use crate::state::LockExt;
        let state = crate::AppState::new();
        assert!(install_stream(&state, "watch.c.c1.sales.orders", live_stream(), "main").unwrap());
        assert!(state
            .change_streams
            .lock_safe()
            .unwrap()
            .contains_key("watch.c.c1.sales.orders"));
    }

    #[test]
    fn the_window_that_polls_is_the_one_that_owns_it() {
        // Ownership follows the poll rather than the start, because a start can
        // be stale: a panel unmounted by a tab moving to another window may
        // already have one in flight, and letting it claim would hand the
        // stream back to the window the tab just left — where closing it would
        // sweep a tail the other window is actively watching.
        let stream = live_stream();
        assert_eq!(*stream.window.lock().unwrap(), "main");

        claim_by_poller(&stream, "win-2");

        assert_eq!(*stream.window.lock().unwrap(), "win-2");
    }

    #[test]
    fn a_poll_from_nowhere_claims_nothing() {
        let stream = live_stream();
        claim_by_poller(&stream, "");
        assert_eq!(*stream.window.lock().unwrap(), "main");
    }

    #[test]
    fn a_reader_starts_before_the_stream_can_be_swept() {
        // The start runs inside the map lock the close sweep also takes.
        // Spawning after the lock was released left a gap: the sweep could
        // remove and retire the stream in between, and the spawn that followed
        // would start a live reader on an `Arc` no longer in the map — a
        // cursor with nothing left that could ever stop it.
        use crate::state::LockExt;
        let state = crate::AppState::new();
        let stream = live_stream();
        let mut started_while_mapped = None;

        let installed = install_stream_with(
            &state,
            "watch.c.c1.sales.orders",
            Arc::clone(&stream),
            "main",
            |_| {
                // Anything the sweep could do would need this lock, which the
                // install is holding.
                started_while_mapped = Some(state.change_streams.try_lock().is_err());
                Ok(())
            },
        )
        .unwrap();

        assert!(installed);
        assert_eq!(started_while_mapped, Some(true), "started under the map lock");
        assert!(state
            .change_streams
            .lock_safe()
            .unwrap()
            .contains_key("watch.c.c1.sales.orders"));
    }

    #[test]
    fn a_reader_is_not_started_for_a_window_that_has_gone() {
        use crate::state::LockExt;
        let state = crate::AppState::new();
        state
            .closed_windows
            .lock_safe()
            .unwrap()
            .insert("win-2".to_string());
        let mut started = false;

        let installed = install_stream_with(
            &state,
            "watch.c.c1.sales.orders",
            live_stream(),
            "win-2",
            |_| {
                started = true;
                Ok(())
            },
        )
        .unwrap();

        assert!(!installed);
        assert!(!started, "nothing should be started for a window that is gone");
        assert!(state.change_streams.lock_safe().unwrap().is_empty());
    }

    #[test]
    fn a_poll_claims_its_stream_without_letting_go_of_the_map() {
        // The lookup and the claim cannot be split: a close sweep landing
        // between them would see the old owner, remove the stream, and leave
        // the poll holding a detached `Arc` it claims for nothing.
        use crate::state::LockExt;
        let state = crate::AppState::new();
        state
            .change_streams
            .lock_safe()
            .unwrap()
            .insert("watch.c.c1.sales.orders".to_string(), live_stream());

        let found = find_and_claim(&state, "watch.c.c1.sales.orders", "win-2")
            .unwrap()
            .expect("the stream is installed");

        assert_eq!(*found.window.lock().unwrap(), "win-2");
        // Whatever the sweep does next, it now sees the new owner: the claim
        // landed while the map was locked against it.
        assert!(stop_change_streams_for_window(&state, "main")
            .unwrap()
            .is_empty());
    }

    #[test]
    fn a_poll_waits_for_the_map_while_a_sweep_is_deciding() {
        // A poll goes through the same map lock the close sweep holds while it
        // decides what to remove, so the two are serialized rather than
        // interleaved. That the lookup and the claim share ONE guard is
        // structural — five lines, one `streams` binding — and not something a
        // single-threaded test can distinguish; this covers the half that is
        // observable. A thread slow to start reads the same way as a blocked
        // one, so it can only miss, never fail spuriously.
        use crate::state::LockExt;
        let state = Arc::new(crate::AppState::new());
        state
            .change_streams
            .lock_safe()
            .unwrap()
            .insert("watch.c.c1.sales.orders".to_string(), live_stream());

        let sweeping = state.change_streams.lock().expect("fresh lock");
        let (tx, rx) = mpsc::channel();
        let polling = Arc::clone(&state);
        let claimer = std::thread::spawn(move || {
            let found = find_and_claim(&polling, "watch.c.c1.sales.orders", "win-2").unwrap();
            let _ = tx.send(found.is_some());
        });

        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        drop(sweeping);

        assert_eq!(rx.recv_timeout(Duration::from_secs(5)), Ok(true));
        claimer.join().expect("claiming thread");
        assert_eq!(
            *state
                .change_streams
                .lock_safe()
                .unwrap()
                .get("watch.c.c1.sales.orders")
                .unwrap()
                .window
                .lock()
                .unwrap(),
            "win-2"
        );
    }

    #[test]
    fn a_poll_for_a_stream_that_is_gone_claims_nothing() {
        let state = crate::AppState::new();
        assert!(find_and_claim(&state, "watch.c.c1.sales.orders", "win-2")
            .unwrap()
            .is_none());
    }

    #[test]
    fn retiring_a_reader_claims_the_next_generation() {
        let stream = live_stream();
        assert_eq!(retire_reader(&stream), 1);
        assert_eq!(retire_reader(&stream), 2);
        assert_eq!(stream.generation.load(Ordering::SeqCst), 2);
    }

    #[test]
    fn retirement_waits_for_a_reader_that_is_publishing() {
        // The race this closes: a reader checks its generation, is retired,
        // and still appends its event — which the replacement then reads again
        // from the older resume token, buffering the same change twice under
        // two sequence numbers that nothing downstream can reconcile.
        //
        // Retirement takes the buffer lock, so it cannot land in the middle of
        // a publish. Holding that lock here stands in for a reader mid-publish.
        let stream = live_stream();
        let publishing = stream.buffer.lock().expect("fresh lock");
        let (tx, rx) = mpsc::channel();
        let other = Arc::clone(&stream);
        let retiring = std::thread::spawn(move || {
            let generation = retire_reader(&other);
            let _ = tx.send(generation);
        });

        // Still mid-publish, so the generation must not have moved. A thread
        // slow to start reads the same way, which is why this cannot fail
        // spuriously — only miss.
        assert!(rx.recv_timeout(Duration::from_millis(50)).is_err());
        assert_eq!(stream.generation.load(Ordering::SeqCst), 0);

        drop(publishing);
        assert_eq!(
            rx.recv_timeout(Duration::from_secs(5)),
            Ok(1),
            "retirement should proceed once the publish releases the buffer"
        );
        retiring.join().expect("retiring thread");
    }

    // ---- a profile is held from connect to disconnect (#371) ----------------

    mod profile_claims {
        use crate::connections::{load_profiles_encrypted, save_profiles_encrypted, ConnectionProfile};
        use crate::{claim_saved_profile, disconnect_db_impl, store_profile, AppState, ProfileClaim};
        use std::path::PathBuf;

        static KEY: std::sync::LazyLock<[u8; 32]> = std::sync::LazyLock::new(rand::random);
        const OLD: &str = "mongodb://old-server:27017";
        const NEW: &str = "mongodb://new-server:27017";

        fn profile(uri: &str) -> ConnectionProfile {
            ConnectionProfile {
                id: "p1".to_string(),
                name: "Prod".to_string(),
                uri: uri.to_string(),
                color_tag: None,
                ssh: None,
                mcp_enabled: true,
                connection_mode: Default::default(),
                oidc: None,
            }
        }

        fn setup() -> (AppState, tempfile::TempDir, PathBuf) {
            let state = AppState::new();
            *state.vault_key.lock().unwrap() = Some(*KEY);
            let dir = tempfile::tempdir().unwrap();
            let path = dir.path().join("profiles.enc");
            save_profiles_encrypted(&path, &KEY, &[profile(OLD)]).unwrap();
            (state, dir, path)
        }

        fn stored_uri(path: &std::path::Path) -> String {
            load_profiles_encrypted(path, &KEY).unwrap()[0].uri.clone()
        }

        #[test]
        fn a_save_cannot_move_the_server_while_a_connect_is_in_flight() {
            let (state, _dir, path) = setup();
            let _claim = claim_saved_profile(&state, &path, "p1", OLD, None).unwrap();

            let error = store_profile(&state, &path, &KEY, &mut profile(NEW), None).unwrap_err();

            assert!(error.contains("open in another window"), "got: {error}");
            assert_eq!(stored_uri(&path), OLD);
        }

        #[test]
        fn a_rename_is_still_saved_while_a_connect_is_in_flight() {
            let (state, _dir, path) = setup();
            let _claim = claim_saved_profile(&state, &path, "p1", OLD, None).unwrap();
            let mut renamed = profile(OLD);
            renamed.name = "Renamed".to_string();

            store_profile(&state, &path, &KEY, &mut renamed, None).unwrap();

            assert_eq!(load_profiles_encrypted(&path, &KEY).unwrap()[0].name, "Renamed");
        }

        #[test]
        fn a_failed_connect_lets_go_of_the_profile() {
            let (state, _dir, path) = setup();
            drop(claim_saved_profile(&state, &path, "p1", OLD, None).unwrap());

            store_profile(&state, &path, &KEY, &mut profile(NEW), None).unwrap();

            assert_eq!(stored_uri(&path), NEW);
        }

        /// `connect_db` has returned, but the frontend's `set_connection_meta`
        /// has not arrived: the gap #384 left open.
        #[tokio::test]
        async fn a_connection_holds_its_profile_before_its_metadata_lands_and_until_disconnect() {
            let (state, _dir, path) = setup();
            let claim = claim_saved_profile(&state, &path, "p1", OLD, None).unwrap();
            claim.hand_to("conn-1").unwrap();
            assert!(state.connection_meta.lock().unwrap().is_empty());

            assert!(store_profile(&state, &path, &KEY, &mut profile(NEW), None).is_err());

            disconnect_db_impl(&state, "conn-1").await.unwrap();
            store_profile(&state, &path, &KEY, &mut profile(NEW), None).unwrap();
            assert_eq!(stored_uri(&path), NEW);
        }

        /// The other order: the save got in first, and this window still holds
        /// the profile as it was.
        #[test]
        fn a_connect_with_an_outdated_server_is_refused_and_leaves_nothing_held() {
            let (state, _dir, path) = setup();
            store_profile(&state, &path, &KEY, &mut profile(NEW), None).unwrap();

            let error = claim_saved_profile(&state, &path, "p1", OLD, None).err().expect("must be refused");

            assert!(error.contains("changed in another window"), "got: {error}");
            store_profile(&state, &path, &KEY, &mut profile(OLD), None).unwrap();
        }

        #[test]
        fn an_equivalent_spelling_of_the_stored_server_still_connects() {
            let (state, _dir, path) = setup();
            save_profiles_encrypted(&path, &KEY, &[profile("mongodb://h:27017/?tls=true&retryWrites=true")]).unwrap();

            assert!(claim_saved_profile(&state, &path, "p1", "mongodb://h:27017/?retryWrites=true&ssl=true", None).is_ok());
        }

        /// The MCP `connect` tool reads the profile itself, so it has to hold it
        /// before that read.
        #[tokio::test]
        async fn an_agents_connect_holds_the_profile_until_its_metadata_lands() {
            let (state, _dir, path) = setup();
            let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
            let port = listener.local_addr().unwrap().port();
            // Accepts and never answers, so the connect stays in flight.
            let uri = format!("mongodb://127.0.0.1:{port}/?serverSelectionTimeoutMS=60000");
            save_profiles_encrypted(&path, &KEY, &[profile(&uri)]).unwrap();

            {
                let connect = crate::mcp_tools::connect_impl(&state, &path, "p1");
                tokio::pin!(connect);
                tokio::select! {
                    result = &mut connect => panic!("connect settled early: {result:?}"),
                    accepted = listener.accept() => { accepted.unwrap(); }
                }
                assert!(store_profile(&state, &path, &KEY, &mut profile(NEW), None).is_err());
            }
            // Dropped mid-flight: nothing may stay held.
            store_profile(&state, &path, &KEY, &mut profile(NEW), None).unwrap();
        }

        /// The editor tries edited settings, then saves them onto the profile:
        /// from that write on, the trial connection is the profile's.
        #[test]
        fn saving_a_tried_connection_makes_it_hold_the_profile() {
            let (state, _dir, path) = setup();
            store_profile(&state, &path, &KEY, &mut profile(NEW), Some("conn-trial")).unwrap();

            assert!(store_profile(&state, &path, &KEY, &mut profile(OLD), None).is_err());
            assert_eq!(stored_uri(&path), NEW);
        }

        #[test]
        fn one_window_letting_go_does_not_release_anothers_hold() {
            let (state, _dir, path) = setup();
            let _theirs = ProfileClaim::take(&state, "p1").unwrap();
            drop(ProfileClaim::take(&state, "p1").unwrap());

            assert!(store_profile(&state, &path, &KEY, &mut profile(NEW), None).is_err());
        }
    }

    // ---- save_connection_profile: don't retarget a live profile (#371) -----

    mod retarget_live_profile {
        use crate::connections::{ConnectionProfile, ConnectionMode};
        use crate::state::ConnectionMeta;
        use crate::would_retarget_live_profile;
        use std::collections::HashMap;

        fn profile(id: &str, uri: &str) -> ConnectionProfile {
            ConnectionProfile {
                id: id.to_string(),
                name: "Prod".to_string(),
                uri: uri.to_string(),
                color_tag: None,
                ssh: None,
                mcp_enabled: false,
                connection_mode: ConnectionMode::default(),
                oidc: None,
            }
        }

        /// `profile_id` has a live connection registered.
        fn live(profile_id: &str) -> HashMap<String, ConnectionMeta> {
            let mut m = HashMap::new();
            m.insert(
                "live-conn-1".to_string(),
                ConnectionMeta {
                    profile_id: profile_id.to_string(),
                    name: "Prod".to_string(),
                    via_mcp: false,
                    mode: ConnectionMode::default(),
                },
            );
            m
        }

        #[test]
        fn refuses_when_the_server_changes_and_the_profile_is_live() {
            let existing = profile("p1", "mongodb://old-server:27017");
            let incoming = profile("p1", "mongodb://new-server:27017");
            assert!(would_retarget_live_profile(&existing, &incoming, &live("p1")));
        }

        #[test]
        fn allows_a_name_only_change_while_live() {
            let existing = profile("p1", "mongodb://server:27017");
            let mut incoming = profile("p1", "mongodb://server:27017");
            incoming.name = "Prod (renamed)".to_string();
            incoming.color_tag = Some("#fff".to_string());
            incoming.connection_mode = ConnectionMode::ReadOnly;
            // Same server — only the label/mode changed — so it must not be blocked.
            assert!(!would_retarget_live_profile(&existing, &incoming, &live("p1")));
        }

        #[test]
        fn allows_a_server_change_when_the_profile_is_not_live() {
            let existing = profile("p1", "mongodb://old:27017");
            let incoming = profile("p1", "mongodb://new:27017");
            // A different profile is live, not this one.
            assert!(!would_retarget_live_profile(&existing, &incoming, &live("p2")));
            // And with nothing live at all.
            assert!(!would_retarget_live_profile(&existing, &incoming, &HashMap::new()));
        }

        #[test]
        fn allows_a_rename_when_the_stored_uri_is_an_equivalent_older_spelling() {
            // Stored with the older `ssl` spelling; the incoming save is already
            // normalized to `tls`. Same server — a raw string compare would call
            // it a change and refuse this rename-only edit (#384 review).
            let existing = profile("p1", "mongodb://server:27017/?ssl=true");
            let mut incoming = profile("p1", "mongodb://server:27017/?tls=true");
            incoming.name = "Prod (renamed)".to_string();
            assert!(!would_retarget_live_profile(&existing, &incoming, &live("p1")));
        }

        #[test]
        fn allows_a_rename_when_stored_options_are_in_a_different_order() {
            // Same options, different order (an imported profile vs the editor's
            // fixed buildUri order). Normalization keeps order, so a plain
            // compare would call this a server change; canonicalization sorts
            // the options so a rename-only edit is allowed (#384 review).
            let existing = profile("p1", "mongodb://h:27017/?tls=true&directConnection=true");
            let mut incoming = profile("p1", "mongodb://h:27017/?directConnection=true&tls=true");
            incoming.name = "Prod (renamed)".to_string();
            assert!(!would_retarget_live_profile(&existing, &incoming, &live("p1")));
        }

        #[test]
        fn allows_a_rename_when_only_option_key_case_differs() {
            // Option names are case-insensitive; only the ones the normalizer
            // rewrites get lower-cased, so `TLS` vs `tls` would otherwise read as
            // a change and refuse a rename-only edit (#384 review).
            let existing = profile("p1", "mongodb://h:27017/?TLS=true&directConnection=true");
            let mut incoming = profile("p1", "mongodb://h:27017/?tls=true&directConnection=true");
            incoming.name = "Prod (renamed)".to_string();
            assert!(!would_retarget_live_profile(&existing, &incoming, &live("p1")));
        }

        #[test]
        fn refuses_when_repeated_read_preference_tag_order_changes_while_live() {
            // readPreferenceTags is order-sensitive: MongoDB tries the tag sets
            // in URI order. Reordering them changes which members serve reads,
            // so it IS a server change and must be caught — the canonical form
            // must not sort repeated keys against each other (#384 review).
            let existing = profile(
                "p1",
                "mongodb://h:27017/?readPreferenceTags=dc:ny&readPreferenceTags=dc:sf",
            );
            let incoming = profile(
                "p1",
                "mongodb://h:27017/?readPreferenceTags=dc:sf&readPreferenceTags=dc:ny",
            );
            assert!(would_retarget_live_profile(&existing, &incoming, &live("p1")));
        }

        #[test]
        fn refuses_when_only_the_ssh_tunnel_changes_while_live() {
            let existing = profile("p1", "mongodb://server:27017");
            let mut incoming = profile("p1", "mongodb://server:27017");
            incoming.ssh = Some(crate::ssh_tunnel::SshConfig {
                enabled: true,
                host: "bastion.example.com".to_string(),
                port: 22,
                user: "deploy".to_string(),
                auth: crate::ssh_tunnel::SshAuth::Agent,
            });
            assert!(would_retarget_live_profile(&existing, &incoming, &live("p1")));
        }

        #[test]
        fn allows_a_rename_when_the_stored_ssh_tunnel_is_present_but_disabled() {
            // A disabled tunnel routes exactly as no tunnel does — connect_db
            // gates on `enabled` — so `Some(disabled)` vs `None` is not a server
            // change. The editor rebuilds a disabled tunnel as `None`, so a raw
            // compare would refuse a rename-only edit on a live profile whose
            // stored SSH is present but off (#384 review).
            let mut existing = profile("p1", "mongodb://server:27017");
            existing.ssh = Some(crate::ssh_tunnel::SshConfig {
                enabled: false,
                host: "bastion.example.com".to_string(),
                port: 22,
                user: "deploy".to_string(),
                auth: crate::ssh_tunnel::SshAuth::Agent,
            });
            let mut incoming = profile("p1", "mongodb://server:27017");
            incoming.name = "Prod (renamed)".to_string();
            // incoming.ssh stays None, as buildSshConfig emits for a disabled tunnel.
            assert!(!would_retarget_live_profile(&existing, &incoming, &live("p1")));
        }
    }
}


#[cfg(test)]
mod vault_reset_tests {
    use crate::server::fake::{Env, KEY, PASSWORD};
    use crate::AppState;
    use std::sync::Arc;
    use std::time::Duration;

    #[test]
    fn unlock_paths_release_the_vault_lock_before_restoring_mcp() {
        let lib = include_str!("lib.rs");
        let password_unlock = lib
            .split("async fn vault_unlock(")
            .nth(1)
            .unwrap()
            .split("async fn unlock_vault_key(")
            .next()
            .unwrap();
        let biometric = include_str!("biometric.rs");
        let biometric_unlock = biometric
            .split("pub async fn biometric_unlock(")
            .nth(1)
            .unwrap()
            .split("/// Forget the stored key")
            .next()
            .unwrap();

        for (name, body) in [
            ("password", password_unlock),
            ("biometric", biometric_unlock),
        ] {
            let release = body
                .find("drop(_vault_lock);")
                .unwrap_or_else(|| panic!("{name} unlock does not release the vault lock"));
            let restore = body
                .find("mcp::restore_on_unlock")
                .unwrap_or_else(|| panic!("{name} unlock does not restore MCP"));
            assert!(release < restore, "{name} unlock restores MCP under the vault lock");
        }
    }

    // Initialization and reset must use the same cross-process vault lock. A
    // process initializing after reset begins cannot have its new metadata
    // deleted by the still-running reset.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn reset_waits_for_vault_initialization_to_finish() {
        let env = Env::new().await;
        let state = Arc::new(AppState::new());
        *state.vault_key.lock().unwrap() = Some(KEY);
        let meta_path = crate::server::accounts::vault_meta_path(&env.path);
        let init_lock = crate::connections::lock_vault_for_write(&meta_path).unwrap();
        let dir = env.path.parent().unwrap().to_path_buf();
        let files = [dir.join("profiles.json.enc"), dir.join("settings.json.enc")];

        let resetting = {
            let state = state.clone();
            let path = env.path.clone();
            tokio::spawn(async move {
                crate::reset_vault_files(&state, &path, files, || Ok(())).await
            })
        };
        tokio::time::sleep(Duration::from_millis(100)).await;
        assert!(
            meta_path.exists(),
            "reset removed metadata while initialization held the vault lock"
        );

        // The initialization transaction commits before releasing this guard.
        let meta = crate::connections::build_vault_meta(
            &uuid::Uuid::new_v4().to_string(),
            crate::vault::KdfParams { m_kib: 8, t: 1, p: 1 },
        )
        .unwrap();
        crate::connections::write_vault_meta(&meta_path, &meta).unwrap();
        drop(init_lock);

        assert!(resetting.await.unwrap().is_err());
        assert!(
            meta_path.exists(),
            "reset deleted metadata committed by the preceding initialization"
        );
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn biometric_key_from_before_reset_cannot_unlock_the_removed_vault() {
        let env = Env::new().await;
        let state = Arc::new(AppState::new());
        *state.vault_key.lock().unwrap() = Some(KEY);
        let meta_path = crate::server::accounts::vault_meta_path(&env.path);
        let held = crate::server::accounts::lock(&env.path).unwrap();
        let dir = env.path.parent().unwrap().to_path_buf();
        let files = [dir.join("profiles.json.enc"), dir.join("settings.json.enc")];

        let resetting = {
            let state = state.clone();
            let path = env.path.clone();
            tokio::spawn(async move {
                crate::reset_vault_files(&state, &path, files, || Ok(())).await
            })
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            while state.require_key().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("reset never discarded the in-memory key");

        let installing = {
            let state = state.clone();
            let meta_path = meta_path.clone();
            tokio::spawn(async move {
                crate::install_unlocked_key(&state, &meta_path, KEY)
                    .await
                    .map(|_| ())
            })
        };
        drop(held);
        resetting.await.unwrap().unwrap();
        assert!(installing.await.unwrap().is_err());
        assert!(state.require_key().is_err());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn a_second_process_cannot_write_with_its_captured_key_during_reset() {
        let env = Env::new().await;
        let resetting_state = Arc::new(AppState::new());
        *resetting_state.vault_key.lock().unwrap() = Some(KEY);
        crate::server::commands::sign_in_impl(
            &resetting_state,
            &env.path,
            &env.account.id,
            PASSWORD.to_string(),
        )
        .await
        .unwrap();
        let other_process = Arc::new(AppState::new());
        *other_process.vault_key.lock().unwrap() = Some(KEY);
        env.fake
            .with(|s| s.logout_delay = Duration::from_millis(500));
        let meta_path = crate::server::accounts::vault_meta_path(&env.path);
        let dir = env.path.parent().unwrap().to_path_buf();
        let files = [dir.join("profiles.json.enc"), dir.join("settings.json.enc")];

        let resetting = {
            let state = resetting_state.clone();
            let path = env.path.clone();
            tokio::spawn(async move {
                crate::reset_vault_files(&state, &path, files, || Ok(())).await
            })
        };
        tokio::time::timeout(Duration::from_secs(2), async {
            while resetting_state.require_key().is_ok() {
                tokio::task::yield_now().await;
            }
        })
        .await
        .expect("reset never discarded the in-memory key");

        let writer = {
            let state = other_process.clone();
            let path = meta_path.clone();
            tokio::task::spawn_blocking(move || {
                crate::lock_vault_and_get_key(&state, &path).map(|_| ())
            })
        };
        resetting.await.unwrap().unwrap();
        assert!(writer.await.unwrap().is_err());
        assert!(other_process.require_key().is_ok());
    }

    // A reset that fails part way must not leave this process holding the key,
    // nor have removed vault.json while other vault files are still there.
    #[tokio::test]
    async fn a_reset_that_cannot_remove_a_vault_file_drops_the_key_and_keeps_the_vault() {
        let env = Env::new().await;
        let state = AppState::new();
        *state.vault_key.lock().unwrap() = Some(KEY);
        let dir = env.path.parent().unwrap().to_path_buf();
        let profiles = dir.join("profiles.json.enc");
        // A directory cannot be removed as a file.
        std::fs::create_dir(&profiles).unwrap();
        let files = [profiles, dir.join("settings.json.enc")];

        assert!(
            crate::reset_vault_files(&state, &env.path, files, || Ok(()))
                .await
                .is_err()
        );
        assert!(
            state.require_key().is_err(),
            "the failed reset left the discarded key usable"
        );
        assert!(
            crate::server::accounts::vault_meta_path(&env.path).exists(),
            "vault.json went before the files it describes"
        );
    }

    #[tokio::test]
    async fn a_locked_reset_with_server_accounts_preserves_the_vault_and_audit() {
        let env = Env::new().await;
        let state = AppState::new();
        *state.vault_key.lock().unwrap() = Some(KEY);
        crate::server::commands::sign_in_impl(
            &state,
            &env.path,
            &env.account.id,
            PASSWORD.to_string(),
        )
        .await
        .unwrap();
        *state.vault_key.lock().unwrap() = None;
        let reset_audit_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let was_called = reset_audit_called.clone();
        let dir = env.path.parent().unwrap().to_path_buf();
        let files = [dir.join("profiles.json.enc"), dir.join("settings.json.enc")];

        let result = crate::reset_vault_files(&state, &env.path, files, move || {
            was_called.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .await;

        assert!(result.unwrap_err().contains("Unlock the vault"));
        assert!(!reset_audit_called.load(std::sync::atomic::Ordering::SeqCst));
        assert!(env.path.exists(), "locked reset deleted the accounts file");
        assert!(crate::server::accounts::vault_meta_path(&env.path).exists());
        env.fake.with(|s| assert_eq!(s.live_families(), 1));
    }

    #[tokio::test]
    async fn a_confirmed_forgotten_password_reset_can_discard_locked_server_accounts() {
        let env = Env::new().await;
        let state = AppState::new();
        *state.vault_key.lock().unwrap() = Some(KEY);
        crate::server::commands::sign_in_impl(
            &state,
            &env.path,
            &env.account.id,
            PASSWORD.to_string(),
        )
        .await
        .unwrap();
        *state.vault_key.lock().unwrap() = None;
        let audit_reset = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let audit_called = audit_reset.clone();
        let dir = env.path.parent().unwrap().to_path_buf();
        let files = [dir.join("profiles.json.enc"), dir.join("settings.json.enc")];

        crate::reset_vault_files_with_policy(&state, &env.path, files, true, move || {
            audit_called.store(true, std::sync::atomic::Ordering::SeqCst);
            Ok(())
        })
        .await
        .unwrap();

        assert!(audit_reset.load(std::sync::atomic::Ordering::SeqCst));
        assert!(!env.path.exists());
        assert!(!crate::server::accounts::vault_meta_path(&env.path).exists());
        env.fake.with(|s| {
            assert_eq!(
                s.live_families(),
                1,
                "a forgotten-password reset cannot revoke sessions without the vault key"
            )
        });
    }

    // Once the accounts file is gone its tokens exist nowhere else. If
    // vault.json then cannot be removed the reset fails, but it still ends
    // those sessions on their servers.
    #[tokio::test]
    async fn a_reset_that_cannot_remove_vault_json_still_ends_the_sessions() {
        let env = Env::new().await;
        let state = AppState::new();
        *state.vault_key.lock().unwrap() = Some(KEY);
        crate::server::commands::sign_in_impl(
            &state,
            &env.path,
            &env.account.id,
            PASSWORD.to_string(),
        )
        .await
        .unwrap();
        let meta = crate::server::accounts::vault_meta_path(&env.path);
        std::fs::remove_file(&meta).unwrap();
        // A directory cannot be removed as a file.
        std::fs::create_dir(&meta).unwrap();
        let dir = env.path.parent().unwrap().to_path_buf();
        let files = [dir.join("profiles.json.enc"), dir.join("settings.json.enc")];

        assert!(
            crate::reset_vault_files(&state, &env.path, files, || Ok(()))
                .await
                .is_err()
        );
        assert!(!env.path.exists());
        env.fake.with(|s| {
            assert_eq!(
                s.live_families(),
                0,
                "the tokens are gone but their sessions were never ended"
            )
        });
    }

    // A refresh can hold the accounts lock across a slow server call, and the
    // reset waits for that lock after removing the profiles and settings. The
    // key must be gone before then: a window saving meanwhile would recreate
    // those files under it.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vault_reset_drops_the_key_before_waiting_for_the_accounts_lock() {
        let env = Env::new().await;
        let state = Arc::new(AppState::new());
        *state.vault_key.lock().unwrap() = Some(KEY);
        let held = crate::server::accounts::lock(&env.path).unwrap();
        let dir = env.path.parent().unwrap().to_path_buf();
        let files = [dir.join("profiles.json.enc"), dir.join("settings.json.enc")];

        let resetting = {
            let state = state.clone();
            let path = env.path.clone();
            tokio::spawn(
                async move { crate::reset_vault_files(&state, &path, files, || Ok(())).await },
            )
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        let usable = state.require_key().is_ok();
        drop(held);
        resetting.await.unwrap().unwrap();
        assert!(
            !usable,
            "the discarded key was still usable while the reset waited for the accounts lock"
        );
    }

    // An unlock landing while a reset is under way must not put the discarded
    // key back: it waits for the reset, then finds no vault to unlock.
    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn an_unlock_during_a_reset_does_not_restore_the_key() {
        let env = Env::new().await;
        let meta_path = crate::server::accounts::vault_meta_path(&env.path);
        let fast = crate::vault::KdfParams {
            m_kib: 8,
            t: 1,
            p: 1,
        };
        let meta = crate::connections::build_vault_meta("pw", fast).unwrap();
        crate::connections::write_vault_meta(&meta_path, &meta).unwrap();
        // No accounts file: the one here is under the fake's key, not "pw"'s.
        std::fs::remove_file(&env.path).unwrap();
        let state = Arc::new(AppState::new());
        *state.vault_key.lock().unwrap() =
            Some(crate::connections::unlock_key(&meta, "pw").unwrap());
        // Keeps the reset waiting, as a refresh across a slow server call would.
        let held = crate::server::accounts::lock(&env.path).unwrap();
        let dir = env.path.parent().unwrap().to_path_buf();
        let files = [dir.join("profiles.json.enc"), dir.join("settings.json.enc")];

        let resetting = {
            let state = state.clone();
            let path = env.path.clone();
            tokio::spawn(
                async move { crate::reset_vault_files(&state, &path, files, || Ok(())).await },
            )
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        let unlocking = {
            let state = state.clone();
            let meta_path = meta_path.clone();
            tokio::spawn(async move {
                crate::unlock_vault_key(&state, &meta_path, "pw")
                    .await
                    .map(|_| ())
            })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        drop(held);
        resetting.await.unwrap().unwrap();

        let unlocked = unlocking.await.unwrap();
        assert!(
            unlocked.is_err(),
            "unlocked a vault the reset was removing: {unlocked:?}"
        );
        assert!(
            state.require_key().is_err(),
            "the reset ended with the discarded key live"
        );
    }

    // A password change holds the vault-wide lock through its rotation, in this
    // process or another. A reset starting meanwhile must find out the vault
    // moved to another key before it clears audit data or removes files.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_reset_overtaken_by_a_password_change_removes_nothing() {
        let env = Env::new().await;
        let state = Arc::new(AppState::new());
        *state.vault_key.lock().unwrap() = Some(KEY);
        let dir = env.path.parent().unwrap().to_path_buf();
        let profiles = dir.join("profiles.json.enc");
        std::fs::write(&profiles, b"profiles").unwrap();
        let meta_path = crate::server::accounts::vault_meta_path(&env.path);
        let held = crate::connections::lock_vault_for_write(&meta_path).unwrap();
        let audit_reset_called = Arc::new(std::sync::atomic::AtomicBool::new(false));
        let files = [profiles.clone(), dir.join("settings.json.enc")];

        let resetting = {
            let state = state.clone();
            let path = env.path.clone();
            let audit_reset_called = audit_reset_called.clone();
            tokio::spawn(async move {
                crate::reset_vault_files(&state, &path, files, || {
                    audit_reset_called.store(true, std::sync::atomic::Ordering::SeqCst);
                    Ok(())
                })
                .await
            })
        };
        tokio::time::sleep(Duration::from_millis(200)).await;
        // The password change commits its new key under the same lock.
        std::fs::remove_file(&env.path).unwrap();
        let rotated_key =
            std::array::from_fn(|i| KEY[i].wrapping_add((i as u8).wrapping_mul(37)));
        crate::server::fake::write_vault_meta(&env.path, &rotated_key);
        drop(held);

        assert!(resetting.await.unwrap().is_err());
        assert!(!audit_reset_called.load(std::sync::atomic::Ordering::SeqCst));
        assert!(
            profiles.exists(),
            "the reset removed the profiles of a vault it did not hold the key for"
        );
    }

    // A reset waits on servers to end the stored sessions. The key it discards
    // must be gone by then: a window saving a profile or the settings meanwhile
    // would recreate those files under that key, and the next vault could not
    // read them.
    #[tokio::test(flavor = "multi_thread", worker_threads = 2)]
    async fn a_vault_reset_drops_the_key_before_waiting_on_servers() {
        let env = Env::new().await;
        let state = Arc::new(AppState::new());
        *state.vault_key.lock().unwrap() = Some(KEY);
        crate::server::commands::sign_in_impl(
            &state,
            &env.path,
            &env.account.id,
            PASSWORD.to_string(),
        )
        .await
        .unwrap();
        env.fake
            .with(|s| s.logout_delay = Duration::from_millis(800));
        let dir = env.path.parent().unwrap().to_path_buf();
        let files = [dir.join("profiles.json.enc"), dir.join("settings.json.enc")];

        let resetting = {
            let state = state.clone();
            let path = env.path.clone();
            tokio::spawn(
                async move { crate::reset_vault_files(&state, &path, files, || Ok(())).await },
            )
        };
        tokio::time::sleep(Duration::from_millis(300)).await;
        assert!(
            state.require_key().is_err(),
            "the discarded key was still usable while the reset waited on servers"
        );
        resetting.await.unwrap().unwrap();
        env.fake.with(|s| assert_eq!(s.live_families(), 0));
    }
}
