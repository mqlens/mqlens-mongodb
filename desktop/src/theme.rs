//! The 1.5 palette, from the design canvas.

use gpui_kit::component::theme::{Theme, ThemeSet};
use gpui_kit::{App, Hsla, rgb};
use std::rc::Rc;

pub fn apply(cx: &mut App) {
    let set: ThemeSet = serde_json::from_str(include_str!("../themes/mqlens.json"))
        .expect("the bundled theme is valid");
    for config in set.themes {
        let config = Rc::new(config);
        Theme::update(cx, |theme| theme.apply_config(&config));
    }
}

/// Error text. The kit's `danger` is the fill behind white text, too dark to
/// read as text on a panel.
pub fn danger_text() -> Hsla {
    rgb(0xFF978A).into()
}
