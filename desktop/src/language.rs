//! What the app says, in the chosen language. The English text is the key:
//! `t("Connect")`, or `tf("Drop {name}?", &[("name", &name)])` with values.
//! A text without a translation stays English.

use std::cell::Cell;
use std::collections::HashMap;
use std::sync::LazyLock;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Language {
    English,
    German,
    Chinese,
}

thread_local! {
    // The interface has one thread, and so has each test. Say things there:
    // another thread always speaks English.
    static SPOKEN: Cell<Language> = const { Cell::new(Language::English) };
}

/// Uses the language that was chosen in today's app, or else the computer's.
pub fn follow(chosen: &str) {
    // Tests read English whatever the computer speaks.
    let computer: Vec<_> = match cfg!(test) {
        true => Vec::new(),
        false => sys_locale::get_locales().collect(),
    };
    let language = choose(chosen, &computer);
    SPOKEN.set(language);
    // The kit's own few words, for the whole process. It has no German.
    #[cfg(not(test))]
    gpui_kit::component::set_locale(match language {
        Language::Chinese => "zh-CN",
        _ => "en",
    });
}

fn choose(chosen: &str, computer: &[String]) -> Language {
    let known = |tag: &str| {
        let tag = tag.to_lowercase().replace('_', "-");
        let mut parts = tag.split('-');
        match parts.next()? {
            "en" => Some(Language::English),
            "de" => Some(Language::German),
            "zh" => {
                let parts: Vec<_> = parts.collect();
                let traditional = ["hant", "tw", "hk", "mo"];
                let is_simplified =
                    parts.contains(&"hans") || !parts.iter().any(|part| traditional.contains(part));
                is_simplified.then_some(Language::Chinese)
            }
            _ => None,
        }
    };
    known(chosen)
        .or_else(|| computer.iter().find_map(|tag| known(tag)))
        .unwrap_or(Language::English)
}

type Catalog = HashMap<String, String>;

fn catalog(language: Language) -> Option<&'static Catalog> {
    static GERMAN: LazyLock<Catalog> = LazyLock::new(|| read(include_str!("../locales/de.json")));
    static CHINESE: LazyLock<Catalog> =
        LazyLock::new(|| read(include_str!("../locales/zh-Hans.json")));
    match language {
        Language::English => None,
        Language::German => Some(&GERMAN),
        Language::Chinese => Some(&CHINESE),
    }
}

fn read(catalog: &str) -> Catalog {
    serde_json::from_str(catalog).expect("the bundled texts are valid")
}

