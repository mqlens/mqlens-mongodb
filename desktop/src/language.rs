//! What the app says, in the chosen language. The English text is the key:
//! `t("Connect")`, or `tf("Drop {name}?", &[("name", &name)])` with values.
//! A text without a translation stays English.

use std::collections::HashMap;
use std::sync::LazyLock;
#[cfg(not(test))]
use std::sync::RwLock;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Language {
    English,
    German,
    Chinese,
}

#[cfg(not(test))]
static SPOKEN: RwLock<Language> = RwLock::new(Language::English);

// Tests run at once, each in its own language. What one of them says away from
// its thread is English.
#[cfg(test)]
thread_local! {
    static SPOKEN: std::cell::Cell<Language> = const { std::cell::Cell::new(Language::English) };
}

fn spoken() -> Language {
    #[cfg(not(test))]
    return *SPOKEN.read().unwrap();
    #[cfg(test)]
    SPOKEN.get()
}

/// Uses the language that was chosen in today's app, or else the computer's.
pub fn follow(chosen: &str) {
    // Tests read English whatever the computer speaks.
    let computer: Vec<_> = match cfg!(test) {
        true => Vec::new(),
        false => sys_locale::get_locales().collect(),
    };
    let language = choose(chosen, &computer);
    #[cfg(not(test))]
    {
        *SPOKEN.write().unwrap() = language;
    }
    #[cfg(test)]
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
    let found = catalog(spoken()).and_then(|catalog| catalog.get(english));
    found.map_or(english, String::as_str)
}

/// A text that comes from elsewhere, such as the engine. One that is not in
/// `ELSEWHERE` stays as it is.
pub fn known(text: &str) -> String {
    let Some(catalog) = catalog(spoken()) else {
        return text.into();
    };
    if let Some(found) = catalog.get(text) {
        return found.clone();
    }
    let counted = |english: &&'static str| {
        let values = values_in(text, english)?;
        let all = values.iter().all(|(_, value)| known(value) != *value);
        all.then_some((*english, values))
    };
    let fits = |english: &&'static str| Some((*english, values_in(text, english)?));
    let joined = JOINED.iter().find_map(counted);
    let Some((english, values)) = joined.or_else(|| ELSEWHERE.iter().find_map(fits)) else {
        return text.into();
    };
    let values: Vec<_> = values
        .iter()
        .map(|(name, value)| (*name, known(value)))
        .collect();
    let values: Vec<_> = values
        .iter()
        .map(|(name, value)| (*name, value.as_str()))
        .collect();
    tf(english, &values)
}

/// The values that make `text` of `english`, which has places for some.
fn values_in<'a>(text: &'a str, english: &'static str) -> Option<Vec<(&'static str, &'a str)>> {
    let (start, places) = english.split_once('{')?;
    let mut rest = text.strip_prefix(start)?;
    let mut values = Vec::new();
    for place in places.split('{') {
        let (name, after) = place.split_once('}')?;
        let at = match after {
            "" => rest.len(),
            _ => rest.find(after)?,
        };
        values.push((name, &rest[..at]));
        rest = &rest[at + after.len()..];
    }
    rest.is_empty().then_some(values)
}

/// These fit only what can itself be translated: they join counts.
const JOINED: &[&str] = &["{first} and {last}", "{collections} with {documents}"];

