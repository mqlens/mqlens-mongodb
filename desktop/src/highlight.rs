//! Colours for documents written the way the shell writes them.

use gpui_kit::component::input::{
    EditorState, FoldRange, HighlightStyleResolver, InputEdit, InputHighlighter,
    InputHighlighterFactory, Rope, RopeExt as _,
};
use gpui_kit::{Context, HighlightStyle, SharedString, Window};
use std::ops::Range;
use std::rc::Rc;

/// What to give an editor that shows documents.
pub fn factory() -> InputHighlighterFactory {
    Rc::new(|_| Some(Box::<Shell>::default()))
}

/// No value goes over the end of a line, so each line is read when it is drawn
/// and there is nothing to keep up to date.
// ponytail: a comment over several lines is coloured as if it were not one.
#[derive(Default)]
struct Shell(Rope);

impl InputHighlighter for Shell {
    fn language(&self) -> SharedString {
        "mongodb".into()
    }

    fn update(
        &mut self,
        _: Option<InputEdit>,
        text: &Rope,
        _: bool,
        _: &mut Window,
        _: &mut Context<EditorState>,
    ) {
        self.0 = text.clone();
    }

    fn styles(
        &self,
        range: &Range<usize>,
        resolver: &dyn HighlightStyleResolver,
    ) -> Vec<(Range<usize>, HighlightStyle)> {
        let text = &self.0;
        let end = range.end.min(text.len());
        let mut styles = Vec::new();
        let mut at = range.start.min(end);
        let mut push = |upto: usize, style| {
            if upto > at {
                styles.push((at..upto, style));
                at = upto;
            }
        };
        let first = text.offset_to_point(range.start.min(end)).row;
        for line in first..text.lines_len() {
            let start = text.line_start_offset(line);
            if start >= end {
                break;
            }
            for (token, name) in tokens(&text.slice_line(line).to_string()) {
                push((start + token.start).min(end), HighlightStyle::default());
                push(
                    (start + token.end).min(end),
                    resolver.style(name).unwrap_or_default(),
                );
            }
        }
        push(range.end, HighlightStyle::default());
        styles
    }

    fn fold_ranges(&self, _: &Rope) -> Vec<FoldRange> {
        Vec::new()
    }
}

/// The colours of a whole text, each with its place in it.
pub fn styles(
    text: &str,
    style: impl Fn(&str) -> Option<HighlightStyle>,
) -> Vec<(Range<usize>, HighlightStyle)> {
    let mut styles = Vec::new();
    let mut start = 0;
    for line in text.split_inclusive('\n') {
        for (token, name) in tokens(line) {
            if let Some(style) = style(name) {
                styles.push((start + token.start..start + token.end, style));
            }
        }
        start += line.len();
    }
    styles
}

fn tokens(line: &str) -> Vec<(Range<usize>, &'static str)> {
    let mut tokens = Vec::new();
    let mut at = 0;
    while let Some(first) = line[at..].chars().next() {
        let rest = &line[at..];
        let upto = |end: fn(char) -> bool| rest.find(end).unwrap_or(rest.len());
        let (len, name) = match first {
            '"' | '\'' => {
                let mut escaped = false;
                let close = rest.char_indices().skip(1).find(|(_, c)| {
                    let closes = *c == first && !escaped;
                    escaped = *c == '\\' && !escaped;
                    closes
                });
                (close.map_or(rest.len(), |(ix, _)| ix + 1), "string")
            }
            '0'..='9' | '-' | '.' => (
                upto(|c| !matches!(c, '0'..='9' | 'a'..='z' | 'A'..='Z' | '.' | '-' | '+')),
                "number",
            ),
            '$' | '_' => (upto(ends_name), "name"),
            c if c.is_alphabetic() => (upto(ends_name), "name"),
            c => {
                at += c.len_utf8();
                continue;
            }
        };
        let word = &rest[..len];
        let next = rest[len..].trim_start();
        let name = match (name, word) {
            ("string" | "name", _) if next.starts_with(':') => "property",
            ("name", "true" | "false" | "null" | "undefined") => "boolean",
            ("name", "NaN" | "Infinity") => "number",
            ("name", _) if next.starts_with('(') => "function",
            ("name", _) => "variable",
            _ => name,
        };
        tokens.push((at..at + len, name));
        at += len;
    }
    tokens
}

fn ends_name(c: char) -> bool {
    !(c.is_alphanumeric() || matches!(c, '$' | '_' | '.'))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Named;

    impl HighlightStyleResolver for Named {
        fn style(&self, name: &str) -> Option<HighlightStyle> {
            (name == "string").then(|| HighlightStyle {
                fade_out: Some(1.),
                ..Default::default()
            })
        }
    }

    #[test]
    fn any_part_of_a_text_is_covered_without_gaps() {
        let text = "{\n  é: \"one\",\n\n  b: \"two\"\n}";
        let strings = ["\"one\"", "\"two\""].map(|string| {
            let start = text.find(string).unwrap();
            start..start + string.len()
        });
        let shell = Shell(Rope::from(text));
        let ends = |(ix, _)| ix;
        for start in text.char_indices().map(ends) {
            for end in text.char_indices().map(ends).filter(|end| *end > start) {
                let styles = shell.styles(&(start..end), &Named);
                let mut at = start;
                for (range, style) in styles {
                    assert_eq!(range.start, at);
                    at = range.end;
                    let string = strings
                        .iter()
                        .any(|string| string.start <= range.start && range.end <= string.end);
                    assert_eq!(style.fade_out.is_some(), string, "{range:?}");
                }
                assert_eq!(at, end);
            }
        }
    }

    #[test]
    fn a_line_is_told_apart() {
        let named = |line: &'static str| -> Vec<(&str, &str)> {
            tokens(line)
                .into_iter()
                .map(|(at, name)| (&line[at], name))
                .collect()
        };
        assert_eq!(
            named(r#"  _id: ObjectId("6b"), "é b": -1.5e+3, ok: true, x: [null, NaN, 'it\'s'],"#),
            [
                ("_id", "property"),
                ("ObjectId", "function"),
                (r#""6b""#, "string"),
                (r#""é b""#, "property"),
                ("-1.5e+3", "number"),
                ("ok", "property"),
                ("true", "boolean"),
                ("x", "property"),
                ("null", "boolean"),
                ("NaN", "number"),
                (r"'it\'s'", "string"),
            ]
        );
        // Unfinished, as while typing.
        assert_eq!(
            named(r#"a : "b\"#),
            [("a", "property"), (r#""b\"#, "string")]
        );
    }
}
