//! Two documents beside each other, line by line.

use crate::highlight;
use gpui_kit::component::{
    ActiveTheme as _,
    diff::{DiffFile, DiffMode, DiffState},
};
use gpui_kit::prelude::*;
use gpui_kit::{App, Entity};
use similar::TextDiff;
use std::time::Duration;

/// How `before` became `after`. One of them is empty if there is only one
/// document. Takes its time with large texts, so not while drawing.
pub fn between(before: &str, after: &str) -> DiffFile {
    let whole = || DiffFile::unchanged("document", if after.is_empty() { before } else { after });
    if before == after {
        return whole();
    }
    // A comma after every field: that another one follows is no difference.
    let end = |text: &str| {
        let mut ended = String::new();
        for line in text.lines() {
            ended += line;
            if line.starts_with(' ') && !line.ends_with(['{', '[', ',']) {
                ended.push(',');
            }
            ended.push('\n');
        }
        ended
    };
    let (before, after) = (end(before), end(after));
    let lines = TextDiff::configure()
        // What is found by then is still right, only longer than it could be.
        .timeout(Duration::from_secs(1))
        .diff_lines(&before, &after);
    let patch = lines
        .unified_diff()
        // All of it.
        .context_radius(before.len() + after.len())
        .header("a/document", "b/document")
        .to_string();
    let file = DiffFile::parse(&patch)
        .ok()
        .and_then(|files| files.into_iter().next());
    file.unwrap_or_else(whole)
}

/// How many lines the longer side has that differ.
pub fn differing(file: &DiffFile) -> usize {
    file.additions().max(file.deletions())
}

// ponytail: keeps the colours of the theme it was made with until the next
// document is opened.
pub fn state(file: DiffFile, cx: &mut App) -> Entity<DiffState> {
    let theme = cx.theme().highlight_theme.clone();
    cx.new(|cx| {
        // Any language but plain text gets colours, and these are ours.
        DiffState::new([file.with_language("json")], cx)
            .with_min_collapsed_lines(10)
            .with_mode(DiffMode::Split)
            .with_syntax_highlighter(move |_, text| {
                highlight::styles(text, |name| theme.style(name))
            })
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_that_differ_are_counted() {
        let count = |before: &str, after: &str| {
            let file = between(before, after);
            (file.additions(), file.deletions())
        };
        assert_eq!(
            count("{\n  a: 1,\n  b: 2\n}", "{\n  a: 1,\n  b: 3\n}"),
            (1, 1)
        );
        assert_eq!(count("{\n  a: 1\n}", "{\n  a: 1\n}"), (0, 0));
        assert_eq!(count("", "{\n  a: 1\n}"), (3, 0));
        assert_eq!(count("{\n  a: 1\n}", ""), (0, 3));
        // The comma that a field has once another one follows is no difference.
        let more = "{\n  a: 1,\n  b: {\n    c: 2\n  }\n}";
        assert_eq!(count("{\n  a: 1\n}", more), (3, 0));
        // Text that looks like a patch is only text.
        assert_eq!(
            count("--- a\n+++ b\n@@ -1 +1 @@", "--- a\n+++ c\n@@ -1 +1 @@"),
            (1, 1)
        );
        let long = (0..500)
            .map(|n| format!("  f{n}: {n},\n"))
            .collect::<String>();
        assert_eq!(count(&long, &long.replace("f250: 250", "f250: 0")), (1, 1));
        assert_eq!(
            between(&long, &long.replace("f250", "g"))
                .source_lines()
                .count(),
            501
        );
    }
}
