use crate::app::MqLens;
use gpui_kit::component::theme::{Theme, ThemeMode};
use gpui_kit::test::{TestAppContextExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, Hsla, Role, TestAppContext, base::Root, px, size,
};
use mqlens_core::store::ConfigFolder;
use std::path::Path;
use std::time::Duration;

/// Written by the shipping app; see core/tests/existing_vault.rs.
fn existing_user() -> ConfigFolder {
    ConfigFolder::new(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../core/tests/fixtures/config-0.23.1"),
    )
}

fn open(cx: &mut TestAppContext, folder: ConfigFolder) -> AnyWindowHandle {
    // The key derivation runs on a real background thread.
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply);
    let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
        let app = cx.new(|cx| MqLens::new(folder, window, cx));
        Root::new(app, window, cx)
    });
    window.into()
}

async fn wait_for(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str) {
    cx.wait_for(window, Duration::from_secs(5), move |window, _| {
        window.try_find(id).is_some()
    })
    .await;
}

fn type_password(cx: &mut TestAppContext, window: AnyWindowHandle, password: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("master-password").focused(),
            Some(true),
            "typing works without a click first"
        );
        window.input(password, cx);
        window.press("enter", cx);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn an_existing_user_unlocks_and_sees_their_connections(cx: &mut TestAppContext) {
    let window = open(cx, existing_user());
    type_password(cx, window, "fixture-password");
    wait_for(cx, window, "connections").await;
    cx.update_window(window, |_, window, _| {
        let labels: Vec<_> = window
            .elements()
            .iter()
            .filter(|e| e.role() == Some(Role::ListItem))
            .filter_map(|e| e.label().map(str::to_string))
            .collect();
        assert_eq!(
            labels,
            [
                "Local demo, localhost:27017, Single server, No sign-in",
                "Orders, production, prod-cluster.example.net, Cluster, found through DNS, SCRAM-SHA-256, Read-only",
                "Behind a tunnel, db.internal.example:27017, Single server, No sign-in, Confirm destructive",
                "Company sign-in, sso.example.net:27017, Single server, OIDC",
            ]
        );
        assert!(window.try_find("master-password").is_none(), "the password field is gone");
    })
    .unwrap();
}

#[gpui_kit::test]
async fn a_wrong_password_says_so_and_can_be_retried(cx: &mut TestAppContext) {
    let window = open(cx, existing_user());
    type_password(cx, window, "not it");
    wait_for(cx, window, "unlock-error").await;
    cx.update_window(window, |_, window, _| {
        assert_eq!(
            window.find("unlock-error").label(),
            Some("That password did not open the vault.")
        );
    })
    .unwrap();
    type_password(cx, window, "fixture-password");
    wait_for(cx, window, "connections").await;
}

#[gpui_kit::test]
async fn an_empty_password_is_not_tried(cx: &mut TestAppContext) {
    let window = open(cx, existing_user());
    type_password(cx, window, "");
    cx.run_until_parked();
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert!(window.try_find("unlock-error").is_none());
        assert!(window.try_find("master-password").is_some());
    })
    .unwrap();
}

#[gpui_kit::test]
async fn without_a_vault_it_points_to_the_current_app(cx: &mut TestAppContext) {
    let window = open(cx, ConfigFolder::new("no-such-folder"));
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        assert_eq!(
            window.find("no-vault").label(),
            Some("No MQLens vault on this computer yet")
        );
        assert!(window.try_find("master-password").is_none());
    })
    .unwrap();
}

#[test]
fn every_icon_the_window_draws_is_bundled() {
    use gpui_kit::AssetSource as _;
    use gpui_kit::assets::IconName;
    // A missing icon draws nothing and reports nothing.
    for icon in [
        IconName::Server,
        IconName::ShieldCheck,
        IconName::Database,
        IconName::Folder,
        IconName::Layers,
        IconName::Eye,
        IconName::ChevronDown,
        IconName::ChevronRight,
    ] {
        let path = icon.path();
        assert!(
            crate::ICONS.load(&path).unwrap().is_some(),
            "{path} is missing"
        );
    }
}

#[gpui_kit::test]
fn the_bundled_theme_is_valid(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply);
}