/// What `known` can translate. The first that fits counts.
const ELSEWHERE: &[&str] = &[
    // How a connection is made, from the engine's summary.
    "Cluster, found through DNS",
    "Replica set",
    "Single server",
    "Sharded",
    "Certificate",
    "Password",
    "No sign-in",
    // The groups of a database, whose English names are in the tree's ids.
    "Collections",
    "Views",
    "GridFS buckets",
    "System",
    // How far measurements are apart, kept with MongoDB's names for it.
    "Seconds",
    "Minutes",
    "Hours",
    // What goes with a drop.
    "1 document",
    "{count} documents",
    "1 index",
    "{count} indexes",
    "1 collection",
    "{count} collections",
    // The properties of an index.
    "Default",
    "Unique",
    "Refuses new duplicates",
    "Sparse",
    "Hidden",
    "Partial",
    "Expires after {time}",
    "1 day",
    "1 day {hours} h",
    "{count} days {hours} h",
    "{count} days",
    "1 hour",
    "{count} hours",
    "1 minute",
    "{count} minutes",
    "1 second",
    "{count} seconds",
    // How an operation finds its documents, and how a member is.
    "Collection scan",
    "Index scan",
    "By _id",
    "Not reachable",
    // Counts of what a server holds, and what agents got.
    "1 connection",
    "{count} connections",
    "1 identity provider",
    "{count} identity providers",
    "1 event",
    "{count} events",
    "1 server",
    "{count} servers",
    "1 account",
    "{count} accounts",
    "1 operation",
    "{count} operations",
    "1 open connection",
    "{count} open connections",
    "1 database",
    "{count} databases",
    "1 field",
    "{count} fields",
    // The pages that manage a server, and its roles and states.
    "Overview",
    "Connections",
    "People",
    "Access",
    "Sign-in",
    "Audit log",
    "Servers",
    "License",
    "Settings",
    "Atlas",
    "Viewer",
    "Operator",
    "Admin",
    "Owner",
    "viewer",
    "operator",
    "admin",
    "owner",
    "Viewers",
    "Operators",
    "Active",
    "Inactive",
    "Ready",
    "Not ready",
    "Unreachable",
    "Leader",
    "Voter",
    "Stand-by",
    "Spare",
    "Trial",
    "Free",
    "Licensed",
    "In grace",
    "Lapsed",
    "Server",
    "Done",
    "Failed",
    "Always",
    "Shared directly",
    "Through their role",
    "Browse, query and export",
    "Also edit documents and files",
    "Also structure, users, the shell and this console",
    "Also owners, and the license",
    "Groups of admins",
    "Groups of operators",
    "Groups of viewers",
    // What needs a look on a server.
    "The server",
    "Someone unknown",
    "The license has a problem. {why}",
    "The server is read-only until it has a license: nobody can change data.",
    "More people are active than the license has seats for, so some cannot sign in.",
    "The license ended on {day}.",
    "The license ends on {day}.",
    "{name} is not taking new work.",
    "{name} does not answer.",
    "{name} is missing on the server. What needs it fails until it is installed there.",
    "{name} failed {count} times in the last day.",
    // Kinds of difference and change, and the columns of changes.
    "Differences",
    "Changed",
    "Insert",
    "Update",
    "Replace",
    "Delete",
    "Drop",
    "Rename",
    "Time",
    "Change",
    "Collection",
    "Document",
    "Written",
    // Choices in lists that hold more than a name.
    "Comma",
    "Semicolon",
    "Tab",
    "Bar",
    "Double",
    "Single",
    "Left",
    "Center",
    "Right",
    "JSON, a document on each line",
    "Text",
    "Number",
    "True or false",
    "Date",
    "Full name",
    "First name",
    "Last name",
    "Email",
    "Company name",
    "Words",
    "Pattern",
    "One of a list",
    "Whole number",
    "Decimal number",
    "Fixed value",
    "Object",
    "List",
];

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
    fn what_the_engine_says_is_translated_with_its_values() {
        assert_eq!(known("Expires after 3 days"), "Expires after 3 days");
        follow("de");
        assert_eq!(known("Unique"), "Eindeutig");
        assert_eq!(known("Expires after 3 days"), "Ablaufzeit: 3 Tage");
        assert_eq!(known("Expires after 1 hour"), "Ablaufzeit: 1 Stunde");
        assert_eq!(known("Collation fr"), "Collation fr");
        assert_eq!(known("2 documents and 1 index"), "2 Dokumente und 1 Index");
        assert_eq!(
            known("2 collections with 4 documents"),
            "2 Collections, 4 Dokumente"
        );
        assert_eq!(known("Something else"), "Something else");
        let error = "It stopped and cannot be reached";
        assert_eq!(known(error), error, "only counts are joined");
    }

    #[test]
    fn every_text_is_translated_with_its_values() {
        let mut english = BTreeSet::new();
        texts(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("src"),
            &mut english,
        );
        english.extend(JOINED.iter().chain(ELSEWHERE).map(|text| text.to_string()));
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
