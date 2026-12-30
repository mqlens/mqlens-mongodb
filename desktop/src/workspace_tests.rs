use crate::workspace::Workspace;
use gpui_kit::test::{TestAppContextExt as _, TestQueryExt as _, TestWindowExt as _};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, Role, TestAppContext, Window, base::Root, px, size,
};
use mongodb::bson::{Document, doc};
use mqlens_core::oidc::mock_idp::MockIdp;
use mqlens_core::oidc::test_support::{browse, oidc_mongod};
use mqlens_core::profiles::ConnectionProfile;
use std::time::Duration;

fn open(cx: &mut TestAppContext, uris: &[&str]) -> AnyWindowHandle {
    // The driver works on real threads.
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let profiles: Vec<ConnectionProfile> = uris
        .iter()
        .enumerate()
        .map(|(ix, uri)| {
            let json = serde_json::json!({ "id": ix.to_string(), "name": format!("Server {ix}"), "uri": uri });
            serde_json::from_value(json).unwrap()
        })
        .collect();
    let window = cx.open_window(size(px(1200.), px(800.)), |window, cx| {
        let workspace = cx.new(|cx| Workspace::new(profiles, window, cx));
        Root::new(workspace, window, cx)
    });
    let window = window.into();
    look(cx, window, |_| {});
    window
}

fn look<T>(cx: &mut TestAppContext, window: AnyWindowHandle, read: impl FnOnce(&Window) -> T) -> T {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        read(window)
    })
    .unwrap()
}

/// Clicks an element once it is there.
async fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    wait_for(cx, window, id.clone()).await;
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
}

async fn wait_for(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    cx.wait_for(window, Duration::from_secs(3), move |window, _| {
        window.try_find(id.clone()).is_some()
    })
    .await;
}

fn label(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) -> Option<String> {
    let id = id.into();
    look(cx, window, |window| {
        window.try_find(id)?.label().map(str::to_string)
    })
}

fn tree(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    look(cx, window, |window| {
        window
            .elements()
            .iter()
            .filter(|e| e.role() == Some(Role::TreeItem))
            .filter_map(|e| e.label().map(str::to_string))
            .collect()
    })
}

#[gpui_kit::test]
async fn a_connection_that_cannot_open_says_why(cx: &mut TestAppContext) {
    let window = open(cx, &["mongodb://127.0.0.1:1/?serverSelectionTimeoutMS=300"]);
    click(cx, window, ("connect", 0usize)).await;
    wait_for(cx, window, ("connect-error", 0usize)).await;
    let error = label(cx, window, ("connect-error", 0usize)).unwrap();
    assert!(
        error.starts_with("No server answered at 127.0.0.1:1."),
        "{error}"
    );
    assert_eq!(
        label(cx, window, ("connect", 0usize)).unwrap(),
        "Connect to Server 0"
    );
}

#[gpui_kit::test]
async fn connecting_can_be_cancelled(cx: &mut TestAppContext) {
    // Accepts and then never answers.
    let silent = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let uri = format!("mongodb://{}", silent.local_addr().unwrap());
    let window = open(cx, &[&uri]);
    click(cx, window, ("connect", 0usize)).await;
    assert_eq!(
        label(cx, window, ("connect", 0usize)).unwrap(),
        "Cancel connecting to Server 0"
    );
    click(cx, window, ("connect", 0usize)).await;
    assert_eq!(
        label(cx, window, ("connect", 0usize)).unwrap(),
        "Connect to Server 0"
    );
    assert!(label(cx, window, ("connect-error", 0usize)).is_none());
}

#[gpui_kit::test]
async fn a_company_sign_in_waits_for_the_browser(cx: &mut TestAppContext) {
    let idp = MockIdp::start();
    let address = oidc_mongod(&idp.issuer(), false);
    let uri = format!("mongodb://{address}/?authMechanism=MONGODB-OIDC");
    let window = open(cx, &[&uri]);

    // Given up on, then started again.
    click(cx, window, ("connect", 0usize)).await;
    wait_for(cx, window, ("sign-in", 0usize)).await;
    let first = cx.opened_url().expect("the browser opened");
    click(cx, window, ("connect", 0usize)).await;
    assert!(label(cx, window, ("sign-in", 0usize)).is_none());
    click(cx, window, ("connect", 0usize)).await;
    wait_for(cx, window, ("sign-in", 0usize)).await;
    let page = cx.opened_url().unwrap();
    assert_ne!(page, first);

    // The same page again: a new one would strand the sign-in under way.
    cx.update(|cx| cx.open_url("about:blank"));
    click(cx, window, ("open-browser", 0usize)).await;
    assert_eq!(cx.opened_url().unwrap(), page);

    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(browse(&page));
    wait_for(cx, window, "0/shop").await;
    assert!(label(cx, window, ("sign-in", 0usize)).is_none());
}

