//! Two documents beside each other, line by line.

use crate::highlight;
use crate::language::{t, tf};
use crate::workspace::{bar, panel, title};
use gpui_kit::TestSupportExt as _;
use gpui_kit::assets::IconName;
use gpui_kit::component::{
    ActiveTheme as _, Selectable as _, Sizable as _,
    button::{Button, ButtonVariants as _},
    diff::{Diff, DiffFile, DiffHunkSeparator, DiffMode, DiffState},
    h_flex, v_flex,
};
use gpui_kit::prelude::*;
use gpui_kit::{
    App, Context, Entity, EventEmitter, IntoElement, Role, SharedString, Window, div, px,
};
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

/// How many lines differ, as told by the longer side.
pub fn differing(file: &DiffFile) -> String {
    match file.additions().max(file.deletions()) {
        0 => t("no line differs").into(),
        1 => t("1 line differs").into(),
        count => tf("{count} lines differ", &[("count", &count.to_string())]),
    }
}

/// Both sides, or one after the other, below what each is called.
pub fn sides(state: &Entity<DiffState>, heads: [SharedString; 2], cx: &App) -> impl IntoElement {
    let split = state.read(cx).mode() == DiffMode::Split;
    let head = |head| {
        div()
            .flex_1()
            .min_w_0()
            .px(px(12.))
            .py(px(6.))
            .truncate()
            .child(head)
    };
    let heads = match split {
        true => heads.map(head).into_iter().collect::<Vec<_>>(),
        false => vec![head(
            tf(
                "{first} to {second}",
                &[("first", &heads[0]), ("second", &heads[1])],
            )
            .into(),
        )],
    };
    v_flex()
        .size_full()
        .child(
            h_flex()
                .flex_none()
                .text_color(cx.theme().muted_foreground)
                .children(heads),
        )
        .child(
            div().flex_1().min_h_0().child(
                Diff::new(state)
                    .header_visible(false)
                    .soft_wrap(true)
                    .hunk_separator(DiffHunkSeparator::None)
                    .border_0()
                    .size_full(),
            ),
        )
}

/// A page that shows two documents.
pub struct Compared {
    names: [SharedString; 2],
    lines: String,
    state: Entity<DiffState>,
}

pub struct Closed;

impl EventEmitter<Closed> for Compared {}

impl Compared {
    pub fn new(names: [SharedString; 2], file: DiffFile, cx: &mut Context<Self>) -> Self {
        Self {
            names,
            lines: differing(&file),
            state: state(file, cx),
        }
    }
}

impl Render for Compared {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let now = self.state.read(cx).mode();
        let as_mode = |id: &'static str, name: &'static str, mode| {
            Button::new(id)
                .ghost()
                .small()
                .label(name)
                .selected(now == mode)
                .on_click(cx.listener(move |this, _, _, cx| {
                    this.state.update(cx, |state, cx| state.set_mode(mode, cx));
                    cx.notify();
                }))
        };
        let step = |id: &'static str,
                    name: &'static str,
                    icon,
                    step: fn(&mut DiffState, &mut Context<DiffState>)| {
            Button::new(id)
                .ghost()
                .small()
                .icon(icon)
                .accessibility_label(name)
                .tooltip(name)
                .on_click(cx.listener(move |this, _, _, cx| this.state.update(cx, step)))
        };
        let [one, other] = &self.names;
        panel(cx)
            .size_full()
            .child(
                bar(cx)
                    .gap(px(8.))
                    .child(
                        Button::new("close-compared")
                            .ghost()
                            .small()
                            .icon(IconName::ArrowLeft)
                            .accessibility_label(t("Back"))
                            .on_click(cx.listener(|_, _, _, cx| cx.emit(Closed))),
                    )
                    .child(title(t("Compare documents")))
                    .child(
                        div()
                            .id("compared")
                            .role(Role::Status)
                            .aria_label(format!("{one}, {other}, {}", self.lines))
                            .test_support()
                            .flex_1()
                            .min_w_0()
                            .truncate()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.lines.clone()),
                    )
                    .child(as_mode(
                        "compared-split",
                        t("Side by side"),
                        DiffMode::Split,
                    ))
                    .child(as_mode("compared-inline", t("Inline"), DiffMode::Unified))
                    .child(step(
                        "compared-previous",
                        t("Previous change"),
                        IconName::ArrowUp,
                        DiffState::previous_change,
                    ))
                    .child(step(
                        "compared-next",
                        t("Next change"),
                        IconName::ArrowDown,
                        DiffState::next_change,
                    )),
            )
            .child(
                div()
                    .flex_1()
                    .min_h_0()
                    .child(sides(&self.state, self.names.clone(), cx)),
            )
    }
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
