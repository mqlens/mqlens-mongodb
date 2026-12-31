//! The 1.5 palette, from the design canvas.

use gpui_kit::component::theme::{Theme, ThemeMode, ThemeSet};
use gpui_kit::{App, Hsla, Window, rgb};
use std::rc::Rc;

pub fn apply(cx: &mut App) {
    let set: ThemeSet = serde_json::from_str(include_str!("../themes/mqlens.json"))
        .expect("the bundled theme is valid");
    for config in set.themes {
        let config = Rc::new(config);
        Theme::update(cx, |theme| theme.apply_config(&config));
    }
}

/// Uses the theme that was chosen, "light" or "dark", or else the computer's.
pub fn follow(chosen: &str, window: &mut Window, cx: &mut App) {
    match chosen {
        "light" => Theme::change(ThemeMode::Light, Some(window), cx),
        "dark" => Theme::change(ThemeMode::Dark, Some(window), cx),
        _ => Theme::sync_system_appearance(Some(window), cx),
    }
}

/// Error text. The kit's `danger` is the fill behind white text, too dark to
/// read as text on a dark panel.
pub fn danger_text(cx: &App) -> Hsla {
    match Theme::global(cx).is_dark() {
        true => rgb(0xFF978A).into(),
        false => rgb(0xB3261E).into(),
    }
}