#[gpui_kit::test]
async fn a_connection_can_be_tested_without_opening_it(cx: &mut TestAppContext) {
    let idp = MockIdp::start();
    let address = oidc_mongod(&idp.issuer(), false);
    let uri = format!("mongodb://{address}/?authMechanism=MONGODB-OIDC");
    let window = open(cx, &[&uri, "mongodb://127.0.0.1:1"]);

    click(cx, window, ("test", 0usize)).await;
    wait_for(cx, window, ("sign-in", 0usize)).await;
    assert_eq!(
        label(cx, window, ("test", 0usize)).unwrap(),
        "Stop testing Server 0"
    );
    // Stopped, then started again.
    click(cx, window, ("test", 0usize)).await;
    assert!(label(cx, window, ("sign-in", 0usize)).is_none());
    assert!(label(cx, window, ("test-steps", 0usize)).is_none());
    click(cx, window, ("test", 0usize)).await;
    wait_for(cx, window, ("sign-in", 0usize)).await;

    let page = cx.opened_url().unwrap();
    let runtime = tokio::runtime::Runtime::new().unwrap();
    runtime.block_on(browse(&page));
    wait_for_label(cx, window, ("test-steps", 0usize), "The test passed.").await;
    assert_eq!(
        label(cx, window, ("connect", 0usize)).unwrap(),
        "Connect to Server 0"
    );

    click(cx, window, ("test", 1usize)).await;
    let failed = "Reach the server failed. Could not connect to 127.0.0.1:1:";
    wait_for_label(cx, window, ("test-steps", 1usize), failed).await;

    // Connecting takes the result away.
    click(cx, window, ("connect", 1usize)).await;
    assert!(label(cx, window, ("test-steps", 1usize)).is_none());
    assert!(label(cx, window, ("test", 1usize)).is_none());
}

/// Waits for an element whose label starts with `start`.
async fn wait_for_label(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
    start: &'static str,
) {
    let id = id.into();
    cx.wait_for(window, Duration::from_secs(6), move |window, _| {
        window
            .try_find(id.clone())
            .and_then(|found| found.label().map(|label| label.starts_with(start)))
            .unwrap_or(false)
    })
    .await;
}

/// Needs a real server, named as in core/tests/connect.rs.
#[gpui_kit::test]
async fn a_server_can_be_browsed_to_its_documents(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_{}", std::process::id());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        db.collection("orders")
            .insert_one(doc! { "_id": 7, "customer": "Ada" })
            .await
            .unwrap();
        db.collection::<Document>("a/b")
            .insert_one(doc! { "_id": 1 })
            .await
            .unwrap();
        db.run_command(doc! { "create": "paid", "viewOn": "orders", "pipeline": [] })
            .await
            .unwrap();
        db
    });

    let window = open(cx, &[&uri, "mongodb://127.0.0.1:1"]);
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    let orders = format!("{database}/Collections/orders");
    wait_for(cx, window, orders.clone()).await;

    let rows = tree(cx, window);
    let start = rows.iter().position(|row| *row == name).unwrap();
    assert_eq!(
        rows[start..start + 5],
        [&name, "Collections, 2", "a/b", "orders", "Views, 1"]
    );

    click(cx, window, orders.clone()).await;
    wait_for(cx, window, "documents").await;
    assert_eq!(
        label(cx, window, "documents").unwrap(),
        format!("Documents in {name}.orders")
    );
    look(cx, window, |window| {
        let rows: Vec<_> = window
            .elements()
            .iter()
            .filter(|e| e.role() == Some(Role::Row))
            .filter_map(|e| e.label().map(str::to_string))
            .collect();
        assert!(rows.contains(&"7, Ada".to_string()), "{rows:?}");
    });

    // Selecting another collection replaces the documents.
    click(cx, window, format!("{database}/Collections/a/b")).await;
    wait_for(cx, window, "documents").await;
    assert_eq!(
        label(cx, window, "documents").unwrap(),
        format!("Documents in {name}.a/b")
    );

    // Closing the connection takes its databases and documents away.
    click(cx, window, "show-connections").await;
    assert_eq!(
        label(cx, window, ("connect", 0usize)).unwrap(),
        "Disconnect from Server 0"
    );
    click(cx, window, ("connect", 0usize)).await;
    assert_eq!(
        label(cx, window, ("connect", 0usize)).unwrap(),
        "Connect to Server 0"
    );
    assert!(tree(cx, window).is_empty());

    runtime.block_on(async { db.drop().await }).unwrap();
}
