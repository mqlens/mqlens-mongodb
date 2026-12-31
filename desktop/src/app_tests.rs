use crate::app::MqLens;
use gpui_kit::test::{TestAppContextExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{AnyWindowHandle, AppContext as _, Role, TestAppContext, base::Root, px, size};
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