pub fn t(english: &'static str) -> &'static str {
    let found = catalog(SPOKEN.get()).and_then(|catalog| catalog.get(english));
    found.map_or(english, String::as_str)
}

pub fn tf(english: &'static str, values: &[(&str, &str)]) -> String {
    let mut said = String::new();
    let mut rest = t(english);
    // Left to right, so that a value is never looked through for places.
    while let Some(at) = rest.find('{') {
        said.push_str(&rest[..at]);
        rest = &rest[at..];
        let value = values.iter().find_map(|(name, value)| {
            let after = rest[1..].strip_prefix(name)?.strip_prefix('}')?;
            Some((value, after))
        });
        match value {
            Some((value, after)) => {
                said.push_str(value);
                rest = after;
            }
            None => {
                said.push('{');
                rest = &rest[1..];
            }
        }
    }
    said + rest
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::{BTreeMap, BTreeSet};

    const CATALOGS: [(&str, &str); 2] = [
        ("de", include_str!("../locales/de.json")),
        ("zh-Hans", include_str!("../locales/zh-Hans.json")),
    ];

    #[test]
    fn the_choice_wins_over_the_computer() {
        let on = |chosen: &str, computer: &[&str]| {
            let computer: Vec<_> = computer.iter().map(|tag| tag.to_string()).collect();
            choose(chosen, &computer)
        };
        assert_eq!(on("en", &["de-DE"]), Language::English);
        assert_eq!(on("zh-Hans", &["de-DE"]), Language::Chinese);
        assert_eq!(on("system", &["de-AT"]), Language::German);
        // Unknown choices and languages are passed over.
        assert_eq!(on("xx", &["fr-FR", "de"]), Language::German);
        assert_eq!(on("system", &["en-US", "de"]), Language::English);
        assert_eq!(on("system", &["fr-FR"]), Language::English);
        // Only Simplified Chinese is there.
        for simplified in ["zh", "zh-CN", "zh-Hans-HK"] {
            assert_eq!(
                on("system", &[simplified]),
                Language::Chinese,
                "{simplified}"
            );
        }
        for traditional in ["zh-TW", "zh-HK", "zh-MO", "zh-Hant-CN"] {
            assert_eq!(
                on("system", &[traditional]),
                Language::English,
                "{traditional}"
            );
        }
    }

    #[test]
    fn values_are_put_in_as_they_are() {
        // A value that looks like a place for another one is only text.
        let values = [("one", "{two}"), ("two", "2")];
        assert_eq!(tf("{one} and {two}", &values), "{two} and 2");
        assert_eq!(tf("{ field: {one} }", &[("one", "1")]), "{ field: 1 }");
    }

    /// The places for values in a text, such as `{name}`.
    fn places(text: &str) -> BTreeSet<&str> {
        let parts = text.split('{').skip(1);
        let names = parts.filter_map(|part| Some(part.split_once('}')?.0));
        let is_name = |name: &&str| {
            !name.is_empty() && name.chars().all(|c| c.is_ascii_lowercase() || c == '_')
        };
        names.filter(is_name).collect()
    }

    /// The English texts in the sources, unescaped.
    fn texts(dir: &std::path::Path, found: &mut BTreeSet<String>) {
        for entry in std::fs::read_dir(dir).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                texts(&path, found);
                continue;
            }
            let name = path.file_name().unwrap().to_str().unwrap().to_string();
            if name == "language.rs" || name.ends_with("_tests.rs") {
                continue;
            }
            let source = std::fs::read_to_string(&path).unwrap();
            for call in ["t(", "tf("] {
                for (at, _) in source.match_indices(call) {
                    let before = source[..at].chars().next_back();
                    if before.is_some_and(|c| c.is_alphanumeric() || "_.".contains(c)) {
                        continue;
                    }
                    let Some(text) = source[at + call.len()..].trim_start().strip_prefix('"')
                    else {
                        panic!("{name}: the text has to be written out in {call}…)");
                    };
                    let mut english = String::new();
                    let mut rest = text.chars().peekable();
                    while let Some(c) = rest.next() {
                        match c {
                            '"' => break,
                            '\\' => match rest.next() {
                                Some('n') => english.push('\n'),
                                // A line that goes on below.
                                Some('\r' | '\n') => {
                                    while rest.next_if(|c| c.is_whitespace()).is_some() {}
                                }
                                Some(c) => english.push(c),
                                None => {}
                            },
                            c => english.push(c),
                        }
                    }
                    found.insert(english);
                }
            }
        }
    }

    #[test]
    fn every_text_is_translated_with_its_values() {
        let mut english = BTreeSet::new();
        texts(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut english,
        );
        assert!(english.len() > 5, "the texts are found: {english:?}");
        for (language, catalog) in CATALOGS {
            let catalog: BTreeMap<String, String> = serde_json::from_str(catalog).unwrap();
            let missing: Vec<_> = english
                .iter()
                .filter(|text| !catalog.contains_key(*text))
                .collect();
            assert!(missing.is_empty(), "{language} lacks {missing:#?}");
            let unused: Vec<_> = catalog
                .keys()
                .filter(|text| !english.contains(*text))
                .collect();
            assert!(
                unused.is_empty(),
                "{language} has texts nobody says: {unused:#?}"
            );
            for (text, translated) in &catalog {
                assert_eq!(places(text), places(translated), "{language}: {text}");
            }
        }
    }
}
