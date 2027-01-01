// A release build is a windowed app; without this Windows opens a console too.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod agents;
mod app;
#[cfg(test)]
mod app_tests;
mod assistant;
mod change;
mod collection;
mod compare;
mod completion;
mod copy;
mod diff;
mod document;
mod document_tree;
mod documents;
mod dump;
mod engine;
mod export;
mod files;
mod generate;
mod highlight;
mod import;
mod indexes;
mod language;
mod manage;
mod many;
mod monitor;
mod pipeline;
mod restore;
mod results;
mod schema;
mod servers;
mod share;
mod shell;
mod tasks;
mod theme;
mod tools;
mod users;
mod watch;
mod workspace;
#[cfg(test)]
mod workspace_tests;

use gpui_kit::component::TitleBar;
use gpui_kit::{App, AppContext as _, Bounds, TaskExt as _, WindowBounds, WindowOptions, px, size};
use mqlens_core::store::ConfigFolder;

/// The whole catalog: the default set covers only the kit's own components.
const ICONS: gpui_kit::assets::AllAssets = gpui_kit::assets::AllAssets;

fn main() {
    // Another folder can be named, so trying 1.5 never needs real connections.
    let named = std::env::var_os("MQLENS_CONFIG_DIR").map(Into::into);
    let folder = match ConfigFolder::choose(named) {
        Ok(folder) => folder,
        Err(error) => {
            eprintln!("MQLens could not start: {error}");
            std::process::exit(1);
        }
    };

    gpui_kit::application()
        .with_assets(ICONS)
        .run(move |cx: &mut App| {
            gpui_kit::init(cx);
            theme::apply(cx);
            cx.on_window_closed(|cx, _| {
                if cx.windows().is_empty() {
                    cx.quit();
                }
            })
            .detach();
            tools::init(folder.path(), cx);
            let options = WindowOptions {
                window_bounds: Some(WindowBounds::Windowed(Bounds::centered(
                    None,
                    size(px(1280.), px(800.)),
                    cx,
                ))),
                window_min_size: Some(size(px(900.), px(600.))),
                ..TitleBar::window_options()
            };
            gpui_kit::open_window(options, cx, |window, cx| {
                window.set_window_title("MQLens 1.5");
                cx.new(|cx| app::MqLens::new(folder, window, cx))
            })
            .detach_and_log_err(cx);
            cx.activate(true);
        });
}