#[gpui_kit::test]
async fn unreadable_servers_do_not_lock_the_vault(cx: &mut TestAppContext) {
    let dir = std::env::temp_dir().join(format!("mqlens-app-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let from = existing_user();
    for file in ["vault.json", "connections.json.enc"] {
        std::fs::copy(from.path().join(file), dir.join(file)).unwrap();
    }
    std::fs::write(dir.join("server_accounts.json.enc"), "damaged").unwrap();
    let window = open(cx, ConfigFolder::new(&dir));
    type_password(cx, window, "fixture-password");
    wait_for(cx, window, "connections").await;
    cx.update_window(window, |_, window, _| {
        let said = window.find("servers-error").label().unwrap().to_string();
        assert!(
            said.starts_with("MQLens could not read your MQLens Servers: "),
            "{said}"
        );
    })
    .unwrap();
    std::fs::remove_dir_all(&dir).unwrap();
}

/// The existing user with these settings. The folder is the caller's to remove.
fn with_settings(name: &str, settings: &[u8]) -> std::path::PathBuf {
    let dir = std::env::temp_dir().join(format!("mqlens-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let from = existing_user();
    for file in ["vault.json", "connections.json.enc"] {
        std::fs::copy(from.path().join(file), dir.join(file)).unwrap();
    }
    let meta = mqlens_core::profiles::read_vault_meta(&dir.join("vault.json"));
    let key = mqlens_core::profiles::unlock_key(&meta.unwrap().unwrap(), "fixture-password");
    let sealed = mqlens_core::vault::encrypt(&key.unwrap(), settings).unwrap();
    std::fs::write(dir.join("settings.json.enc"), sealed).unwrap();
    dir
}

#[gpui_kit::test]
async fn the_language_chosen_in_todays_app_is_used(cx: &mut TestAppContext) {
    for (locale, status) in [("de", "Tresor entsperrt"), ("zh-Hans", "密钥库已解锁")] {
        let dir = with_settings(locale, format!(r#"{{"locale": "{locale}"}}"#).as_bytes());
        let window = open(cx, ConfigFolder::new(&dir));
        type_password(cx, window, "fixture-password");
        wait_for(cx, window, "connections").await;
        cx.update_window(window, |_, window, cx| {
            window.render_frame(cx);
            assert_eq!(window.find("status").label().unwrap(), status);
        })
        .unwrap();
        std::fs::remove_dir_all(&dir).unwrap();
    }
}

#[gpui_kit::test]
async fn the_theme_chosen_in_todays_app_is_used(cx: &mut TestAppContext) {
    let dir = with_settings("theme", br#"{"appearance": {"mode": "dark"}}"#);
    let window = open(cx, ConfigFolder::new(&dir));
    // Until the vault opens, only the computer's own setting is known.
    cx.run_until_parked();
    cx.update(|cx| assert_eq!(Theme::global(cx).theme_name(), "MQLens Light"));
    type_password(cx, window, "fixture-password");
    wait_for(cx, window, "connections").await;
    cx.update(|cx| assert_eq!(Theme::global(cx).theme_name(), "MQLens Dark"));
    std::fs::remove_dir_all(&dir).unwrap();
}

/// How far apart two colours are, as WCAG counts it.
fn contrast(one: Hsla, other: Hsla) -> f32 {
    let light = |color: Hsla| {
        let color = color.to_rgb();
        let part = |part: f32| match part <= 0.04045 {
            true => part / 12.92,
            false => ((part + 0.055) / 1.055).powf(2.4),
        };
        0.2126 * part(color.r) + 0.7152 * part(color.g) + 0.0722 * part(color.b) + 0.05
    };
    let (one, other) = (light(one), light(other));
    one.max(other) / one.min(other)
}

#[gpui_kit::test]
fn text_can_be_read_in_both_themes(cx: &mut TestAppContext) {
    cx.update(gpui_kit::init);
    cx.update(crate::theme::apply);
    for mode in [ThemeMode::Light, ThemeMode::Dark] {
        cx.update(|cx| {
            Theme::change(mode, None, cx);
            let theme = Theme::global(cx);
            let style = |name| theme.highlight_theme.style(name).unwrap().color.unwrap();
            let pairs = [
                ("text", theme.foreground, theme.group_box),
                ("text in the window", theme.foreground, theme.background),
                ("second lines", theme.muted_foreground, theme.group_box),
                (
                    "second lines in the window",
                    theme.muted_foreground,
                    theme.background,
                ),
                ("menus", theme.popover_foreground, theme.popover),
                ("main button", theme.primary_foreground, theme.primary),
                ("other button", theme.secondary_foreground, theme.secondary),
                ("danger button", theme.danger_foreground, theme.danger),
                ("error", crate::theme::danger_text(cx), theme.group_box),
                ("warning", theme.warning, theme.group_box),
                ("success", theme.success, theme.group_box),
                ("field name", style("property"), theme.group_box),
                ("string", style("string"), theme.group_box),
                ("number", style("number"), theme.group_box),
                ("boolean", style("boolean"), theme.group_box),
                ("function", style("function"), theme.group_box),
            ];
            for (what, text, behind) in pairs {
                let contrast = contrast(text, behind);
                assert!(contrast >= 4.5, "{what} in {}: {contrast}", mode.name());
            }
        });
    }
}
