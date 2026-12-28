//! The collation a query runs with, parsed from what the UI sends.

use crate::AppState;
use mongodb::bson::Document;
use mongodb::options::{Collation, CollationStrength};
use serde::Deserialize;

/// The driver's own type cannot be deserialized outside the driver.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
struct Options {
    locale: String,
    strength: Option<u32>,
    case_level: Option<bool>,
    case_first: Option<String>,
    numeric_ordering: Option<bool>,
    alternate: Option<String>,
    max_variable: Option<String>,
    normalization: Option<bool>,
    backwards: Option<bool>,
}

/// A blank string or `{}` is no collation. An unknown or mistyped option is
/// refused: dropping it would run a different comparison than the one asked for.
pub(crate) fn parse_collation(raw: Option<&str>) -> Result<Option<Collation>, String> {
    let raw = raw.unwrap_or_default().trim();
    if raw.is_empty() || raw == "{}" {
        return Ok(None);
    }
    let options: Options =
        serde_json::from_str(raw).map_err(|e| format!("Invalid collation: {e}"))?;
    if options.locale.is_empty() {
        return Err("Invalid collation: choose a locale".to_string());
    }
    Ok(Some(
        Collation::builder()
            .locale(options.locale)
            .strength(options.strength.map(CollationStrength::try_from).transpose().map_err(invalid)?)
            .case_level(options.case_level)
            .case_first(options.case_first.map(|v| v.parse()).transpose().map_err(invalid)?)
            .numeric_ordering(options.numeric_ordering)
            .alternate(options.alternate.map(|v| v.parse()).transpose().map_err(invalid)?)
            .max_variable(options.max_variable.map(|v| v.parse()).transpose().map_err(invalid)?)
            .normalization(options.normalization)
            .backwards(options.backwards)
            .build(),
    ))
}

fn invalid(e: mongodb::error::Error) -> String {
    format!("Invalid collation: {e}")
}

/// The collation for a call on connection `id`. A connection that cannot apply
/// one refuses it: the same call without it would match other documents.
pub(crate) fn collation_for(
    state: &AppState,
    id: &str,
    raw: Option<&str>,
) -> Result<Option<Collation>, String> {
    let collation = parse_collation(raw)?;
    if collation.is_some() {
        if state.server.remote(id)?.is_some() {
            return Err("Collation is not supported over MQLens Server yet".to_string());
        }
        if crate::connection_is_mock(state, id)? {
            return Err("Collation is not supported on mock connections".to_string());
        }
    }
    Ok(collation)
}

/// Puts an already checked collation into a command run as a plain document.
pub(crate) fn add_collation(command: &mut Document, raw: Option<&str>) -> Result<(), String> {
    if parse_collation(raw)?.is_some() {
        let value: serde_json::Value = serde_json::from_str(raw.unwrap_or_default())
            .map_err(|e| format!("Invalid collation: {e}"))?;
        let doc = mongodb::bson::to_document(&value).map_err(|e| format!("Invalid collation: {e}"))?;
        command.insert("collation", doc);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use mongodb::options::{CollationAlternate, CollationCaseFirst, CollationMaxVariable, CollationStrength};

    #[test]
    fn nothing_chosen_is_no_collation() {
        for raw in [None, Some(""), Some("  "), Some("{}")] {
            assert!(parse_collation(raw).unwrap().is_none(), "{raw:?}");
        }
    }

    #[test]
    fn every_option_reaches_the_driver() {
        let c = parse_collation(Some(
            r#"{"locale":"fr","strength":1,"caseLevel":true,"caseFirst":"upper","numericOrdering":true,
                "alternate":"shifted","maxVariable":"space","normalization":true,"backwards":true}"#,
        ))
        .unwrap()
        .unwrap();
        assert_eq!(c.locale, "fr");
        assert!(matches!(c.strength, Some(CollationStrength::Primary)));
        assert_eq!(c.case_level, Some(true));
        assert!(matches!(c.case_first, Some(CollationCaseFirst::Upper)));
        assert_eq!(c.numeric_ordering, Some(true));
        assert!(matches!(c.alternate, Some(CollationAlternate::Shifted)));
        assert!(matches!(c.max_variable, Some(CollationMaxVariable::Space)));
        assert_eq!(c.normalization, Some(true));
        assert_eq!(c.backwards, Some(true));
    }

    #[test]
    fn what_mongodb_would_not_take_is_refused() {
        for raw in [
            "nope",
            "[]",
            r#"{"strength":2}"#,
            r#"{"locale":""}"#,
            r#"{"locale":"en","strength":9}"#,
            r#"{"locale":"en","strength":"2"}"#,
            r#"{"locale":"en","caseFirst":"sideways"}"#,
            r#"{"locale":"en","caseLevel":"yes"}"#,
            r#"{"locale":"en","strenght":2}"#,
        ] {
            let err = parse_collation(Some(raw)).expect_err(raw);
            assert!(err.starts_with("Invalid collation"), "{raw}: {err}");
        }
    }

    #[tokio::test]
    async fn sample_data_refuses_a_collation_it_cannot_apply() {
        let state = crate::AppState::new();
        state.mocks.lock().unwrap().insert("m".to_string(), true);
        let c = Some(r#"{"locale":"en"}"#);
        let rows = crate::db::query::execute_mql_query_collated(
            &state, "m", "db", "c", "{}", "{}", "{}", 5, 0, c,
        )
        .await;
        assert_eq!(rows.unwrap_err(), "Collation is not supported on mock connections");
    }
}
