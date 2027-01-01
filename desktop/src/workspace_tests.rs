use crate::workspace::{Workspace, both};
use crate::{agents, assistant, engine};
use gpui_kit::ClipboardItem;
use gpui_kit::test::{
    ElementSnapshot, TestAppContextExt as _, TestQueryExt as _, TestWindowExt as _,
};
use gpui_kit::{
    AnyWindowHandle, AppContext as _, ElementId, Role, ScrollDelta, ScrollEvent, TestAppContext,
    VisualTestContext, Window, base::Root, point, px, size,
};
use mongodb::bson::{Document, doc};
use mqlens_core::mcp::Affects;
use mqlens_core::oidc::mock_idp::MockIdp;
use mqlens_core::oidc::test_support::{browse, oidc_mongod};
use mqlens_core::profiles::{ConnectionMode, ConnectionProfile};
use mqlens_core::server::accounts::ServerAccount;
use mqlens_core::server::fake::{Code, Env, FakeAdmin, FakeWrite, PASSWORD};
use mqlens_core::server::pb::mqlens::v1::OidcRoleMapping;
use mqlens_core::settings::AppSettings;
use std::sync::{Arc, LazyLock, Mutex};
use std::time::Duration;

fn open(cx: &mut TestAppContext, uris: &[&str]) -> AnyWindowHandle {
    open_with(cx, uris, Vec::new())
}

fn open_with(
    cx: &mut TestAppContext,
    uris: &[&str],
    servers: Vec<ServerAccount>,
) -> AnyWindowHandle {
    // The driver works on real threads.
    cx.executor().allow_parking();
    cx.update(gpui_kit::init);
    let profiles: Vec<ConnectionProfile> = uris
        .iter()
        .enumerate()
        .map(|(ix, uri)| {
            let mode = ["normal", "read_only", "confirm_destructive"][ix.min(2)];
            let json = serde_json::json!({
                "id": ix.to_string(), "name": format!("Server {ix}"), "uri": uri, "connection_mode": mode,
                "mcp_enabled": ix == 0,
            });
            serde_json::from_value(json).unwrap()
        })
        .collect();
    // Tall, since rows out of sight are not there to click, and tests that run
    // at the same time add databases.
    let window = cx.open_window(size(px(1200.), px(4000.)), |window, cx| {
        let workspace = cx.new(|cx| Workspace::new(profiles, Ok(servers), window, cx));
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
/// Names what this run makes. Windows gives the number of a process away again,
/// and a run that was cut short leaves its databases.
fn run() -> u128 {
    static RUN: LazyLock<u128> = LazyLock::new(|| {
        let now = std::time::UNIX_EPOCH.elapsed().unwrap();
        now.as_millis()
    });
    *RUN
}

/// Waits until `is_so`. The kit counts only the frames it draws, so without the
/// pause a busy computer runs out of them before a database has answered.
async fn until(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    seconds: u64,
    mut is_so: impl FnMut(&mut Window, &mut gpui_kit::App) -> bool,
) {
    cx.wait_for(window, Duration::from_secs(seconds), move |window, cx| {
        let so = is_so(window, cx);
        if !so {
            std::thread::sleep(Duration::from_millis(10));
        }
        so
    })
    .await;
}

/// Clicks it once it can be: a button may be there before its list is read.
async fn click(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    let wanted = id.clone();
    until(cx, window, 3, move |window, _| {
        let found = window.try_find(wanted.clone());
        found.is_some_and(|found| found.disabled() != Some(true))
    })
    .await;
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
}

/// Clicks it though it may not be clicked, to see that nothing happens.
async fn click_in_vain(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    wait_for(cx, window, id.clone()).await;
    cx.update_window(window, |_, window, cx| window.click(id, cx))
        .unwrap();
}

async fn wait_for(cx: &mut TestAppContext, window: AnyWindowHandle, id: impl Into<ElementId>) {
    let id = id.into();
    until(cx, window, 3, move |window, _| {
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
    until(cx, window, 6, move |window, _| {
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
    let name = format!("mqlens_desktop_{}", run());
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
        rows[start..start + 6],
        [
            &name,
            "Live changes",
            "Collections, 2",
            "a/b",
            "orders",
            "Views, 1"
        ]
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

/// Replaces what an input holds.
async fn fill(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
    text: &str,
) {
    click(cx, window, id.into()).await;
    cx.update_window(window, |_, window, cx| {
        window.press("secondary-a", cx);
        window.press("backspace", cx);
        window.input(text, cx);
    })
    .unwrap();
}

/// Clicks an item of the open menu.
async fn choose(cx: &mut TestAppContext, window: AnyWindowHandle, item: &'static str) {
    let is_it =
        move |e: &ElementSnapshot| e.role() == Some(Role::MenuItem) && e.label() == Some(item);
    until(cx, window, 3, move |window, _| {
        window.elements().iter().any(is_it)
    })
    .await;
    let places = |cx: &mut TestAppContext| {
        look(cx, window, |window| {
            let elements = window.elements();
            let item = elements.iter().find(|e| is_it(e)).unwrap();
            let menu = elements.iter().rfind(|e| e.role() == Some(Role::Menu));
            (item.bounds().center(), menu.unwrap().bounds())
        })
    };
    // A long menu shows it only after some scrolling.
    let (at, menu) = places(cx);
    if !menu.contains(&at) {
        let down = point(px(0.), menu.center().y - at.y);
        VisualTestContext::from_window(window, cx).simulate_event(ScrollEvent {
            position: menu.center(),
            delta: ScrollDelta::Pixels(down),
            ..Default::default()
        });
    }
    let (at, _) = places(cx);
    VisualTestContext::from_window(window, cx).simulate_click(at, Default::default());
    cx.run_until_parked();
}

async fn take_offered(cx: &mut TestAppContext, window: AnyWindowHandle, first: &'static str) {
    until(cx, window, 3, move |window, _| {
        let offered = window.find_all_by_role(Role::MenuItem);
        offered.first().and_then(|item| item.label()) == Some(first)
    })
    .await;
    press(cx, window, "enter");
    cx.run_until_parked();
}

fn press(cx: &mut TestAppContext, window: AnyWindowHandle, key: &str) {
    cx.update_window(window, |_, window, cx| window.press(key, cx))
        .unwrap();
}

async fn wait_for_summary(cx: &mut TestAppContext, window: AnyWindowHandle, text: &'static str) {
    wait_for_label(cx, window, "results-summary", text).await;
}

async fn wait_for_json(cx: &mut TestAppContext, window: AnyWindowHandle, text: &'static str) {
    until(cx, window, 3, move |window, _| {
        window
            .try_find_by_label("Documents as JSON")
            .is_some_and(|json| json.value() == Some(text))
    })
    .await;
}

async fn wait_for_first_row(cx: &mut TestAppContext, window: AnyWindowHandle, text: &'static str) {
    until(cx, window, 3, move |window, _| {
        let rows = window.find_all_by_role(Role::Row);
        rows.first().and_then(|row| row.label()) == Some(text)
    })
    .await;
}

fn first_row(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
    look(cx, window, |window| {
        let rows = window.elements();
        let mut rows = rows.iter().filter(|e| e.role() == Some(Role::Row));
        rows.next().unwrap().label().unwrap().to_string()
    })
}

#[gpui_kit::test]
async fn documents_can_be_searched_and_paged_through(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_find_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let many = (0..130).map(|n| doc! { "_id": n, "even": n % 2 == 0, "name": format!("n{n}") });
        db.collection("many").insert_many(many).await.unwrap();
        let id = mongodb::bson::oid::ObjectId::parse_str("6b357bf098d6068bdb33e000").unwrap();
        let ids = [doc! { "_id": id }, doc! { "_id": 1 }];
        db.collection("ids").insert_many(ids).await.unwrap();
        db
    });
    let window = open(cx, &[&uri]);
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/many")).await;
    wait_for_summary(cx, window, "Showing 1 to 50 of 130").await;

    // Pages keep to the ends.
    assert_eq!(
        look(cx, window, |window| window.find("previous-page").disabled()),
        Some(true)
    );
    click(cx, window, "next-page").await;
    wait_for_summary(cx, window, "Showing 51 to 100 of 130").await;
    assert_eq!(first_row(cx, window), "50, true, n50");
    click(cx, window, "next-page").await;
    wait_for_summary(cx, window, "Showing 101 to 130 of 130").await;
    assert_eq!(
        look(cx, window, |window| window.find("next-page").disabled()),
        Some(true)
    );

    // Enter runs the query, from its first page.
    fill(cx, window, "sort", "_id: -1").await;
    fill(cx, window, "fields", "{ name: 1 }").await;
    fill(cx, window, "filter", "{ even: true }").await;
    press(cx, window, "enter");
    wait_for_summary(cx, window, "Showing 1 to 50 of 65").await;
    assert_eq!(first_row(cx, window), "128, n128");

    // What is typed but not run changes nothing about the pages.
    fill(cx, window, "filter", "{ even: false }").await;
    click(cx, window, "next-page").await;
    wait_for_summary(cx, window, "Showing 51 to 65 of 65").await;
    assert_eq!(first_row(cx, window), "28, n28");

    // Names and values are offered while typing. Enter takes one, then runs.
    let typed = |cx: &mut TestAppContext, text: &str| {
        cx.update_window(window, |_, window, cx| window.input(text, cx))
            .unwrap();
    };
    let filter = |cx: &mut TestAppContext| {
        look(cx, window, |window| {
            window.find_by_label("Filter").value().unwrap().to_string()
        })
    };
    fill(cx, window, "filter", "na").await;
    take_offered(cx, window, "name").await;
    assert_eq!(filter(cx), "name: ");
    typed(cx, "$i");
    take_offered(cx, window, "$in").await;
    assert_eq!(filter(cx), "name: { $in: [] }");
    typed(cx, "'n1', 'n2'");
    press(cx, window, "enter");
    wait_for_summary(cx, window, "Showing 1 to 2 of 2").await;

    // A page can be longer, and the first documents left out.
    fill(cx, window, "filter", "").await;
    fill(cx, window, "sort", "").await;
    fill(cx, window, "skip", "12").await;
    press(cx, window, "enter");
    wait_for_summary(cx, window, "Showing 13 to 62 of 130").await;
    let turns = |cx: &mut TestAppContext| {
        look(cx, window, |window| {
            ["previous-page", "next-page"].map(|id| window.find(id).disabled() != Some(true))
        })
    };
    assert_eq!(turns(cx), [false, true]);
    click(cx, window, "page-size").await;
    choose(cx, window, "100 per page").await;
    wait_for_summary(cx, window, "Showing 13 to 112 of 130").await;
    click(cx, window, "next-page").await;
    wait_for_summary(cx, window, "Showing 113 to 130 of 130").await;
    assert_eq!(turns(cx), [true, false]);
    click(cx, window, "previous-page").await;
    wait_for_summary(cx, window, "Showing 13 to 112 of 130").await;
    fill(cx, window, "skip", "x500").await;
    press(cx, window, "enter");
    wait_for_summary(cx, window, "Nothing after the first 500").await;
    fill(cx, window, "skip", "").await;
    fill(cx, window, "sort", "_id: -1").await;
    click(cx, window, "page-size").await;
    choose(cx, window, "50 per page").await;

    // The boxes stay one line high: Tab moves on, and pasted lines join up.
    fill(cx, window, "filter", "{ even: true }").await;
    // Past the Run button.
    press(cx, window, "tab");
    press(cx, window, "tab");
    press(cx, window, "ctrl-a");
    typed(cx, "{ _id: 1 }");
    cx.run_until_parked();
    let sort = look(cx, window, |window| {
        window.find_by_label("Sort").value().unwrap().to_string()
    });
    assert_eq!(
        (filter(cx), sort),
        ("{ even: true }".into(), "{ _id: 1 }".into())
    );
    press(cx, window, "shift-tab");
    press(cx, window, "shift-tab");
    press(cx, window, "ctrl-a");
    cx.write_to_clipboard(ClipboardItem::new_string("{\r\n  even: true\n}".into()));
    press(cx, window, "ctrl-v");
    cx.run_until_parked();
    assert_eq!(filter(cx), "{   even: true }");
    // At the cursor, not over the rest.
    cx.write_to_clipboard(ClipboardItem::new_string("\n".into()));
    press(cx, window, "ctrl-v");
    assert_eq!(filter(cx), "{   even: true } ");
    press(cx, window, "shift-enter");
    wait_for_summary(cx, window, "Showing 1 to 50 of 65").await;
    assert_eq!(filter(cx), "{   even: true } ");
    wait_for_first_row(cx, window, "0, n0").await;
    fill(cx, window, "sort", "_id: -1").await;
    press(cx, window, "enter");
    wait_for_first_row(cx, window, "128, n128").await;
    click(cx, window, "next-page").await;
    wait_for_summary(cx, window, "Showing 51 to 65 of 65").await;

    // A mistake leaves the results alone.
    fill(cx, window, "filter", "{ even: }").await;
    click(cx, window, "run").await;
    wait_for(cx, window, "documents-error").await;
    assert_eq!(
        label(cx, window, "documents-error").unwrap(),
        "Filter. Line 1, column 9: a value is missing here."
    );
    assert_eq!(first_row(cx, window), "28, n28");

    // What the server refuses has no results.
    fill(cx, window, "filter", "$nope: 1").await;
    click(cx, window, "run").await;
    until(cx, window, 3, |window, _| {
        window.try_find("documents").is_none()
    })
    .await;
    let error = label(cx, window, "documents-error").unwrap();
    assert!(
        error.contains("unknown top level operator: $nope"),
        "{error}"
    );

    fill(cx, window, "filter", "_id: 500").await;
    click(cx, window, "run").await;
    wait_for_summary(cx, window, "No documents match").await;
    assert!(look(cx, window, |window| window
        .try_find("documents-error")
        .is_none()));

    // The same documents as text.
    fill(cx, window, "filter", "_id: 7").await;
    fill(cx, window, "fields", "").await;
    click(cx, window, "run").await;
    wait_for_summary(cx, window, "Showing 1 of 1").await;
    click(cx, window, "view-json").await;
    wait_for_json(
        cx,
        window,
        "{\n  _id: 7,\n  even: false,\n  name: \"n7\"\n}",
    )
    .await;
    fill(cx, window, "filter", "_id: 8").await;
    click(cx, window, "run").await;
    wait_for_json(cx, window, "{\n  _id: 8,\n  even: true,\n  name: \"n8\"\n}").await;
    click(cx, window, "view-table").await;
    assert_eq!(first_row(cx, window), "8, true, n8");

    // And as a tree, which opens level by level.
    fill(cx, window, "filter", "").await;
    click(cx, window, "run").await;
    wait_for_summary(cx, window, "Showing 1 to 50 of 130").await;
    click(cx, window, "next-page").await;
    wait_for_summary(cx, window, "Showing 51 to 100 of 130").await;
    click(cx, window, "view-tree").await;
    wait_for(cx, window, "tree/1").await;
    let rows = tree(cx, window);
    assert!(
        rows.contains(&"52, _id: 78, 3 fields".to_string()),
        "{rows:?}"
    );
    let closed =
        |cx: &mut TestAppContext| look(cx, window, |window| window.try_find("tree/1/2").is_none());
    assert!(closed(cx));
    click(cx, window, "tree/1").await;
    wait_for(cx, window, "tree/1/2").await;
    assert!(tree(cx, window).contains(&"name, n78, String".to_string()));
    click(cx, window, "tree/1").await;
    assert!(closed(cx));
    click(cx, window, ("open-document", 1usize)).await;
    wait_for_document(
        cx,
        window,
        Some("{\n  _id: 78,\n  even: true,\n  name: \"n78\"\n}"),
    )
    .await;

    // A flag that is left out is mentioned, until the next search.
    fill(cx, window, "filter", "even: /yes/g").await;
    press(cx, window, "enter");
    let left_out = "MongoDB has no pattern flag g, so it was left out.";
    wait_for_label(cx, window, "many-done", left_out).await;
    fill(cx, window, "filter", "even: /yes/").await;
    press(cx, window, "enter");
    wait_for_summary(cx, window, "No documents match").await;
    assert!(label(cx, window, "many-done").is_none());

    // An id pasted as text finds its document, and shows as what was looked up.
    let ids = format!("0/{name}/Collections/ids");
    click(cx, window, ids).await;
    wait_for_summary(cx, window, "Showing 1 to 2 of 2").await;
    fill(cx, window, "filter", "{ _id: '6b357bf098d6068bdb33e000' }").await;
    press(cx, window, "enter");
    wait_for_summary(cx, window, "Showing 1 of 1").await;
    assert_eq!(
        filter(cx),
        "{ _id: ObjectId(\"6b357bf098d6068bdb33e000\") }"
    );

    runtime.block_on(async { db.drop().await }).unwrap();
}

fn document(cx: &mut TestAppContext, window: AnyWindowHandle) -> Option<String> {
    look(cx, window, |window| {
        let editor = window.try_find_by_label("Document")?;
        Some(editor.value()?.to_string())
    })
}

async fn wait_for_document(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    text: Option<&'static str>,
) {
    until(cx, window, 3, move |window, _| {
        let editor = window.try_find_by_label("Document");
        editor.as_ref().and_then(|editor| editor.value()) == text
    })
    .await;
}

fn write_document(cx: &mut TestAppContext, window: AnyWindowHandle, text: &str) {
    write_in(cx, window, "document", text);
}

fn write_in(cx: &mut TestAppContext, window: AnyWindowHandle, id: &'static str, text: &str) {
    cx.update_window(window, |_, window, cx| {
        window.render_frame(cx);
        window.click(id, cx);
        window.press("secondary-a", cx);
        window.input(text, cx);
        window.render_frame(cx);
    })
    .unwrap();
}

#[gpui_kit::test]
async fn a_document_can_be_changed_added_and_deleted(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_edit_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let people = [
            doc! { "_id": 1, "name": "Ada" },
            doc! { "_id": 2, "name": "Bo" },
        ];
        db.collection("people").insert_many(people).await.unwrap();
        db.collection("other")
            .insert_one(doc! { "_id": 9 })
            .await
            .unwrap();
        db.run_command(doc! { "create": "everyone", "viewOn": "people", "pipeline": [] })
            .await
            .unwrap();
        db
    });
    let stored = |id: i32| {
        let people = db.collection::<Document>("people");
        runtime.block_on(async { people.find_one(doc! { "_id": id }).await.unwrap() })
    };
    let window = open(cx, &[&uri, &uri]);
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    let people = format!("{database}/Collections/people");
    click(cx, window, people.clone()).await;
    wait_for_summary(cx, window, "Showing 1 to 2 of 2").await;

    // A row opens in full, though the table shows a part.
    fill(cx, window, "fields", "{ _id: 1 }").await;
    press(cx, window, "enter");
    until(cx, window, 3, |window, _| {
        window
            .find_all_by_role(Role::Row)
            .iter()
            .any(|row| row.label() == Some("1"))
    })
    .await;
    click(cx, window, ("row", 0usize)).await;
    wait_for_document(cx, window, Some("{\n  _id: 1,\n  name: \"Ada\"\n}")).await;
    // Everything on the left still fits beside it.
    look(cx, window, |window| {
        let document = window.find("document").bounds().left();
        for id in [
            "show-pipeline",
            "show-schema",
            "show-indexes",
            "view-json",
            "insert",
        ] {
            assert!(window.find(id).bounds().right() < document, "{id}");
        }
    });

    // A mistake keeps what was typed.
    write_document(cx, window, "{ _id: 1, name: }");
    click(cx, window, "save").await;
    wait_for(cx, window, "document-error").await;
    assert_eq!(
        label(cx, window, "document-error").unwrap(),
        "Line 1, column 17: a value is missing here."
    );
    write_document(cx, window, "{ _id: 1, name: 'Ada Lund' }");

    // Going elsewhere asks first, and can be called off.
    click(cx, window, format!("{database}/Collections/other")).await;
    click(cx, window, "cancel").await;
    assert_eq!(
        document(cx, window).unwrap(),
        "{ _id: 1, name: 'Ada Lund' }"
    );
    click(cx, window, ("row", 1usize)).await;
    click(cx, window, "cancel").await;
    click(cx, window, "show-connections").await;
    click(cx, window, "cancel").await;
    assert!(!VisualTestContext::from_window(window, cx).simulate_close());
    click(cx, window, "cancel").await;
    assert_eq!(
        document(cx, window).unwrap(),
        "{ _id: 1, name: 'Ada Lund' }"
    );

    click(cx, window, "save").await;
    wait_for_document(cx, window, None).await;
    assert_eq!(stored(1), Some(doc! { "_id": 1, "name": "Ada Lund" }));

    // Or gives up the change.
    click(cx, window, ("row", 1usize)).await;
    wait_for_document(cx, window, Some("{\n  _id: 2,\n  name: \"Bo\"\n}")).await;
    write_document(cx, window, "{ _id: 2 }");
    click(cx, window, "close-document").await;
    click(cx, window, "ok").await;
    wait_for_document(cx, window, None).await;
    assert_eq!(stored(2), Some(doc! { "_id": 2, "name": "Bo" }));

    click(cx, window, "insert").await;
    write_document(cx, window, "{ _id: 3, name: 'Chen' }");
    press(cx, window, "secondary-enter");
    wait_for_summary(cx, window, "Showing 1 to 3 of 3").await;
    assert_eq!(stored(3), Some(doc! { "_id": 3, "name": "Chen" }));

    // Deleting asks, and nothing else goes.
    click(cx, window, ("row", 1usize)).await;
    click(cx, window, "delete").await;
    click(cx, window, "cancel").await;
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(stored(2).is_some());
    click(cx, window, "delete").await;
    click(cx, window, "ok").await;
    wait_for_summary(cx, window, "Showing 1 to 2 of 2").await;
    assert_eq!(
        (stored(1).is_some(), stored(2), stored(3).is_some()),
        (true, None, true)
    );

    // A view, and a read-only connection, can only be looked at.
    let only_shown = |cx: &mut TestAppContext| {
        look(cx, window, |window| {
            ["insert", "save", "delete"]
                .iter()
                .all(|id| window.try_find(*id).is_none())
        })
    };
    click(cx, window, format!("{database}/Views")).await;
    click(cx, window, format!("{database}/Views/everyone")).await;
    wait_for_summary(cx, window, "Showing 1 to 2 of 2").await;
    click(cx, window, ("row", 0usize)).await;
    wait_for_document(cx, window, Some("{\n  _id: 1,\n  name: \"Ada Lund\"\n}")).await;
    assert!(only_shown(cx));

    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 0usize)).await;
    click(cx, window, ("connect", 1usize)).await;
    let database = format!("1/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    wait_for_summary(cx, window, "Showing 1 to 2 of 2").await;
    wait_for(cx, window, "writes-blocked").await;
    click(cx, window, ("row", 0usize)).await;
    wait_for_document(cx, window, Some("{\n  _id: 1,\n  name: \"Ada Lund\"\n}")).await;
    assert!(only_shown(cx));
    write_document(cx, window, "{}");
    assert_eq!(
        document(cx, window).unwrap(),
        "{\n  _id: 1,\n  name: \"Ada Lund\"\n}"
    );

    runtime.block_on(async { db.drop().await }).unwrap();
}

#[gpui_kit::test]
async fn many_documents_can_be_changed_and_deleted(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_many_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let people = (1..=5).map(|n| doc! { "_id": n, "team": if n < 4 { "a" } else { "b" } });
        db.collection("people").insert_many(people).await.unwrap();
        db
    });
    let found = |filter: Document| {
        let people = db.collection::<Document>("people");
        runtime.block_on(async { people.count_documents(filter).await.unwrap() })
    };
    let window = open(cx, &[&uri, &uri, &uri]);

    // The connection that wants to be asked twice.
    click(cx, window, ("connect", 2usize)).await;
    let database = format!("2/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    wait_for_summary(cx, window, "Showing 1 to 5 of 5").await;
    fill(cx, window, "filter", "team: 'a'").await;
    press(cx, window, "escape");
    press(cx, window, "enter");
    wait_for_summary(cx, window, "Showing 1 to 3 of 3").await;

    // What was run counts, not what has been typed since.
    fill(cx, window, "filter", "team: 'b'").await;
    click(cx, window, "change-many").await;
    choose(cx, window, "Update many").await;
    wait_for_label(
        cx,
        window,
        "many-target",
        "This changes all 3 documents that match { team: \"a\" }, on every page.",
    )
    .await;
    write_in(cx, window, "many-update", "{ seen: true }");
    fill(cx, window, "confirm-name", "People").await;
    assert_eq!(
        look(cx, window, |window| window.find("apply-many").disabled()),
        Some(true)
    );
    // Nor from the keyboard.
    press(cx, window, "ctrl-enter");
    std::thread::sleep(std::time::Duration::from_millis(500));
    cx.run_until_parked();
    assert!(look(cx, window, |window| window
        .try_find("many-error")
        .is_none()));
    fill(cx, window, "confirm-name", "people").await;
    click(cx, window, "apply-many").await;
    wait_for_label(
        cx,
        window,
        "many-error",
        "An update needs operators, as in { $set: { field: value } }.",
    )
    .await;
    write_in(cx, window, "many-update", "{ $set: { seen: true } }");

    // Leaving asks first.
    click(cx, window, "insert").await;
    assert_eq!(
        look(cx, window, |window| {
            let asked = window.find_by_label("Discard your changes?");
            asked.description().unwrap().to_string()
        }),
        "What is not saved or finished yet will be lost."
    );
    click(cx, window, "cancel").await;
    click(cx, window, "apply-many").await;
    wait_for_label(cx, window, "many-done", "3 documents changed.").await;
    assert_eq!(found(doc! { "seen": true, "team": "a" }), 3);
    assert_eq!(found(doc! { "seen": true }), 3);
    assert!(look(cx, window, |window| window
        .try_find("many-target")
        .is_none()));

    // Deleting everything says so. Without the safeguard no name is asked for.
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    wait_for_summary(cx, window, "Showing 1 to 5 of 5").await;
    click(cx, window, "change-many").await;
    choose(cx, window, "Delete many").await;
    wait_for_label(
        cx,
        window,
        "many-target",
        "This deletes every document in the collection, all 5 of them.",
    )
    .await;
    assert!(look(cx, window, |window| window
        .try_find("confirm-name")
        .is_none()));
    assert_eq!(found(doc! {}), 5);
    click(cx, window, "apply-many").await;
    wait_for_summary(cx, window, "This collection is empty").await;
    assert_eq!(found(doc! {}), 0);
    runtime.block_on(async { db.drop().await.unwrap() });
}

/// Clicks the table row whose label starts with `start`.
async fn click_row(cx: &mut TestAppContext, window: AnyWindowHandle, start: &'static str) {
    let is_it = move |e: &ElementSnapshot| {
        e.role() == Some(Role::Row) && e.label().is_some_and(|label| label.starts_with(start))
    };
    until(cx, window, 3, move |window, _| {
        window.elements().iter().any(is_it)
    })
    .await;
    let at = look(cx, window, |window| {
        let rows = window.elements();
        rows.iter().find(|e| is_it(e)).unwrap().bounds().center()
    });
    VisualTestContext::from_window(window, cx).simulate_click(at, Default::default());
    cx.run_until_parked();
}

#[gpui_kit::test]
async fn indexes_can_be_added_hidden_and_dropped(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_indexes_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let people = db.collection("people");
        people.insert_one(doc! { "_id": 1, "a": 1 }).await.unwrap();
        db.create_collection("some")
            .view_on("people".to_string())
            .await
            .unwrap();
        db
    });
    let indexes = || {
        let people = db.collection::<Document>("people");
        runtime.block_on(async { people.list_index_names().await.unwrap() })
    };
    let window = open(cx, &[&uri, &uri]);
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    click(cx, window, "show-indexes").await;
    wait_for_label(cx, window, "indexes-summary", "1 index, ").await;

    // The one on _id stays as it is.
    click_row(cx, window, "_id_").await;
    wait_for_label(cx, window, "index-details", "_id_, _id ↑").await;
    for id in ["hide-index", "drop-index"] {
        assert!(look(cx, window, |window| window.try_find(id).is_none()));
    }

    click(cx, window, "add-index").await;
    write_in(cx, window, "new-index", "{ name: 'mine' }");
    click(cx, window, "create-index").await;
    let why = "An index needs a key, as in { key: { field: 1 } }.";
    wait_for_label(cx, window, "index-error", why).await;
    // Leaving asks first.
    click(cx, window, "show-documents").await;
    click(cx, window, "cancel").await;
    write_in(cx, window, "new-index", "{ key: { a: -1 }, unique: true }");
    click(cx, window, "create-index").await;
    // What was made is shown.
    wait_for_label(cx, window, "index-details", "a_-1, a ↓").await;
    // It keeps duplicates out, whether queries use it or not.
    assert!(label(cx, window, "index-unused").is_none());
    wait_for_label(cx, window, "indexes-summary", "2 indexes, ").await;
    assert_eq!(indexes(), ["_id_", "a_-1"]);

    click(cx, window, "hide-index").await;
    wait_for_label(cx, window, "index-details", "a_-1, a ↓, Unique, Hidden").await;
    assert_eq!(label(cx, window, "hide-index").unwrap(), "Show to queries");

    // Dropping always asks for the name, from the keyboard too.
    fill(cx, window, "confirm-index", "a_").await;
    assert_eq!(
        look(cx, window, |window| window.find("drop-index").disabled()),
        Some(true)
    );
    press(cx, window, "enter");
    std::thread::sleep(Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(indexes().len(), 2);
    fill(cx, window, "confirm-index", "a_-1").await;
    click(cx, window, "drop-index").await;
    wait_for_label(cx, window, "indexes-summary", "1 index, ").await;
    assert_eq!(indexes(), ["_id_"]);
    assert!(label(cx, window, "index-details").is_none());

    click(cx, window, "show-documents").await;
    wait_for_summary(cx, window, "Showing 1 of 1").await;

    // A view has none, and on a read-only connection they can only be read.
    click(cx, window, format!("{database}/Views")).await;
    click(cx, window, format!("{database}/Views/some")).await;
    wait_for_summary(cx, window, "Showing 1 of 1").await;
    assert!(label(cx, window, "show-indexes").is_none());
    runtime.block_on(async {
        let people = db.collection::<Document>("people");
        let index = mongodb::IndexModel::builder().keys(doc! { "a": 1 }).build();
        people.create_index(index).await.unwrap()
    });
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 1usize)).await;
    let database = format!("1/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    click(cx, window, "show-indexes").await;
    click_row(cx, window, "a_1").await;
    wait_for_label(cx, window, "index-details", "a_1, a ↑").await;
    wait_for_label(cx, window, "index-unused", "No query has used").await;
    for id in ["add-index", "hide-index", "drop-index", "confirm-index"] {
        assert!(look(cx, window, |window| window.try_find(id).is_none()));
    }
    runtime.block_on(async { db.drop().await.unwrap() });
}

#[gpui_kit::test]
async fn pipelines_can_be_run_and_looked_into(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_pipeline_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let people = (0..5).map(|i| doc! { "_id": i, "a": i % 2 });
        db.collection("people").insert_many(people).await.unwrap();
        db
    });
    let made = || {
        let made = db.collection::<Document>("made");
        runtime.block_on(async { made.count_documents(doc! {}).await.unwrap() })
    };
    let window = open(cx, &[&uri, &uri, &uri]);
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    click(cx, window, "show-pipeline").await;

    write_in(cx, window, "pipeline", "[ 5 ]");
    click(cx, window, "run-pipeline").await;
    let why = "Stage 1 must be an object";
    wait_for_label(cx, window, "pipeline-error", why).await;
    let text = "[ { $match: { a: 0 } }, { $group: { _id: '$a', n: { $sum: 1 } } } ]";
    write_in(cx, window, "pipeline", text);
    press(cx, window, "secondary-enter");
    wait_for_label(cx, window, "pipeline-summary", "1 result").await;
    assert!(label(cx, window, "pipeline-error").is_none());
    assert_eq!(first_row(cx, window), "0, 3");
    // A result is no document of the collection, even with the id of one.
    click_row(cx, window, "0, 3").await;
    std::thread::sleep(Duration::from_millis(300));
    cx.run_until_parked();
    assert!(look(cx, window, |window| window
        .try_find("document")
        .is_none()));

    // What goes into a stage, and what comes out.
    assert_eq!(
        label(cx, window, ("stage", 1usize)).unwrap(),
        "Look at stage 2, $group"
    );
    click(cx, window, ("stage", 1usize)).await;
    wait_for_label(cx, window, "stage-in", "In, 3 documents").await;
    wait_for_label(cx, window, "stage-out", "Out, 1 document").await;
    let more = "[ { $set: { b: { $range: [0, 9] } } }, { $unwind: '$b' } ]";
    write_in(cx, window, "pipeline", more);
    click(cx, window, ("stage", 1usize)).await;
    wait_for_label(cx, window, "stage-out", "Out, the first 20 documents").await;
    write_in(cx, window, "pipeline", "[ { $match: { a: 1 } } ]");
    wait_for_label(cx, window, "stage-stale", "The pipeline has changed").await;
    // The pipeline is still there after a look at the documents.
    click(cx, window, "show-documents").await;
    wait_for_summary(cx, window, "Showing 1 to 5 of 5").await;
    click(cx, window, "show-pipeline").await;
    assert!(label(cx, window, ("stage", 0usize)).is_some());

    // A write says where it goes, and waits.
    write_in(cx, window, "pipeline", "[ { $out: 'made' } ]");
    click(cx, window, ("stage", 0usize)).await;
    wait_for_label(
        cx,
        window,
        "stage-out",
        "This stage writes, so it has no preview.",
    )
    .await;
    click(cx, window, "run-pipeline").await;
    let what = format!("This replaces everything in {name}.made with the results.");
    let what: &'static str = what.leak();
    wait_for_label(cx, window, "write-target", what).await;

    // It asks about what was typed, not about what is typed next.
    write_in(cx, window, "pipeline", "[ { $out: 'other' } ]");
    wait_until_gone(cx, window, "write-target").await;
    write_in(cx, window, "pipeline", "[ { $out: 'made' } ]");
    click(cx, window, "run-pipeline").await;
    wait_for_label(cx, window, "write-target", what).await;
    assert_eq!(made(), 0);
    assert!(look(cx, window, |window| window
        .try_find("confirm-target")
        .is_none()));
    click(cx, window, "write-pipeline").await;
    wait_for_label(
        cx,
        window,
        "pipeline-summary",
        "The results were written to",
    )
    .await;
    assert_eq!(made(), 5);

    // Not at all on a read-only connection.
    click(cx, window, "show-connections").await;
    click(cx, window, "ok").await;
    click(cx, window, ("connect", 1usize)).await;
    let database = format!("1/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    click(cx, window, "show-pipeline").await;
    write_in(
        cx,
        window,
        "pipeline",
        "[ { $match: { a: 1 } }, { $out: 'made' } ]",
    );
    click(cx, window, "run-pipeline").await;
    wait_for_label(cx, window, "pipeline-error", "This connection is read-only").await;
    assert_eq!(made(), 5);

    // The name is asked for where the connection wants that, from the keyboard too.
    click(cx, window, "show-connections").await;
    click(cx, window, "ok").await;
    click(cx, window, ("connect", 2usize)).await;
    let database = format!("2/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    click(cx, window, "show-pipeline").await;
    write_in(
        cx,
        window,
        "pipeline",
        "[ { $match: { a: 1 } }, { $out: 'made' } ]",
    );
    click(cx, window, "run-pipeline").await;
    fill(cx, window, "confirm-target", "people").await;
    press(cx, window, "enter");
    std::thread::sleep(Duration::from_millis(500));
    cx.run_until_parked();
    assert_eq!(made(), 5);
    fill(cx, window, "confirm-target", "made").await;
    press(cx, window, "enter");
    wait_for_label(
        cx,
        window,
        "pipeline-summary",
        "The results were written to",
    )
    .await;
    assert_eq!(made(), 2);
    runtime.block_on(async { db.drop().await.unwrap() });
}

#[gpui_kit::test]
async fn a_schema_is_shown_and_rules_can_be_changed(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_schema_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let people = [
            doc! { "_id": 1, "a": "x", "b": 1 },
            doc! { "_id": 2, "a": "y", "b": 1.5 },
            doc! { "_id": 3 },
        ];
        db.collection("people").insert_many(people).await.unwrap();
        db.create_collection("some")
            .view_on("people".to_string())
            .await
            .unwrap();
        db
    });
    let add = |id: i32| {
        let people = db.collection::<Document>("people");
        runtime.block_on(async { people.insert_one(doc! { "_id": id }).await.is_ok() })
    };
    let window = open(cx, &[&uri, &uri]);
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    click(cx, window, "show-schema").await;
    wait_for_label(cx, window, "schema-summary", "3 documents read, 3 fields").await;
    click_row(cx, window, "a, String, 66%, x, y").await;
    click_row(cx, window, "b, Double 50%, Int32 50%, 66%, 1, 1.5").await;

    click(cx, window, "show-rules").await;
    wait_for_label(cx, window, "level-strict", "Every write, chosen").await;
    wait_for_label(cx, window, "action-error", "Reject it, chosen").await;
    let disabled = |cx: &mut TestAppContext, id: &'static str| {
        look(cx, window, |window| window.find(id).disabled()) == Some(true)
    };
    assert!(disabled(cx, "apply-rules"));
    write_in(cx, window, "rules", "{ a: ");
    click(cx, window, "check-rules").await;
    wait_for_label(cx, window, "rules-error", "Line 1").await;
    write_in(cx, window, "rules", "{ a: { $exists: true } }");
    click(cx, window, "check-rules").await;
    let breaks = "1 stored document breaks these rules.";
    wait_for_label(cx, window, "rules-done", breaks).await;
    assert!(add(10));
    // Leaving asks first.
    click(cx, window, "show-documents").await;
    click(cx, window, "cancel").await;
    click(cx, window, "apply-rules").await;
    wait_for_label(cx, window, "rules-done", "The rules were applied.").await;
    assert!(!add(11));
    assert!(disabled(cx, "apply-rules"));

    // Only how strict they are.
    click(cx, window, "level-off").await;
    wait_for_label(cx, window, "level-off", "None, chosen").await;
    click(cx, window, "apply-rules").await;
    wait_for_label(cx, window, "rules-done", "The rules were applied.").await;
    assert!(add(11));

    click(cx, window, "generate-rules").await;
    until(cx, window, 3, |window, _| {
        window.try_find_by_label("Rules").is_some_and(|rules| {
            rules
                .value()
                .is_some_and(|text| text.contains("$jsonSchema"))
        })
    })
    .await;
    click(cx, window, "show-documents").await;
    click(cx, window, "ok").await;
    wait_for_summary(cx, window, "Showing 1 to 3 of 3").await;

    // A view has fields, and no rules of its own.
    click(cx, window, format!("{database}/Views")).await;
    click(cx, window, format!("{database}/Views/some")).await;
    click(cx, window, "show-schema").await;
    wait_for_label(cx, window, "schema-summary", "5 documents read, 3 fields").await;
    assert!(look(cx, window, |window| window
        .try_find("show-rules")
        .is_none()));

    // On a read-only connection they can only be read.
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 1usize)).await;
    let database = format!("1/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    click(cx, window, "show-schema").await;
    click(cx, window, "show-rules").await;
    wait_for_label(cx, window, "level-off", "None, chosen").await;
    for id in ["apply-rules", "generate-rules"] {
        assert!(look(cx, window, |window| window.try_find(id).is_none()));
    }
    assert!(disabled(cx, "level-strict"));

    // Rules that cannot be read cannot be replaced either.
    click(cx, window, "show-documents").await;
    click(cx, window, "show-connections").await;
    let database = format!("0/{name}");
    click(cx, window, format!("{database}/Collections/people")).await;
    runtime.block_on(async { db.drop().await.unwrap() });
    click(cx, window, "show-schema").await;
    click(cx, window, "show-rules").await;
    wait_for_label(cx, window, "rules-error", "There is no collection people.").await;
    assert!(look(cx, window, |window| window
        .try_find("apply-rules")
        .is_none()));
}

#[gpui_kit::test]
async fn users_and_roles_can_be_managed(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_AUTH_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_users_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let client = mongodb::Client::with_uri_str(&uri).await.unwrap();
        client.database(&name)
    });
    let can_sign_in = |password: &str| {
        let host = uri.rsplit('@').next().unwrap();
        let uri = format!("mongodb://ann:{password}@{host}/?authSource={name}");
        runtime.block_on(async {
            let client = mongodb::Client::with_uri_str(uri).await.unwrap();
            let admin = client.database("admin");
            admin.run_command(doc! { "ping": 1 }).await.is_ok()
        })
    };
    let window = open(cx, &[&uri, &uri]);
    click(cx, window, ("connect", 0usize)).await;
    click(cx, window, "0//users").await;
    wait_for_label(cx, window, "access-summary", "1 user").await;

    // A user is made, with roles picked from those there are.
    click(cx, window, "add").await;
    fill(cx, window, "access-name", "ann").await;
    fill(cx, window, "access-database", &name).await;
    fill(cx, window, "password", "fixture-password").await;
    fill(cx, window, "role-database", &name).await;
    click(cx, window, "add-role").await;
    choose(cx, window, "readWrite").await;
    click(cx, window, "add-role").await;
    choose(cx, window, "dbAdmin").await;
    click(cx, window, ("remove-role", 0usize)).await;
    // What is typed is not lost by looking elsewhere.
    click(cx, window, "show-roles").await;
    click(cx, window, "cancel").await;
    click(cx, window, "save-access").await;
    wait_for_label(cx, window, "access-summary", "Saved ann. 2 users").await;
    assert!(can_sign_in("fixture-password"));

    // Found again, and given another password and role.
    fill(cx, window, "access-filter", "dbadmin on mqlens_desktop").await;
    wait_for_label(cx, window, "access-summary", "Saved ann. 1 of 2 users").await;
    let row = format!("ann, {name}, dbAdmin on {name}, SCRAM-SHA-1, SCRAM-SHA-256");
    let row: &'static str = row.leak();
    click_row(cx, window, row).await;
    wait_for(cx, window, "password").await;
    let disabled = |cx: &mut TestAppContext, id: &'static str| {
        look(cx, window, |window| window.find(id).disabled()) == Some(true)
    };
    assert!(disabled(cx, "save-access"));
    // Nobody can be renamed.
    fill(cx, window, "access-name", "bo").await;
    assert!(disabled(cx, "save-access"));
    fill(cx, window, "password", "another-fixture").await;
    let shown = look(cx, window, |window| {
        let elements = window.elements();
        elements.iter().any(|e| {
            [e.label(), e.value()]
                .into_iter()
                .flatten()
                .any(|text| text.contains("another-fixture"))
        })
    });
    assert!(!shown, "the password can be read");
    click(cx, window, "save-access").await;
    wait_for_label(cx, window, "access-summary", "Saved ann. 1 of 2 users").await;
    assert!(!can_sign_in("fixture-password") && can_sign_in("another-fixture"));
    fill(cx, window, "access-filter", "").await;

    // A role made here, which a user can then be given.
    click(cx, window, "show-roles").await;
    wait_for_label(cx, window, "access-summary", "No roles made here").await;
    click(cx, window, "add").await;
    fill(cx, window, "access-name", "clerk").await;
    fill(cx, window, "access-database", &name).await;
    write_in(cx, window, "role-text", "{ roles: ['nobody'] }");
    click(cx, window, "save-access").await;
    wait_for_label(cx, window, "access-error", "The server refused this").await;
    write_in(cx, window, "role-text", "{ roles: ['read'] }");
    click(cx, window, "save-access").await;
    wait_for_label(cx, window, "access-summary", "Saved clerk. 1 role").await;
    click(cx, window, "show-users").await;
    click_row(cx, window, row).await;
    fill(cx, window, "role-database", &name).await;
    click(cx, window, "add-role").await;
    choose(cx, window, "clerk").await;
    click(cx, window, "save-access").await;
    wait_for_label(cx, window, "access-summary", "Saved ann. 2 users").await;
    click(cx, window, "show-roles").await;
    let clerk = format!("clerk, {name}, read on {name}, 1 user");
    click_row(cx, window, clerk.leak()).await;

    // Dropping waits for the name.
    wait_for(cx, window, "drop-access").await;
    assert!(disabled(cx, "drop-access"));
    fill(cx, window, "confirm-access", "clerk").await;
    click(cx, window, "drop-access").await;
    wait_for_label(cx, window, "access-summary", "Dropped clerk. No roles").await;

    // On a read-only connection they can only be looked at.
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 1usize)).await;
    click(cx, window, "1//users").await;
    click_row(cx, window, row).await;
    wait_for_label(cx, window, "roles", "dbAdmin on ").await;
    for id in ["add", "save-access", "password", "add-role", "drop-access"] {
        assert!(look(cx, window, |window| window.try_find(id).is_none()));
    }
    runtime.block_on(async {
        db.run_command(doc! { "dropAllUsersFromDatabase": 1 })
            .await
            .unwrap()
    });
}

#[gpui_kit::test]
async fn files_can_be_stored_and_fetched(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_files_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let client = mongodb::Client::with_uri_str(&uri).await.unwrap();
        let db = client.database(&name);
        let date = mongodb::bson::DateTime::from_millis(0);
        let file = doc! { "_id": 1, "filename": "a.txt", "length": 3_i64, "chunkSize": 255, "uploadDate": date };
        db.collection("fs.files").insert_one(file).await.unwrap();
        let data = mongodb::bson::Binary {
            subtype: mongodb::bson::spec::BinarySubtype::Generic,
            bytes: b"abc".to_vec(),
        };
        let chunk = doc! { "files_id": 1, "n": 0, "data": data };
        db.collection("fs.chunks").insert_one(chunk).await.unwrap();
        db
    });
    let folder = std::env::temp_dir().join(&name);
    std::fs::create_dir_all(&folder).unwrap();
    let window = open(cx, &[&uri, &uri]);
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/GridFS buckets")).await;
    click(cx, window, format!("{database}/GridFS buckets/fs")).await;
    wait_for_label(cx, window, "files-summary", "1 file, 3 bytes").await;
    assert!(!tree(cx, window).iter().any(|row| row == "fs.files"));

    // Choosing no file does nothing.
    click(cx, window, "upload").await;
    cx.simulate_path_prompt_response(|_| None);
    cx.run_until_parked();
    assert!(look(cx, window, |window| window
        .try_find("start-upload")
        .is_none()));

    // One that cannot be read does not keep the other from being stored.
    let source = folder.join("b.json");
    std::fs::write(&source, "{}").unwrap();
    let paths = vec![folder.join("gone.png"), source];
    click(cx, window, "upload").await;
    cx.simulate_path_prompt_response(|options| options.multiple.then_some(paths));
    wait_for(cx, window, "start-upload").await;
    write_in(cx, window, "upload-metadata", "{ store: ");
    click(cx, window, "start-upload").await;
    wait_for_label(cx, window, "files-error", "Line 1").await;
    write_in(cx, window, "upload-metadata", "{ store: 'ST-4' }");
    click(cx, window, ("upload-name", 1usize)).await;
    cx.update_window(window, |_, window, cx| {
        window.press("secondary-a", cx);
        window.input("c.json", cx);
    })
    .unwrap();
    click(cx, window, "start-upload").await;
    wait_for_label(
        cx,
        window,
        "files-summary",
        "Uploaded 1 of 2 files. 2 files",
    )
    .await;
    let error = label(cx, window, "files-error").unwrap();
    assert!(error.starts_with("gone.png: "), "{error}");

    // Found by name, looked into and fetched.
    fill(cx, window, "files-filter", "C.J").await;
    wait_for_label(
        cx,
        window,
        "files-summary",
        "Uploaded 1 of 2 files. 1 file, 2 bytes",
    )
    .await;
    click(cx, window, ("row", 0usize)).await;
    until(cx, window, 3, |window, _| {
        window
            .try_find_by_label("About the file")
            .is_some_and(|about| about.value().is_some_and(|text| text.contains("ST-4")))
    })
    .await;
    let target = folder.join("fetched.json");
    let chosen = target.clone();
    click(cx, window, "download").await;
    cx.simulate_new_path_selection(|_| Some(chosen));
    wait_for_label(cx, window, "files-summary", "Downloaded c.json. ").await;
    assert_eq!(std::fs::read(&target).unwrap(), b"{}");

    fill(cx, window, "file-name", "d.json").await;
    fill(cx, window, "files-filter", "").await;
    click(cx, window, "rename-file").await;
    wait_for_label(
        cx,
        window,
        "files-summary",
        "Renamed c.json to d.json. 2 files",
    )
    .await;
    click(cx, window, ("row", 1usize)).await;
    click(cx, window, "delete-file").await;
    click(cx, window, "cancel").await;
    cx.executor().advance_clock(Duration::from_secs(1));
    click(cx, window, "delete-file").await;
    click(cx, window, "ok").await;
    wait_for_label(cx, window, "files-summary", "Deleted d.json. 1 file").await;

    // An upload can be stopped, and leaves nothing.
    let large = folder.join("large.bin");
    let file = std::fs::File::create(&large).unwrap();
    file.set_len(4_000_000_000).unwrap();
    click(cx, window, "upload").await;
    cx.simulate_path_prompt_response(|_| Some(vec![large]));
    click(cx, window, "start-upload").await;
    wait_for_label(cx, window, "files-summary", "Uploading large.bin, ").await;
    click(cx, window, "stop").await;
    wait_for_label(cx, window, "files-summary", "Stopped. 1 file").await;
    let chunks = db.collection::<Document>("fs.chunks");
    let left = || runtime.block_on(async { chunks.count_documents(doc! {}).await.unwrap() });
    let deadline = std::time::Instant::now() + Duration::from_secs(1);
    // Not only until it looks right, for a last piece may be on its way.
    while std::time::Instant::now() < deadline {
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(50));
    }
    assert_eq!(left(), 1);

    // On a read-only connection files can only be fetched.
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 1usize)).await;
    let database = format!("1/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/GridFS buckets")).await;
    click(cx, window, format!("{database}/GridFS buckets/fs")).await;
    click_row(cx, window, "a.txt, 3 bytes, 1970-01-01 00:00 UTC").await;
    wait_for(cx, window, "download").await;
    for id in ["upload", "rename-file", "delete-file"] {
        assert!(look(cx, window, |window| window.try_find(id).is_none()));
    }
    runtime.block_on(async { db.drop().await.unwrap() });
    std::fs::remove_dir_all(&folder).unwrap();
}

#[gpui_kit::test]
async fn changes_show_as_they_happen(cx: &mut TestAppContext) {
    // A replica set of one, with directConnection=true.
    let Ok(uri) = std::env::var("MQLENS_TEST_REPLICA_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_watch_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let client = mongodb::Client::with_uri_str(&uri).await.unwrap();
        client.database(&name)
    });
    let orders = db.collection::<Document>("orders");
    let insert = |id: &str| {
        let document = doc! { "_id": id, "status": "paid" };
        runtime.block_on(async { orders.insert_one(document).await.unwrap() });
    };
    let update = |id: &str, status: &str| {
        let edit = doc! { "$set": { "status": status } };
        runtime.block_on(async { orders.update_one(doc! { "_id": id }, edit).await.unwrap() });
    };
    insert("old");
    let window = open(cx, &["mongodb://127.0.0.1:1", &uri]);
    click(cx, window, ("connect", 1usize)).await;
    let database = format!("1/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}//changes")).await;
    wait_for_label(cx, window, "watch-summary", "Watching. No changes yet").await;

    // The newest comes first, and what is looked at stays.
    insert("ORD-1");
    wait_for_label(cx, window, "watch-summary", "Watching. 1 change").await;
    let row = first_row(cx, window);
    assert!(
        row.contains("Insert") && row.contains("orders") && row.contains("ORD-1"),
        "{row}"
    );
    update("ORD-1", "shipped");
    wait_for_label(cx, window, "watch-summary", "Watching. 2 changes").await;
    click(cx, window, ("row", 0usize)).await;
    let shows = |cx: &mut TestAppContext, name: &'static str, part: &'static str| {
        let mut cx = cx.clone();
        async move {
            until(&mut cx, window, 5, move |window, _| {
                let shown = window.try_find_by_label(name);
                shown.is_some_and(|shown| shown.value().is_some_and(|text| text.contains(part)))
            })
            .await
        }
    };
    shows(cx, "What changed", "updatedFields").await;
    shows(cx, "Document now", "_id: \"ORD-1\"").await;
    insert("ORD-2");
    wait_for_label(cx, window, "watch-summary", "Watching. 3 changes").await;
    assert!(first_row(cx, window).contains("ORD-2"));
    shows(cx, "What changed", "updatedFields").await;
    let selected = look(cx, window, |window| {
        let rows = window.elements();
        let mut rows = rows.iter().filter(|e| e.role() == Some(Role::Row));
        rows.position(|row| row.selected() == Some(true))
    });
    assert_eq!(selected, Some(1));

    // Nothing is missed while it is paused, and nothing is told twice.
    click(cx, window, "pause").await;
    wait_for_label(cx, window, "watch-summary", "Paused. 3 changes").await;
    update("ORD-2", "shipped");
    insert("ORD-3");
    std::thread::sleep(Duration::from_millis(300));
    cx.run_until_parked();
    wait_for_label(cx, window, "watch-summary", "Paused. 3 changes").await;
    click(cx, window, "resume").await;
    wait_for_label(cx, window, "watch-summary", "Watching. 5 changes").await;

    // Only some kinds, then only one collection.
    click(cx, window, ("kind", 0usize)).await;
    wait_for_label(cx, window, "watch-summary", "Watching. 3 changes").await;
    update("ORD-3", "shipped");
    insert("ORD-4");
    wait_for_label(cx, window, "watch-summary", "Watching. 4 changes").await;
    assert!(first_row(cx, window).contains("ORD-4"));
    // The last one is not in the collection that is watched next.
    let other = db.collection::<Document>("other");
    runtime.block_on(async { other.insert_one(doc! { "_id": 1 }).await.unwrap() });
    wait_for_label(cx, window, "watch-summary", "Watching. 5 changes").await;
    click(cx, window, "collection").await;
    choose(cx, window, "orders").await;
    wait_for_label(cx, window, "watch-summary", "Watching. 4 changes").await;
    click(cx, window, "clear").await;
    wait_for_label(cx, window, "watch-summary", "Watching. No changes yet").await;

    // When the collection goes, so does the watch.
    runtime.block_on(async { orders.drop().await.unwrap() });
    wait_for_label(cx, window, "watch-summary", "Stopped. No changes yet").await;
    insert("ORD-5");
    click(cx, window, "resume").await;
    wait_for_label(cx, window, "watch-summary", "Watching. 1 change").await;

    // The whole server.
    click(cx, window, "1//changes").await;
    wait_for_label(cx, window, "watch-summary", "Watching. No changes yet").await;
    runtime.block_on(async { db.drop().await.unwrap() });
    until(cx, window, 5, |window, _| {
        let rows = window.elements();
        rows.iter().any(|row| {
            let label = row.label();
            row.role() == Some(Role::Row)
                && label.is_some_and(|label| label.contains("Drop database"))
        })
    })
    .await;
}

#[gpui_kit::test]
async fn a_server_that_cannot_be_watched_says_why(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let window = open(cx, &[&uri]);
    click(cx, window, ("connect", 0usize)).await;
    click(cx, window, "0//changes").await;
    wait_for_label(
        cx,
        window,
        "watch-error",
        "Changes can only be watched on a replica set",
    )
    .await;
    wait_for_label(cx, window, "watch-summary", "Stopped. No changes yet").await;
}

#[gpui_kit::test]
async fn a_server_can_be_monitored(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };

    let name = format!("mqlens_a_desktop_monitor_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let one = doc! { "_id": 1 };
        db.collection("slow").insert_one(one).await.unwrap();
        db
    });
    let slow = || {
        let slow = db.collection::<Document>("slow");
        let ask = doc! { "$where": "sleep(30000) || true" };
        runtime.spawn(async move { slow.find_one(ask).await })
    };
    let window = open(cx, &[&uri, &uri]);
    click(cx, window, ("connect", 0usize)).await;
    click(cx, window, "0//monitor").await;
    wait_for_label(cx, window, "monitor-summary", "MongoDB ").await;
    wait_for(cx, window, "card-operations").await;
    // The rates come with the second look, after a while.
    assert!(
        label(cx, window, "card-operations")
            .unwrap()
            .ends_with("Not known yet")
    );
    cx.executor().advance_clock(Duration::from_secs(6));
    until(cx, window, 5, |window, _| {
        let card = window.try_find("card-operations").unwrap();
        card.label().unwrap().contains(" a second")
    })
    .await;
    assert!(
        label(cx, window, "card-connections")
            .unwrap()
            .contains(" of ")
    );

    // One operation is found, looked into and stopped.
    let running = slow();
    click(cx, window, "show-operations").await;
    fill(
        cx,
        window,
        "operations-filter",
        &format!("{name}.SLOW").to_uppercase(),
    )
    .await;
    let found = |cx: &mut TestAppContext| {
        label(cx, window, "monitor-summary").is_some_and(|label| label.starts_with("1 operation"))
    };
    for _ in 0..50 {
        if found(cx) {
            break;
        }
        click(cx, window, "refresh").await;
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
    }
    let row = first_row(cx, window);
    assert!(
        row.contains(&format!("{name}.slow")) && row.contains("Find"),
        "{row}"
    );
    click(cx, window, ("row", 0usize)).await;
    click(cx, window, "stop-operation").await;
    click(cx, window, "cancel").await;
    cx.executor().advance_clock(Duration::from_secs(1));
    assert!(!running.is_finished());
    click(cx, window, "stop-operation").await;
    click(cx, window, "ok").await;
    assert!(runtime.block_on(running).unwrap().is_err());
    // It is gone, and so is the button, but not what was looked at.
    for _ in 0..50 {
        if !found(cx) {
            break;
        }
        click(cx, window, "refresh").await;
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
    }
    wait_for_label(cx, window, "monitor-summary", "No operations").await;
    wait_for_label(cx, window, "operation-over", "This operation is over.").await;
    assert!(look(cx, window, |window| window
        .try_find("stop-operation")
        .is_none()));

    click(cx, window, "show-cluster").await;
    wait_for_label(cx, window, "monitor-summary", "This server stands alone.").await;

    // The profiler keeps what is slow, or everything. A database made since
    // the connection was opened is there too.
    let later = db.client().database(&format!("{name}_later"));
    runtime.block_on(async {
        let one = doc! { "_id": 1 };
        later.collection("slow").insert_one(one).await.unwrap();
    });
    click(cx, window, "show-profiler").await;
    click(cx, window, "profiled-database").await;
    choose(cx, window, later.name().to_string().leak()).await;
    wait_for_label(cx, window, "monitor-summary", "The profiler is off. ").await;
    runtime.block_on(async { later.drop().await.unwrap() });
    click(cx, window, "profiled-database").await;
    choose(cx, window, name.clone().leak()).await;
    wait_for_label(cx, window, "monitor-summary", "The profiler is off. ").await;
    fill(cx, window, "slow-limit", "x").await;
    click(cx, window, ("level", 2usize)).await;
    wait_for_label(
        cx,
        window,
        "monitor-error",
        "Type a number of milliseconds.",
    )
    .await;
    fill(cx, window, "slow-limit", "100").await;
    click(cx, window, ("level", 2usize)).await;
    wait_for_label(
        cx,
        window,
        "monitor-summary",
        "The profiler keeps everything. ",
    )
    .await;
    runtime.block_on(async {
        let slow = db.collection::<Document>("slow");
        slow.find_one(doc! { "unusual": 5 }).await.unwrap();
    });
    click(cx, window, "refresh").await;
    click_row(cx, window, "Find").await;
    until(cx, window, 3, |window, _| {
        let shown = window.try_find_by_label("The slowest one");
        shown.is_some_and(|shown| {
            shown
                .value()
                .is_some_and(|text| text.contains("unusual: 5"))
        })
    })
    .await;
    click(cx, window, ("level", 0usize)).await;
    wait_for_label(cx, window, "monitor-summary", "The profiler is off. ").await;

    // On a read-only connection it can only be looked at.
    let running = slow();
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 1usize)).await;
    click(cx, window, "1//monitor").await;
    click(cx, window, "show-operations").await;
    fill(cx, window, "operations-filter", &name).await;
    for _ in 0..50 {
        if found(cx) {
            break;
        }
        click(cx, window, "refresh").await;
        cx.run_until_parked();
        std::thread::sleep(Duration::from_millis(100));
        cx.run_until_parked();
    }
    click(cx, window, ("row", 0usize)).await;
    wait_for(cx, window, "operation-text").await;
    assert!(look(cx, window, |window| window
        .try_find("stop-operation")
        .is_none()));
    click(cx, window, "show-profiler").await;
    click(cx, window, "profiled-database").await;
    choose(cx, window, name.clone().leak()).await;
    wait_for_label(cx, window, "monitor-summary", "The profiler is off. ").await;
    assert!(look(cx, window, |window| window
        .try_find(("level", 0usize))
        .is_none()));
    runtime.block_on(async {
        let ask = doc! { "currentOp": 1, "ns": format!("{name}.slow") };
        let admin = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database("admin");
        let running = admin.run_command(ask).await.unwrap();
        for operation in running.get_array("inprog").unwrap() {
            let id = operation.as_document().unwrap().get("opid").unwrap();
            admin
                .run_command(doc! { "killOp": 1, "op": id.clone() })
                .await
                .unwrap();
        }
        db.drop().await.unwrap();
    });
    drop(running);
}

#[gpui_kit::test]
async fn the_members_of_a_replica_set_are_listed(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_REPLICA_URI") else {
        return;
    };
    let window = open(cx, &[&uri]);
    click(cx, window, ("connect", 0usize)).await;
    click(cx, window, "0//monitor").await;
    click(cx, window, "show-cluster").await;
    wait_for_label(cx, window, "monitor-summary", "rs0, 1 member").await;
    let row = first_row(cx, window);
    assert!(
        row.contains("localhost:27017") && row.contains("Primary"),
        "{row}"
    );
}

/// Opens the menu of a tree row and chooses from it.
async fn choose_for(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    row: &str,
    item: &'static str,
) {
    open_menu(cx, window, row).await;
    choose(cx, window, item).await;
}

async fn open_menu(cx: &mut TestAppContext, window: AnyWindowHandle, row: &str) {
    // A closed dialog takes a moment to go.
    cx.executor().advance_clock(Duration::from_secs(1));
    let row = row.to_string();
    wait_for(cx, window, row.clone()).await;
    cx.update_window(window, |_, window, cx| window.right_click(row, cx))
        .unwrap();
}

async fn wait_until_gone(
    cx: &mut TestAppContext,
    window: AnyWindowHandle,
    id: impl Into<ElementId>,
) {
    let id = id.into();
    until(cx, window, 3, move |window, _| {
        window.try_find(id.clone()).is_none()
    })
    .await;
}

#[gpui_kit::test]
async fn collections_and_databases_can_be_made_renamed_and_dropped(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_shape_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = runtime
        .block_on(mongodb::Client::with_uri_str(&uri))
        .unwrap();
    let db = client.database(&name);
    let insert = |collection: &str| {
        let work = db.collection(collection);
        runtime
            .block_on(async { work.insert_one(doc! { "_id": 1, "a": 1 }).await })
            .unwrap();
    };
    let window = open(cx, &[&uri, &uri, &uri]);
    click(cx, window, ("connect", 0usize)).await;
    wait_for(cx, window, "0//monitor").await;

    // A database comes with its first collection, which opens.
    choose_for(cx, window, "0", "New database").await;
    fill(cx, window, "change-database", &name).await;
    fill(cx, window, "change-name", "orders").await;
    click(cx, window, "apply-change").await;
    let at = |part: &str| format!("0/{name}/{part}");
    wait_for(cx, window, at("Collections/orders")).await;
    wait_for_label(cx, window, "documents", "Documents in ").await;
    insert("orders");

    // A collection of a fixed size.
    choose_for(cx, window, &format!("0/{name}"), "New collection").await;
    fill(cx, window, "change-name", "orders").await;
    click(cx, window, "apply-change").await;
    wait_for(cx, window, "change-error").await;
    let taken = label(cx, window, "change-error").unwrap();
    assert_eq!(taken, format!("{name} already has orders."));
    fill(cx, window, "change-name", "log").await;
    click(cx, window, ("kind", 2usize)).await;
    fill(cx, window, "change-size", "x").await;
    click(cx, window, "apply-change").await;
    wait_for_label(cx, window, "change-error", "Type a size in MB.").await;
    fill(cx, window, "change-size", "2").await;
    click(cx, window, "apply-change").await;
    wait_for(cx, window, at("Collections/log")).await;
    let stats = db.run_command(doc! { "collStats": "log" });
    let stats = runtime.block_on(async { stats.await }).unwrap();
    assert_eq!(stats.get("maxSize").unwrap().to_string(), "2097152");

    // What others make is there after reading again.
    insert("customers");
    choose_for(cx, window, &format!("0/{name}"), "Read again").await;
    wait_for(cx, window, at("Collections/customers")).await;

    // A view of a collection.
    choose_for(cx, window, &at("Collections/orders"), "New view").await;
    fill(cx, window, "change-name", "first").await;
    write_in(cx, window, "change-pipeline", "[{ $match: { a: 1 } }]");
    click(cx, window, "apply-change").await;
    click(cx, window, at("Views/first")).await;
    wait_for_first_row(cx, window, "1, 1").await;

    // So does a pipeline become one.
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until_gone(cx, window, "change-name").await;
    click(cx, window, at("Collections/orders")).await;
    click(cx, window, "show-pipeline").await;
    write_in(cx, window, "pipeline", "[{ $match: { a: 2 } }]");
    click(cx, window, "save-view").await;
    fill(cx, window, "change-name", "second").await;
    click(cx, window, "apply-change").await;
    wait_for(cx, window, at("Views/second")).await;
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until_gone(cx, window, "change-name").await;
    let views = doc! { "find": "system.views", "filter": { "_id": format!("{name}.second") } };
    let views = runtime
        .block_on(async { db.run_command(views).await })
        .unwrap();
    assert!(
        views.to_string().contains(r#"{ "$match": { "a": 2 } }"#),
        "{views}"
    );

    // That pipeline is still on show, and would go with its collection.
    choose_for(cx, window, &at("Collections/customers"), "Drop collection").await;
    wait_for(cx, window, "change-held").await;
    assert!(look(cx, window, |window| window
        .try_find("change-unsaved")
        .is_none()));
    click(cx, window, "cancel-change").await;
    choose_for(cx, window, &at("Collections/orders"), "Drop collection").await;
    wait_for(cx, window, "change-unsaved").await;
    click(cx, window, "cancel-change").await;
    cx.executor().advance_clock(Duration::from_secs(1));
    cx.run_until_parked();
    write_in(cx, window, "pipeline", "[\n  { $match: {  } }\n]");

    // What is on show goes by its new name.
    choose_for(cx, window, &at("Collections/orders"), "Rename").await;
    fill(cx, window, "change-name", "log").await;
    click(cx, window, "apply-change").await;
    wait_for_label(cx, window, "change-error", "The server refused this: ").await;
    fill(cx, window, "change-name", "sales").await;
    press(cx, window, "enter");
    wait_for(cx, window, at("Collections/sales")).await;
    wait_until_gone(cx, window, at("Collections/orders")).await;
    until(cx, window, 3, |window, _| {
        let shown = window.try_find("documents");
        shown.is_some_and(|shown| shown.label().unwrap().ends_with(".sales"))
    })
    .await;

    // Dropping says what goes, and takes it off the screen.
    choose_for(cx, window, &at("Collections/sales"), "Drop collection").await;
    wait_for_label(
        cx,
        window,
        "change-held",
        "It holds 1 document and 1 index.",
    )
    .await;
    click(cx, window, "cancel-change").await;
    cx.executor().advance_clock(Duration::from_secs(1));
    wait_until_gone(cx, window, "change-held").await;
    assert!(look(cx, window, |window| window
        .try_find("documents")
        .is_some()));
    choose_for(cx, window, &at("Collections/sales"), "Drop collection").await;
    click(cx, window, "apply-change").await;
    wait_until_gone(cx, window, at("Collections/sales")).await;
    assert!(look(cx, window, |window| window
        .try_find("documents")
        .is_none()));

    choose_for(cx, window, &at("Views/first"), "Drop view").await;
    click(cx, window, "apply-change").await;
    wait_until_gone(cx, window, at("Views/first")).await;
    choose_for(cx, window, &at("Views/second"), "Drop view").await;
    click(cx, window, "apply-change").await;
    wait_until_gone(cx, window, at("Views")).await;

    insert("fs.files");
    insert("fs.chunks");
    choose_for(cx, window, &format!("0/{name}"), "Read again").await;
    let bucket = at("GridFS buckets/fs");
    click(cx, window, at("GridFS buckets")).await;
    choose_for(cx, window, &bucket, "Drop bucket").await;
    click(cx, window, "apply-change").await;
    wait_until_gone(cx, window, bucket.clone()).await;

    // A database, too.
    let new = format!("{name}_new");
    choose_for(cx, window, &format!("0/{name}"), "Rename").await;
    fill(cx, window, "change-name", &new).await;
    click(cx, window, "apply-change").await;
    wait_for(cx, window, format!("0/{new}/Collections/customers")).await;
    wait_until_gone(cx, window, format!("0/{name}")).await;

    // A read-only connection only looks.
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 1usize)).await;
    open_menu(cx, window, &format!("1/{new}")).await;
    let items = look(cx, window, |window| {
        let items = window.find_all_by_role(Role::MenuItem);
        let names = items.iter().filter_map(|item| item.label());
        names.map(str::to_string).collect::<Vec<_>>()
    });
    assert_eq!(items, ["Read again", "Copy to", "Dump"]);
    press(cx, window, "escape");

    // A careful one asks for the name.
    click(cx, window, ("connect", 2usize)).await;
    choose_for(cx, window, "2/admin", "New collection").await;
    click(cx, window, "cancel-change").await;
    choose_for(cx, window, &format!("2/{new}"), "Drop database").await;
    wait_for_label(
        cx,
        window,
        "change-held",
        "It holds 2 collections with 1 document.",
    )
    .await;
    fill(cx, window, "confirm-change", &name).await;
    click_in_vain(cx, window, "apply-change").await;
    press(cx, window, "enter");
    cx.run_until_parked();
    let databases = || runtime.block_on(async { client.list_database_names().await.unwrap() });
    assert!(databases().contains(&new));
    fill(cx, window, "confirm-change", &new).await;
    click(cx, window, "apply-change").await;
    wait_until_gone(cx, window, format!("2/{new}")).await;
    assert!(!databases().contains(&new));
}

#[gpui_kit::test]
async fn documents_can_be_exported_in_the_background(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_export_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = runtime
        .block_on(mongodb::Client::with_uri_str(&uri))
        .unwrap();
    let db = client.database(&name);
    let orders = db.collection("orders");
    let add = orders.insert_many([
        doc! { "_id": 1, "who": "Ada", "to": { "city": "Bern" }, "n": 5 },
        doc! { "_id": 2, "who": "Bo, Jr", "to": { "city": "Oslo" }, "n": null },
        doc! { "_id": 3, "who": "Cy", "n": 7 },
    ]);
    runtime.block_on(async { add.await }).unwrap();
    let folder = std::env::temp_dir().join(&name);
    std::fs::create_dir_all(&folder).unwrap();
    let file = |name: &str| folder.join(name);
    let read = |name: &str| std::fs::read_to_string(folder.join(name)).unwrap();
    async fn wait_for_preview(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        text: &'static str,
    ) {
        until(cx, window, 6, move |window, _| {
            let preview = window.try_find_by_label("Preview");
            preview.is_some_and(|preview| preview.value().is_some_and(|value| value == text))
        })
        .await;
    }

    // Reading is all it does, so a read-only connection can.
    let window = open(cx, &["mongodb://127.0.0.1:1", &uri]);
    click(cx, window, ("connect", 1usize)).await;
    click(cx, window, format!("1/{name}")).await;
    let orders = format!("1/{name}/Collections/orders");
    choose_for(cx, window, &orders, "Export").await;
    let all = "_id,who,to,n\n1,Ada,\"{\"\"city\"\":\"\"Bern\"\"}\",5\n2,\"Bo, Jr\",\"{\"\"city\"\":\"\"Oslo\"\"}\",\n3,Cy,,7\n";
    wait_for_preview(cx, window, all).await;
    wait_for_label(
        cx,
        window,
        ("what", 0usize),
        "Whole collection, 3 documents",
    )
    .await;

    // Some fields, one of them inside another, with other marks.
    for (field, label) in [(0usize, "_id"), (2, "to"), (3, "to.city"), (4, "n")] {
        assert_eq!(
            look(cx, window, |window| window
                .find(("field", field))
                .label()
                .unwrap()
                .to_string()),
            label
        );
    }
    click(cx, window, ("field", 0usize)).await;
    click(cx, window, ("field", 2usize)).await;
    click(cx, window, ("field", 3usize)).await;
    click(cx, window, "export-nulls").await;
    click(cx, window, "export-separator").await;
    choose(cx, window, "Semicolon").await;
    let some = "who;to.city;n\nAda;Bern;5\nBo, Jr;Oslo;null\nCy;null;7\n";
    wait_for_preview(cx, window, some).await;

    fill(cx, window, "export-path", "orders.csv").await;
    click(cx, window, "start-export").await;
    wait_for_label(cx, window, "export-error", "Type the whole path").await;
    click(cx, window, "export-browse").await;
    let chosen = file("orders.csv");
    cx.simulate_new_path_selection(|_| Some(chosen));
    cx.run_until_parked();
    click(cx, window, "start-export").await;
    wait_for_label(cx, window, "export-status", "3 documents are in ").await;
    assert_eq!(read("orders.csv"), some);

    // What is there is not replaced without asking.
    std::fs::write(file("orders.csv"), "mine").unwrap();
    click(cx, window, "start-export").await;
    click(cx, window, "cancel").await;
    cx.executor().advance_clock(Duration::from_secs(1));
    assert_eq!(read("orders.csv"), "mine");
    click(cx, window, "start-export").await;
    click(cx, window, "ok").await;
    wait_for_label(cx, window, "export-status", "3 documents are in ").await;
    assert_eq!(read("orders.csv"), some);
    cx.executor().advance_clock(Duration::from_secs(1));

    // The name goes with the kind of file.
    click(cx, window, "export-format").await;
    choose(cx, window, "JSON, a document on each line").await;
    click(cx, window, "fields-all").await;
    click(cx, window, "export-exact").await;
    click(cx, window, "start-export").await;
    wait_for_label(cx, window, "export-status", "3 documents are in ").await;
    let first = "{\"_id\":{\"$numberInt\":\"1\"},\"who\":\"Ada\"";
    assert!(
        read("orders.ndjson").starts_with(first),
        "{}",
        read("orders.ndjson")
    );

    // What a query finds, and what is on the page.
    click(cx, window, "close-export").await;
    write_in(cx, window, "filter", "{ _id: { $gt: 1 } }");
    click(cx, window, "run").await;
    wait_for_summary(cx, window, "Showing 1 to 2 of 2").await;
    click(cx, window, "show-export").await;
    wait_for_label(
        cx,
        window,
        ("what", 1usize),
        "Everything the query matches, 2 documents",
    )
    .await;
    for (ix, start) in [
        "Current results, 2 documents",
        "",
        "Whole collection, 3 documents",
    ]
    .iter()
    .enumerate()
    {
        wait_for_label(cx, window, ("what", ix), start).await;
    }
    fill(
        cx,
        window,
        "export-path",
        &file("one.csv").to_string_lossy(),
    )
    .await;
    fill(cx, window, "export-most", "1").await;
    click(cx, window, "start-export").await;
    wait_for_label(cx, window, "export-status", "1 document is in ").await;
    assert_eq!(read("one.csv").lines().count(), 2);
    click(cx, window, ("what", 0usize)).await;
    fill(
        cx,
        window,
        "export-path",
        &file("page.csv").to_string_lossy(),
    )
    .await;
    click(cx, window, "start-export").await;
    wait_for_label(cx, window, "export-status", "2 documents are in ").await;
    assert_eq!(read("page.csv").lines().count(), 3);
    click(cx, window, "close-export").await;

    // What a pipeline gives. It goes on elsewhere, until it is stopped.
    click(cx, window, "show-pipeline").await;
    let slow = "[{ $match: { $expr: { $function: { body: 'function() { sleep(1500); return true }', args: [], lang: 'js' } } } }]";
    write_in(cx, window, "pipeline", slow);
    click(cx, window, "export-pipeline").await;
    wait_for_label(
        cx,
        window,
        ("what", 0usize),
        "Everything the pipeline gives",
    )
    .await;
    fill(
        cx,
        window,
        "export-path",
        &file("slow.csv").to_string_lossy(),
    )
    .await;
    click(cx, window, "start-export").await;
    wait_for_label(cx, window, "show-tasks", "Tasks, 1 running").await;
    // The pipeline itself is not kept.
    click(cx, window, "show-connections").await;
    click(cx, window, "ok").await;
    cx.executor().advance_clock(Duration::from_secs(1));
    click(cx, window, "show-tasks").await;
    let running = format!("Export {name}.orders to CSV, Running");
    wait_for_label(cx, window, ("task", 5usize), running.leak()).await;
    // Closing the window would end it.
    assert!(!VisualTestContext::from_window(window, cx).simulate_close());
    click(cx, window, "cancel").await;
    cx.executor().advance_clock(Duration::from_secs(1));
    click(cx, window, ("stop-task", 5usize)).await;
    let stopped = format!("Export {name}.orders to CSV, Stopped");
    wait_for_label(cx, window, ("task", 5usize), stopped.leak()).await;
    assert_eq!(label(cx, window, "show-tasks").unwrap(), "Tasks");
    cx.run_until_parked();
    std::thread::sleep(Duration::from_millis(200));
    assert!(!file("slow.csv").exists());
    assert_eq!(std::fs::read_dir(&folder).unwrap().count(), 4);

    // One that fails says why, also when its form is gone.
    choose_for(cx, window, &orders, "Export").await;
    fill(
        cx,
        window,
        "export-path",
        &file("no").join("x.csv").to_string_lossy(),
    )
    .await;
    click(cx, window, "start-export").await;
    wait_for_label(cx, window, "export-error", "There is no folder ").await;
    click(cx, window, "show-tasks").await;
    wait_for_label(cx, window, ("task-error", 6usize), "There is no folder ").await;
    click(cx, window, "clear-tasks").await;
    wait_until_gone(cx, window, ("task", 0usize)).await;

    runtime.block_on(async { db.drop().await }).unwrap();
    std::fs::remove_dir_all(&folder).unwrap();
}

#[gpui_kit::test]
async fn documents_can_be_imported(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_import_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = runtime
        .block_on(mongodb::Client::with_uri_str(&uri))
        .unwrap();
    let db = client.database(&name);
    let orders = db.collection::<Document>("orders");
    runtime
        .block_on(async { orders.insert_one(doc! { "_id": 1, "name": "Old" }).await })
        .unwrap();
    let folder = std::env::temp_dir().join(&name);
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("some.csv");
    std::fs::write(
        &file,
        "_id;name;price;zip\n1;Ada;49.5;0150\n2;Bo;soon;0151\n3;;7;\n",
    )
    .unwrap();
    let all = |name: &str| {
        let collection = db.collection::<Document>(name);
        runtime.block_on(async {
            let mut found = collection
                .find(doc! {})
                .sort(doc! { "_id": 1 })
                .await
                .unwrap();
            let mut documents = Vec::new();
            while found.advance().await.unwrap() {
                documents.push(found.deserialize_current().unwrap());
            }
            documents
        })
    };

    // A read-only connection has no such thing.
    let window = open(cx, &[&uri, &uri, &uri]);
    click(cx, window, ("connect", 1usize)).await;
    click(cx, window, format!("1/{name}")).await;
    click(cx, window, format!("1/{name}/Collections/orders")).await;
    wait_for_first_row(cx, window, "1, Old").await;
    let gone = look(cx, window, |window| {
        window.try_find("show-import").is_none()
    });
    assert!(gone);

    // The third one asks before documents are replaced.
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 2usize)).await;
    click(cx, window, format!("2/{name}")).await;
    click(cx, window, format!("2/{name}/Collections/orders")).await;
    wait_for_first_row(cx, window, "1, Old").await;
    click(cx, window, "show-import").await;
    wait_for_label(cx, window, "import-note", "Choose a file").await;
    click(cx, window, "import-browse").await;
    let chosen = file.clone();
    cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    wait_for_label(cx, window, "start-import", "Import 3 documents").await;
    assert_eq!(label(cx, window, ("kind", 2usize)).unwrap(), "price, Text");
    assert_eq!(label(cx, window, ("kind", 0usize)).unwrap(), "_id, Number");
    click(cx, window, ("kind", 2usize)).await;
    choose(cx, window, "Number").await;
    let misfit = "Line 3 has \"soon\" in price. It will be imported as text.";
    wait_for_label(cx, window, "import-misfits", misfit).await;

    click(cx, window, ("existing", 1usize)).await;
    let waits = look(cx, window, |window| window.find("start-import").disabled());
    assert_eq!(waits, Some(true));
    fill(cx, window, "import-confirm", "orders").await;
    click(cx, window, "start-import").await;
    let done = "2 documents added, 1 replaced, 1 value kept as text";
    wait_for_label(cx, window, "import-status", done).await;
    assert_eq!(
        all("orders"),
        [
            doc! { "_id": 1i64, "name": "Ada", "price": 49.5, "zip": "0150" },
            doc! { "_id": 2i64, "name": "Bo", "price": "soon", "zip": "0151" },
            doc! { "_id": 3i64, "price": 7i64 },
        ]
    );

    // The same again is there already.
    click(cx, window, ("existing", 0usize)).await;
    click(cx, window, "start-import").await;
    wait_for_label(cx, window, "import-status", "Nothing added, 3 skipped").await;
    click(cx, window, "close-import").await;
    wait_for_first_row(cx, window, "1, Ada, 49.5, 0150").await;

    // What is wrong is said before anything is written.
    choose_for(cx, window, &format!("2/{name}"), "Import").await;
    click(cx, window, ("from", 1usize)).await;
    write_in(cx, window, "import-text", "[{\"_id\": 1},\n 2]");
    let problem = "Line 2: A document has to start with {.";
    wait_for_label(cx, window, "import-error", problem).await;
    write_in(cx, window, "import-text", "[{\"_id\": 1},\n {\"_id\": 2}]");
    wait_for_label(cx, window, "start-import", "Import 2 documents").await;
    let waits = look(cx, window, |window| window.find("start-import").disabled());
    assert_eq!(waits, Some(true));
    fill(cx, window, "import-into", "fresh").await;
    click(cx, window, "start-import").await;
    // Also when nobody waits for it.
    click(cx, window, "show-tasks").await;
    wait_for_label(cx, window, ("task", 2usize), "Import pasted text").await;
    click(cx, window, format!("2/{name}/Collections/fresh")).await;
    assert_eq!(all("fresh"), [doc! { "_id": 1 }, doc! { "_id": 2 }]);

    std::fs::remove_dir_all(&folder).unwrap();
    runtime.block_on(async { db.drop().await }).unwrap();
}

#[gpui_kit::test]
async fn collections_can_be_copied(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_copy_{}", run());
    let other = format!("{name}_two");
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = runtime
        .block_on(mongodb::Client::with_uri_str(&uri))
        .unwrap();
    let (from, to) = (client.database(&name), client.database(&other));
    let count = |db: &mongodb::Database, collection: &str| {
        let work = db.collection::<Document>(collection);
        runtime
            .block_on(async { work.count_documents(doc! {}).await })
            .unwrap()
    };
    let add = |db: &mongodb::Database, collection: &str, ids: std::ops::Range<i32>| {
        let work = db.collection(collection);
        runtime
            .block_on(async { work.insert_many(ids.map(|id| doc! { "_id": id })).await })
            .unwrap();
    };
    add(&from, "notes", 0..2);
    add(&from, "orders", 0..3);
    add(&from, "secret", 0..1);

    // From a read-only connection to the only other one that is open.
    let window = open(cx, &[&uri, &uri, &uri]);
    click(cx, window, ("connect", 1usize)).await;
    wait_for(cx, window, format!("1/{name}")).await;
    choose_for(cx, window, &format!("1/{name}"), "Copy to").await;
    let nowhere = "Connect to where it should go first.";
    wait_for_label(cx, window, "copy-note", nowhere).await;
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 2usize)).await;
    wait_for(cx, window, format!("2/{name}")).await;
    choose_for(cx, window, &format!("1/{name}"), "Copy to").await;
    assert_eq!(label(cx, window, "copy-to").unwrap(), "To, Server 2");
    fill(cx, window, "copy-database", &other).await;
    let row = |ix: usize| ("copy-row", ix);
    wait_for_label(cx, window, row(1), "orders, 3 documents, Creates it").await;
    click(cx, window, ("copied", 2usize)).await;
    wait_for_label(cx, window, row(2), "secret, 1 document, Left out").await;
    wait_for_label(cx, window, "start-copy", "Copy 2 collections").await;
    click(cx, window, "start-copy").await;
    let done = "2 collections copied, 5 documents added";
    wait_for_label(cx, window, "copy-status", done).await;
    assert_eq!((count(&to, "notes"), count(&to, "orders")), (2, 3));
    // The tree has the new database, and the list what is there now.
    wait_for(cx, window, format!("2/{other}")).await;
    let there = "orders, 3 documents, 3 documents there, Adds what is new";
    wait_for_label(cx, window, row(1), there).await;

    // To replace what is there, its name has to be typed.
    add(&to, "orders", 10..20);
    click(cx, window, ("there", 2usize)).await;
    let replaces = "orders, 3 documents, 3 documents there, Replaces it";
    wait_for_label(cx, window, row(1), replaces).await;
    let waits = |cx: &mut TestAppContext| {
        look(cx, window, |window| window.find("start-copy").disabled()) == Some(true)
    };
    assert!(waits(cx));
    fill(cx, window, "copy-confirm", &other).await;
    click(cx, window, "start-copy").await;
    wait_for_label(cx, window, "copy-status", done).await;
    assert_eq!(count(&to, "orders"), 3);
    click(cx, window, "close-copy").await;

    // One collection can get another name, and only some documents.
    click(cx, window, format!("2/{name}")).await;
    let orders = format!("2/{name}/Collections/orders");
    wait_for(cx, window, orders.clone()).await;
    choose_for(cx, window, &orders, "Copy to").await;
    let same = "This is where it comes from. Change the database or the name.";
    wait_for_label(cx, window, "copy-status", same).await;
    assert!(waits(cx));
    fill(cx, window, "copy-name", "late_orders").await;
    fill(cx, window, "copy-filter", "{ _id: ").await;
    wait_for(cx, window, "copy-error").await;
    assert!(waits(cx));
    fill(cx, window, "copy-filter", "{ _id: { $gt: 0 } }").await;
    wait_for_label(cx, window, "start-copy", "Copy 1 collection").await;
    click(cx, window, "start-copy").await;
    let done = "1 collection copied, 2 documents added";
    wait_for_label(cx, window, "copy-status", done).await;
    assert_eq!(count(&from, "late_orders"), 2);
    wait_for(cx, window, format!("2/{name}/Collections/late_orders")).await;

    runtime
        .block_on(async {
            from.drop().await?;
            to.drop().await
        })
        .unwrap();
}

#[gpui_kit::test]
async fn collections_can_be_compared_and_synced(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_a_desktop_compare_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = runtime
        .block_on(mongodb::Client::with_uri_str(&uri))
        .unwrap();
    let db = client.database(&name);
    let add = |collection: &str, documents: Vec<Document>| {
        let work = db.collection(collection);
        runtime
            .block_on(async { work.insert_many(documents).await })
            .unwrap();
    };
    let all = |collection: &str| -> Vec<Document> {
        let work = db.collection::<Document>(collection);
        runtime.block_on(async {
            let mut found = work.find(doc! {}).sort(doc! { "_id": 1 }).await.unwrap();
            let mut all = Vec::new();
            while found.advance().await.unwrap() {
                all.push(found.deserialize_current().unwrap());
            }
            all
        })
    };
    let same = doc! { "_id": 5, "n": 5 };
    let new = vec![
        doc! { "_id": 1, "n": 1 },
        doc! { "_id": 2, "n": 2, "at": 1 },
        doc! { "_id": 3, "n": 3 },
        same.clone(),
    ];
    add("orders", new);
    let old = vec![
        doc! { "_id": 2, "n": 0, "at": 9 },
        doc! { "_id": 4, "n": 4 },
        same.clone(),
    ];
    add("orders_old", old);

    // This one asks before many documents are changed.
    let window = open(cx, &[&uri, &uri, &uri]);
    click(cx, window, ("connect", 2usize)).await;
    click(cx, window, format!("2/{name}")).await;
    let orders = format!("2/{name}/Collections/orders");
    wait_for(cx, window, orders.clone()).await;
    choose_for(cx, window, &orders, "Compare with").await;
    let ours = format!("Source, Server 2, {name}.orders");
    assert_eq!(label(cx, window, "compare-this").unwrap(), ours);
    let choose_one = "Choose the collection to compare with.";
    wait_for_label(cx, window, "compare-status", choose_one).await;
    let disabled = |cx: &mut TestAppContext, id: &'static str| {
        look(cx, window, |window| window.find(id).disabled()) == Some(true)
    };
    assert!(disabled(cx, "start-compare"));
    wait_for(cx, window, "compare-collection").await;
    click(cx, window, "compare-collection").await;
    choose(cx, window, "orders_old").await;
    click(cx, window, "start-compare").await;
    let status = "4 differences, 1 document is the same";
    wait_for_label(cx, window, "compare-status", status).await;
    let row = |ix: usize| ("difference", ix);
    let rows = [
        "1, Only in source, Whole document",
        "2, Changed, n, at",
        "3, Only in source, Whole document",
        "4, Only in target, Whole document",
    ];
    for (ix, expected) in rows.iter().enumerate() {
        assert_eq!(label(cx, window, row(ix)).unwrap(), *expected);
    }
    click(cx, window, ("compare-tab", 1usize)).await;
    assert_eq!(label(cx, window, row(0)).unwrap(), rows[1]);
    assert_eq!(label(cx, window, row(1)), None);
    click(cx, window, row(0)).await;
    let beside = "2, target and source side by side, 2 lines differ";
    wait_for_label(cx, window, "compare-documents", beside).await;
    click(cx, window, ("compare-tab", 0usize)).await;
    click(cx, window, row(1)).await;
    press(cx, window, "down");
    let next = "3, only in source, 4 lines differ";
    wait_for_label(cx, window, "compare-documents", next).await;
    fill(cx, window, "compare-find", "4").await;
    assert_eq!(label(cx, window, row(0)).unwrap(), rows[3]);
    fill(cx, window, "compare-find", "").await;

    // Other rules make another comparison, which has to be confirmed anew.
    fill(cx, window, "sync-confirm", "orders_old").await;
    assert!(!disabled(cx, "start-sync"));
    click(cx, window, "compare-options").await;
    fill(cx, window, "compare-ignore", "at").await;
    let again = "Nothing is written until you sync.";
    wait_for_label(cx, window, "compare-status", again).await;
    fill(cx, window, "compare-key", "none").await;
    click(cx, window, "start-compare").await;
    wait_for_label(cx, window, "compare-error", "Some documents in").await;
    fill(cx, window, "compare-key", "_id").await;
    fill(cx, window, "compare-filter", "{ n: ").await;
    wait_for_label(cx, window, "compare-error", "Only documents matching.").await;
    assert!(disabled(cx, "start-compare"));
    fill(cx, window, "compare-filter", "").await;
    click(cx, window, "start-compare").await;
    wait_for_label(cx, window, "compare-status", status).await;
    assert_eq!(label(cx, window, row(1)).unwrap(), "2, Changed, n");

    // Documents are only deleted when asked to, and the name is typed.
    let sync = "start-sync";
    assert_eq!(label(cx, window, sync).unwrap(), "Sync 3 documents");
    click(cx, window, ("difference-chosen", 0usize)).await;
    assert_eq!(label(cx, window, "compare-documents"), None);
    assert_eq!(label(cx, window, sync).unwrap(), "Sync 2 documents");
    assert!(disabled(cx, sync));
    click(cx, window, "sync-delete").await;
    assert_eq!(label(cx, window, sync).unwrap(), "Sync 2, delete 1");
    fill(cx, window, "sync-confirm", "orders").await;
    assert!(disabled(cx, sync), "that is the source");
    fill(cx, window, "sync-confirm", "orders_old").await;
    click(cx, window, sync).await;
    let done = "1 document inserted, 1 updated, 1 deleted. Compare again to see what is left.";
    wait_for_label(cx, window, "compare-status", done).await;
    let expected = [
        doc! { "_id": 2, "n": 2, "at": 9 },
        doc! { "_id": 3, "n": 3 },
        same.clone(),
    ];
    assert_eq!(all("orders_old"), expected);
    assert!(disabled(cx, sync), "it was done");
    click(cx, window, "start-compare").await;
    let status = "1 difference, 3 documents are the same";
    wait_for_label(cx, window, "compare-status", status).await;

    // The other way around, into a connection that can only be read.
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 1usize)).await;
    wait_for(cx, window, format!("1/{name}")).await;
    choose_for(cx, window, &orders, "Compare with").await;
    wait_for_label(cx, window, "compare-connection", "Connection, Server 1").await;
    wait_for_label(cx, window, "compare-collection", "Collection, orders").await;
    click(cx, window, "start-compare").await;
    let equal = "All 4 documents are the same.";
    wait_for_label(cx, window, "compare-status", equal).await;
    click(cx, window, "compare-collection").await;
    choose(cx, window, "orders_old").await;
    click(cx, window, "start-compare").await;
    // Here nothing is ignored.
    let status = "2 differences, 2 documents are the same";
    wait_for_label(cx, window, "compare-status", status).await;
    let fixed = "Server 1 is read-only, so nothing can be written to it.";
    wait_for_label(cx, window, "sync-note", fixed).await;
    click(cx, window, "compare-swap").await;
    let ours = format!("Target, Server 2, {name}.orders");
    assert_eq!(label(cx, window, "compare-this").unwrap(), ours);
    click(cx, window, "start-compare").await;
    wait_for_label(cx, window, "compare-status", status).await;
    assert_eq!(
        label(cx, window, row(1)).unwrap(),
        rows[3].replace("4", "1")
    );
    assert_eq!(label(cx, window, "sync-note"), None);
    click(cx, window, "close-compare").await;

    runtime.block_on(async { db.drop().await }).unwrap();
}

#[gpui_kit::test]
async fn two_documents_can_be_compared(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_two_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let people = [
            doc! { "_id": 1, "name": "Ada", "city": "Oslo" },
            // The same but for its _id, in another order.
            doc! { "_id": 2, "city": "Oslo", "name": "Ada" },
            doc! { "_id": 3, "name": "Bo", "city": "Oslo", "age": 40 },
        ];
        db.collection("people").insert_many(people).await.unwrap();
        db
    });
    let window = open(cx, &[&uri]);
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    wait_for_summary(cx, window, "Showing 1 to 3 of 3").await;

    // A new document is nowhere yet to be compared.
    click(cx, window, "insert").await;
    wait_for(cx, window, "document").await;
    assert!(look(cx, window, |window| window
        .try_find("compare-document")
        .is_none()));
    click(cx, window, "close-document").await;

    let ada = "{\n  _id: 1,\n  name: \"Ada\",\n  city: \"Oslo\"\n}";
    click(cx, window, ("row", 0usize)).await;
    wait_for_document(cx, window, Some(ada)).await;
    click(cx, window, "compare-document").await;
    let hint = "Open the document to compare this one with.";
    assert_eq!(label(cx, window, "compare-hint").as_deref(), Some(hint));
    // It can be called off.
    click(cx, window, "compare-document").await;
    assert_eq!(label(cx, window, "compare-hint"), None);

    // What is typed stays, and what is stored is compared.
    write_document(cx, window, "{ _id: 1 }");
    click(cx, window, "compare-document").await;
    click(cx, window, ("row", 1usize)).await;
    let same_but_id = "_id: 1 as stored, _id: 2, 1 line differs";
    wait_for_label(cx, window, "compared", same_but_id).await;
    click(cx, window, "compared-inline").await;
    click(cx, window, "compared-next").await;
    click(cx, window, "compared-previous").await;
    click(cx, window, "close-compared").await;
    wait_for_document(cx, window, Some("{ _id: 1 }")).await;
    assert_eq!(label(cx, window, "compare-hint"), None);

    // The next row opens as ever.
    click(cx, window, ("row", 2usize)).await;
    click(cx, window, "ok").await;
    let bo = "{\n  _id: 3,\n  name: \"Bo\",\n  city: \"Oslo\",\n  age: 40\n}";
    wait_for_document(cx, window, Some(bo)).await;
    click(cx, window, "compare-document").await;
    click(cx, window, ("row", 2usize)).await;
    wait_for_label(cx, window, "compared", "_id: 3, _id: 3, no line differs").await;
    click(cx, window, "close-compared").await;

    // One that is gone by then leaves this one open.
    let people = db.collection::<Document>("people");
    runtime.block_on(async { people.delete_one(doc! { "_id": 1 }).await.unwrap() });
    click(cx, window, "compare-document").await;
    click(cx, window, ("row", 0usize)).await;
    wait_for_label(cx, window, "documents-error", "This document was deleted.").await;
    wait_for_document(cx, window, Some(bo)).await;
    runtime.block_on(async { db.drop().await.unwrap() });
}

#[gpui_kit::test]
async fn documents_can_be_generated(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_generate_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let orders = (0..30).map(|n| doc! { "_id": n, "age": n, "place": { "zip": n } });
        db.collection("orders").insert_many(orders).await.unwrap();
        db
    });
    let count = |collection: &str, filter: Document| {
        let collection = db.collection::<Document>(collection);
        runtime.block_on(async { collection.count_documents(filter).await.unwrap() })
    };
    fn preview(cx: &mut TestAppContext, window: AnyWindowHandle) -> String {
        look(cx, window, |window| {
            let editor = window.try_find_by_label("Preview");
            editor.and_then(|editor| editor.value().map(str::to_string))
        })
        .unwrap_or_default()
    }
    fn value(
        cx: &mut TestAppContext,
        window: AnyWindowHandle,
        id: (&'static str, usize),
    ) -> String {
        look(cx, window, |window| {
            window.find(id).value().unwrap_or_default().to_string()
        })
    }
    let window = open(cx, &[&uri]);
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    let orders = format!("{database}/Collections/orders");

    // The fields are those of the documents there.
    choose_for(cx, window, &orders, "Generate").await;
    wait_for_label(cx, window, ("field-kind", 0usize), "Whole number").await;
    assert_eq!(value(cx, window, ("field-name", 0)), "age");
    assert_eq!(value(cx, window, ("field-options", 0)), "0 to 1000");
    assert_eq!(label(cx, window, ("field-kind", 1usize)).unwrap(), "Object");
    assert_eq!(value(cx, window, ("field-name", 2)), "zip");
    fill(cx, window, ("field-options", 0usize), "7 to 7").await;
    let shown = preview(cx, window);
    assert_eq!(
        shown.matches("age: NumberLong(\"7\")").count(),
        3,
        "{shown}"
    );
    assert_eq!(shown.matches("zip: ").count(), 3);

    // Other values, and the same again for a seed.
    click(cx, window, "generate-other").await;
    assert_ne!(preview(cx, window), shown);
    fill(cx, window, "generate-seed", "5").await;
    let seeded = preview(cx, window);
    fill(cx, window, "generate-seed", "6").await;
    assert_ne!(preview(cx, window), seeded);
    fill(cx, window, "generate-seed", "5").await;
    assert_eq!(preview(cx, window), seeded);

    // An object goes with what is in it.
    click(cx, window, ("field-kind", 1usize)).await;
    choose(cx, window, "Email").await;
    let gone = look(cx, window, |window| {
        window.try_find(("field-kind", 2usize)).is_none()
    });
    assert!(gone);
    click(cx, window, ("field-kind", 1usize)).await;
    choose(cx, window, "Object").await;
    click(cx, window, ("field-add", 1usize)).await;
    fill(cx, window, ("field-name", 2usize), "zip").await;
    assert!(preview(cx, window).contains("zip"));
    click(cx, window, ("field-remove", 1usize)).await;
    assert!(!preview(cx, window).contains("zip"));
    click(cx, window, "add-field").await;
    wait_for_label(
        cx,
        window,
        "generate-error",
        "Row 2: This field needs a name.",
    )
    .await;
    let waits = look(cx, window, |window| {
        window.find("start-generate").disabled()
    });
    assert_eq!(waits, Some(true));
    fill(cx, window, ("field-name", 1usize), "tags").await;
    click(cx, window, ("field-kind", 1usize)).await;
    choose(cx, window, "List").await;
    assert_eq!(value(cx, window, ("field-options", 1)), "1 to 3 values");
    fill(cx, window, ("field-options", 1usize), "2").await;
    click(cx, window, ("field-kind", 2usize)).await;
    choose(cx, window, "One of a list").await;
    fill(cx, window, ("field-options", 2usize), "red").await;
    let shown = preview(cx, window);
    assert_eq!(
        shown.matches("tags: [\"red\", \"red\"]").count(),
        3,
        "{shown}"
    );
    click(cx, window, ("field-add", 1usize)).await;
    let error = "Row 3, tags: This field needs a name.";
    wait_for_label(cx, window, "generate-error", error).await;
    click(cx, window, ("field-remove", 3usize)).await;

    // As JSON it is the same, and stays there if a list cannot show it.
    click(cx, window, "generate-as-json").await;
    let template = |cx: &mut TestAppContext| {
        look(cx, window, |window| {
            let editor = window.try_find_by_label("Template");
            editor.and_then(|editor| editor.value().map(str::to_string))
        })
    };
    assert!(template(cx).unwrap().contains("\"$pick\""));
    write_in(
        cx,
        window,
        "generate-template",
        r#"{"a": {"$pick": [{"b": 1}]}}"#,
    );
    assert_eq!(preview(cx, window).matches("a: { b: 1 }").count(), 3);
    click(cx, window, "generate-as-list").await;
    let error = "A list of fields cannot show this template. It works as JSON.";
    wait_for_label(cx, window, "generate-error", error).await;
    write_in(cx, window, "generate-template", r#"{"a": "$emial"}"#);
    wait_for_label(cx, window, "generate-error", "a: unknown generator $emial").await;
    write_in(
        cx,
        window,
        "generate-template",
        r#"{"kind": "new", "n": {"$int": {}}}"#,
    );
    click(cx, window, "generate-as-list").await;
    assert_eq!(value(cx, window, ("field-options", 0)), "new");

    fill(cx, window, "generate-count", "700").await;
    let ready = "Generate 700 documents";
    assert_eq!(label(cx, window, "start-generate").unwrap(), ready);
    click(cx, window, "start-generate").await;
    wait_for_label(cx, window, "generate-status", "700 documents added").await;
    assert_eq!(count("orders", doc! { "kind": "new" }), 700);
    click(cx, window, "close-generate").await;
    wait_for_summary(cx, window, "Showing 1 to 50 of 730").await;

    // And into a collection that is not there yet.
    choose_for(cx, window, &database, "Generate").await;
    wait_for(cx, window, ("field-name", 0usize)).await;
    let waits = look(cx, window, |window| {
        window.find("start-generate").disabled()
    });
    assert_eq!(waits, Some(true));
    fill(cx, window, "generate-into", "people").await;
    let shown = preview(cx, window);
    click(cx, window, "start-generate").await;
    wait_for_label(cx, window, "generate-status", "100 documents added").await;
    // The next ones are others.
    let first = |shown: &str| shown.lines().nth(1).unwrap().to_string();
    assert_ne!(first(&preview(cx, window)), first(&shown));
    let name = first(&shown);
    let name = name.split('"').nth(1).unwrap();
    assert!(count("people", doc! { "name": name }) > 0);
    let named = doc! { "email": { "$regex": "@" }, "createdAt": { "$type": "date" } };
    assert_eq!(count("people", named), 100);
    wait_for(cx, window, format!("{database}/Collections/people")).await;
    runtime.block_on(async { db.drop().await.unwrap() });
}

#[gpui_kit::test]
async fn databases_can_be_dumped_and_restored(cx: &mut TestAppContext) {
    let uri = std::env::var("MQLENS_TEST_MONGO_URI");
    let (Ok(uri), Ok(tools)) = (uri, std::env::var("MQLENS_TEST_TOOLS")) else {
        return;
    };
    let name = format!("mqlens_desktop_dump_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let db = mongodb::Client::with_uri_str(&uri)
            .await
            .unwrap()
            .database(&name);
        let rows = |count: i32| (0..count).map(|n| doc! { "_id": n });
        db.collection("orders").insert_many(rows(3)).await.unwrap();
        db.collection("people").insert_many(rows(2)).await.unwrap();
        db.create_collection("seen")
            .view_on("people".to_string())
            .await
            .unwrap();
        db
    });
    let count = |collection: &str| {
        let collection = db.collection::<Document>(collection);
        runtime.block_on(async { collection.count_documents(doc! {}).await.unwrap() })
    };
    let folder = std::env::temp_dir().join(&name);
    std::fs::create_dir_all(&folder).unwrap();
    let waits = |cx: &mut TestAppContext, window, id: &'static str| {
        look(cx, window, |window| window.find(id).disabled()) == Some(true)
    };

    // The tools are looked for, and can be pointed out.
    let window = open(cx, &[&uri, &uri, &uri]);
    click(cx, window, ("connect", 1usize)).await;
    let database = format!("1/{name}");
    choose_for(cx, window, &database, "Dump").await;
    let missing = "This needs mongodump, which comes with MongoDB's Database Tools.";
    wait_for_label(cx, window, "tool-missing", missing).await;
    click(cx, window, "choose-tools").await;
    let wrong = folder.clone();
    cx.simulate_path_prompt_response(|_| Some(vec![wrong]));
    wait_for_label(cx, window, "tools-error", "There is no working mongodump").await;
    click(cx, window, "choose-tools").await;
    cx.simulate_path_prompt_response(|_| Some(vec![tools.into()]));
    wait_for(cx, window, "dump-browse").await;

    // A read-only connection can be dumped, and has nothing to restore to.
    let file = folder.join("all.archive.gz");
    click(cx, window, "dump-browse").await;
    let chosen = file.clone();
    cx.simulate_new_path_selection(|_| Some(chosen));
    cx.run_until_parked();
    click(cx, window, "start-dump").await;
    wait_for_label(cx, window, "dump-status", "5 documents dumped").await;
    assert!(file.is_file());
    // Not compressed, it has another name.
    click(cx, window, "dump-gzip").await;
    let path = look(cx, window, |window| {
        window
            .find("dump-path")
            .value()
            .unwrap_or_default()
            .to_string()
    });
    assert!(path.ends_with("all.archive"), "{path}");
    click(cx, window, ("dump-as", 1usize)).await;
    click(cx, window, "start-dump").await;
    wait_for_label(cx, window, "dump-status", "5 documents dumped").await;
    assert!(folder.join("all").join(&name).join("orders.bson").is_file());
    click(cx, window, "start-dump").await;
    wait_for_label(cx, window, "dump-error", "There are files in this folder").await;
    click(cx, window, "close-dump").await;
    click(cx, window, database.clone()).await;
    choose_for(
        cx,
        window,
        &format!("{database}/Collections/orders"),
        "Dump",
    )
    .await;
    fill(cx, window, "dump-query", r#"{"_id": 1}"#).await;
    let one = folder.join("one.archive.gz").to_string_lossy().into_owned();
    fill(cx, window, "dump-path", &one).await;
    click(cx, window, "start-dump").await;
    wait_for_label(cx, window, "dump-status", "1 document dumped").await;
    let offered = {
        open_menu(cx, window, "1").await;
        look(cx, window, |window| {
            let elements = window.elements();
            elements.iter().any(|e| e.label() == Some("Restore"))
        })
    };
    assert!(!offered);

    // What is in it can be chosen and named, and what would be lost is told.
    runtime.block_on(async {
        let orders = db.collection::<Document>("orders");
        orders.insert_one(doc! { "_id": 99 }).await.unwrap();
        orders.delete_one(doc! { "_id": 1 }).await.unwrap();
    });
    cx.update_window(window, |_, window, cx| window.press("escape", cx))
        .unwrap();
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 2usize)).await;
    choose_for(cx, window, "2", "Restore").await;
    click(cx, window, "restore-file").await;
    let chosen = file.clone();
    cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    let found = "all.archive.gz, 1 database with 2 collections and 1 view";
    wait_for_label(cx, window, "restore-found", found).await;
    let warning = "3 of them are there already. Their documents stay";
    wait_for_label(cx, window, "restore-warning", warning).await;
    let button = label(cx, window, "start-restore").unwrap();
    assert_eq!(button, "Restore 3");
    // The view, and what is beside the orders.
    click(cx, window, ("restore-pick", 3usize)).await;
    fill(cx, window, ("restore-name", 2usize), "folk").await;
    wait_for_label(cx, window, "restore-warning", "1 of them is there already.").await;
    click(cx, window, "restore-drop").await;
    let warning = format!("1 of them is there and will be dropped first: {name}.orders");
    wait_for_label(cx, window, "restore-warning", warning.leak()).await;
    let button = label(cx, window, "start-restore").unwrap();
    assert_eq!(button, "Drop 1 and restore 2");
    assert!(waits(cx, window, "start-restore"));
    fill(cx, window, "restore-confirm", "Server 2").await;
    click(cx, window, "start-restore").await;
    wait_for_label(cx, window, "restore-status", "5 documents restored").await;
    assert_eq!((count("orders"), count("folk"), count("people")), (3, 2, 2));
    wait_for_label(cx, window, "restore-warning", "2 of them are there").await;

    // Nothing is dropped as long as it is not known what is there.
    fill(cx, window, ("restore-name", 0usize), "a.b").await;
    fill(cx, window, "restore-confirm", "Server 2").await;
    wait_for(cx, window, "restore-error").await;
    assert!(waits(cx, window, "start-restore"));
    fill(cx, window, ("restore-name", 0usize), &name).await;

    // Added to what is there, some are refused.
    click(cx, window, "restore-drop").await;
    click(cx, window, "start-restore").await;
    let refused = "No documents were restored and 5 were refused. The first:";
    wait_for_label(cx, window, "restore-error", refused).await;

    // A whole database goes to another one, from a folder too.
    click(cx, window, "restore-folder").await;
    let chosen = folder.join("all");
    cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    wait_for_label(cx, window, "restore-found", "all, 1 database").await;
    let other = format!("mqlens_a_{}", run());
    fill(cx, window, ("restore-name", 0usize), &other).await;
    wait_until_gone(cx, window, "restore-warning").await;
    click(cx, window, "start-restore").await;
    wait_for_label(cx, window, "restore-status", "5 documents restored").await;
    wait_for(cx, window, format!("2/{other}")).await;
    click(cx, window, ("restore-pick", 0usize)).await;
    assert!(waits(cx, window, "start-restore"));

    click(cx, window, "restore-file").await;
    let wrong = folder.join("wrong.csv");
    std::fs::write(&wrong, "a,b").unwrap();
    cx.simulate_path_prompt_response(|_| Some(vec![wrong]));
    wait_for_label(cx, window, "restore-error", "This file is not an archive").await;
    // The path can be typed as well, and what was found before is gone.
    let typed = file.to_string_lossy().into_owned();
    fill(cx, window, "restore-path", &typed).await;
    wait_for_label(cx, window, "restore-found", "all.archive.gz, 1 database").await;
    fill(cx, window, "restore-path", "").await;
    wait_until_gone(cx, window, "restore-found").await;
    assert!(waits(cx, window, "start-restore"));
    runtime.block_on(async {
        let client = db.client();
        client.database(&other).drop().await.unwrap();
        db.drop().await.unwrap();
    });
    std::fs::remove_dir_all(&folder).unwrap();
}

#[gpui_kit::test]
async fn connections_can_be_exported(cx: &mut TestAppContext) {
    let window = open(
        cx,
        &[
            "mongodb://ada:s3cret@one:27017/?appName=x",
            "mongodb://two:27017/",
            "mongodb+srv://nowhere.invalid/",
        ],
    );
    let copied = |cx: &mut TestAppContext| {
        let item = cx.read_from_clipboard().unwrap();
        item.text().unwrap_or_default()
    };
    let waits = |cx: &mut TestAppContext, id: &'static str| {
        look(cx, window, |window| window.find(id).disabled()) == Some(true)
    };
    click(cx, window, "export-connections").await;
    wait_for_label(
        cx,
        window,
        "share-status",
        "3 connections, without passwords",
    )
    .await;
    click(cx, window, "share-copy").await;
    let text = copied(cx);
    let all: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(all["connections"][0]["name"], "Server 0");
    assert_eq!(all["connections"].as_array().unwrap().len(), 3);
    assert!(!text.contains("s3cret"), "{text}");

    // Names that need DNS can be looked up, which may fail.
    click(cx, window, "share-hosts").await;
    wait_for_label(cx, window, "share-error", "Server 2: ").await;
    assert!(waits(cx, "share-copy") && waits(cx, "share-save"));
    click(cx, window, ("share-pick", 2usize)).await;
    wait_for_label(cx, window, "share-status", "2 connections").await;

    // One alone is only its address.
    click(cx, window, ("share-pick", 1usize)).await;
    click(cx, window, "share-passwords").await;
    wait_for_label(
        cx,
        window,
        "share-status",
        "1 connection, with its password",
    )
    .await;
    click(cx, window, "share-copy").await;
    assert_eq!(copied(cx), "mongodb://ada:s3cret@one:27017/?appName=x");
    click(cx, window, "share-settings").await;
    click(cx, window, "share-copy").await;
    assert_eq!(copied(cx), "mongodb://ada:s3cret@one:27017/");

    let folder = std::env::temp_dir().join(format!("mqlens_share_{}", run()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("one.txt");
    click(cx, window, "share-save").await;
    let chosen = file.clone();
    cx.simulate_new_path_selection(|_| Some(chosen));
    wait_for_label(cx, window, "share-status", "Saved to one.txt").await;
    let saved = std::fs::read_to_string(&file).unwrap();
    assert_eq!(saved, "mongodb://ada:s3cret@one:27017/\n");
    std::fs::remove_dir_all(&folder).unwrap();

    click(cx, window, "share-all").await;
    wait_for_label(cx, window, "share-error", "Server 2: ").await;
    click(cx, window, "share-all").await;
    wait_for_label(cx, window, "share-status", "Choose a connection").await;
    assert!(waits(cx, "share-copy"));
    click(cx, window, "close-share").await;
    wait_for(cx, window, "export-connections").await;
}

#[gpui_kit::test]
async fn a_script_does_not_outlive_the_app(cx: &mut TestAppContext) {
    let uri = std::env::var("MQLENS_TEST_MONGO_URI");
    let (Ok(uri), Ok(program)) = (uri, std::env::var("MQLENS_TEST_MONGOSH")) else {
        return;
    };
    let name = format!("mqlens_desktop_quit_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let client = mongodb::Client::with_uri_str(&uri).await.unwrap();
        let db = client.database(&name);
        let beat = doc! { "_id": 1, "n": 0 };
        db.collection("beats").insert_one(beat).await.unwrap();
        db
    });
    let beats = || {
        std::thread::sleep(Duration::from_millis(400));
        runtime.block_on(async {
            let beat = db.collection::<Document>("beats").find_one(doc! {}).await;
            beat.unwrap().unwrap().get_i32("n").unwrap()
        })
    };
    let window = open(cx, &[&uri]);
    click(cx, window, ("connect", 0usize)).await;
    choose_for(cx, window, &format!("0/{name}"), "Open shell").await;
    click(cx, window, "choose-tools").await;
    let folder = std::path::Path::new(&program).parent().unwrap().into();
    cx.simulate_path_prompt_response(|_| Some(vec![folder]));
    wait_for_label(cx, window, "shell-status", "Ready").await;
    let script = "while (true) { db.beats.updateOne({}, { $inc: { n: 1 } }) }";
    write_in(cx, window, "shell-script", script);
    click(cx, window, "run-shell").await;
    assert!(beats() < beats());
    cx.quit();
    beats();
    assert_eq!(beats(), beats());
    runtime.block_on(async { db.drop().await.unwrap() });
}

#[gpui_kit::test]
async fn scripts_run_in_a_shell(cx: &mut TestAppContext) {
    let uri = std::env::var("MQLENS_TEST_MONGO_URI");
    let (Ok(uri), Ok(program)) = (uri, std::env::var("MQLENS_TEST_MONGOSH")) else {
        return;
    };
    let name = format!("mqlens_desktop_shell_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let client = mongodb::Client::with_uri_str(&uri).await.unwrap();
        let db = client.database(&name);
        let rows = (0..3).map(|n| doc! { "_id": n });
        db.collection("orders").insert_many(rows).await.unwrap();
        db
    });
    let console = |cx: &mut TestAppContext, window| {
        look(cx, window, |window| {
            let console = window.find_by_label("What the shell said");
            console.value().unwrap_or_default().to_string()
        })
    };
    let script = |cx: &mut TestAppContext, window| {
        look(cx, window, |window| {
            window.find_by_label("Script").value().unwrap().to_string()
        })
    };

    // A shell could change anything, so a read-only connection has none.
    let window = open(cx, &[&uri, &uri, &uri]);
    click(cx, window, ("connect", 1usize)).await;
    open_menu(cx, window, "1").await;
    assert!(look(cx, window, |window| {
        window.try_find_by_label("Open shell").is_none()
    }));
    press(cx, window, "escape");
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 2usize)).await;
    let database = format!("2/{name}");
    choose_for(cx, window, &database, "Open shell").await;
    let missing = "This needs mongosh, MongoDB's own shell.";
    wait_for_label(cx, window, "tool-missing", missing).await;
    click(cx, window, "choose-tools").await;
    let folder = std::path::Path::new(&program).parent().unwrap().into();
    cx.simulate_path_prompt_response(|_| Some(vec![folder]));
    let ready = "Ready. Nothing asks before a script changes or deletes data.";
    wait_for_label(cx, window, "shell-status", ready).await;

    // What a script ends with is a table, and all it says is kept.
    let both = "db.orders.countDocuments()\ndb.orders.find({ _id: { $gt: 0 } })";
    write_in(cx, window, "shell-script", both);
    click(cx, window, "run-shell").await;
    wait_for_label(cx, window, "shell-status", "Finished in").await;
    wait_for_first_row(cx, window, "1").await;
    wait_for_label(cx, window, "show-results", "Results, 2").await;
    click(cx, window, "show-console").await;
    let first = "> db.orders.countDocuments() …\n3\n";
    assert_eq!(console(cx, window), first);

    // The keys run what is at the cursor, what is selected or all of it.
    let lines = "print('one')\nprint('two')";
    write_in(cx, window, "shell-script", lines);
    press(cx, window, "secondary-enter");
    wait_for_label(cx, window, "shell-status", "Finished in").await;
    let second = format!("{first}> print('two')\ntwo\n");
    assert_eq!(console(cx, window), second);
    press(cx, window, "up");
    press(cx, window, "home");
    press(cx, window, "shift-end");
    press(cx, window, "secondary-enter");
    wait_for_label(cx, window, "shell-status", "Finished in").await;
    let third = format!("{second}> print('one')\none\n");
    assert_eq!(console(cx, window), third);
    press(cx, window, "shift-enter");
    wait_for_label(cx, window, "shell-status", "Finished in").await;
    let fourth = format!("{third}> print('one') …\none\ntwo\n");
    assert_eq!(console(cx, window), fourth);
    assert_eq!(script(cx, window), lines);
    click(cx, window, "clear-console").await;
    assert_eq!(console(cx, window), "");

    // It stays as it is while other pages are looked at.
    let next = "var kept = 5; use admin\nthrow new Error('boom')";
    write_in(cx, window, "shell-script", next);
    click(cx, window, "show-results").await;
    click(cx, window, "run-shell").await;
    let failed = "The script stopped with an error.";
    wait_for_label(cx, window, "shell-error", failed).await;
    assert_eq!(
        console(cx, window),
        "> var kept = 5; use admin …\nswitched to db admin\nUncaught Error: boom\n"
    );
    wait_for_label(cx, window, "shell-database", "admin").await;
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/orders")).await;
    wait_for_summary(cx, window, "Showing 1 to 3 of 3").await;
    choose_for(cx, window, &database, "Open shell").await;
    assert_eq!(script(cx, window), next);
    write_in(cx, window, "shell-script", "kept + 1");
    press(cx, window, "secondary-enter");
    wait_for_label(cx, window, "shell-status", "Finished in").await;
    assert!(console(cx, window).ends_with("> kept + 1\n6\n"));

    // Stopping takes a new shell, which starts where the page did.
    write_in(cx, window, "shell-script", "print('waits'); sleep(60000)");
    click(cx, window, "run-shell").await;
    wait_for_label(cx, window, "shell-status", "Running").await;
    click(cx, window, "stop-shell").await;
    wait_for_label(cx, window, "shell-status", ready).await;
    let stopped = "The shell was stopped and started again. Its variables are gone.\n";
    assert!(console(cx, window).ends_with(stopped));
    wait_for_label(cx, window, "shell-database", name.clone().leak()).await;
    write_in(cx, window, "shell-script", "typeof kept");
    click(cx, window, "restart-shell").await;
    wait_for_label(cx, window, "shell-status", ready).await;
    click(cx, window, "run-shell").await;
    wait_for_label(cx, window, "shell-status", "Finished in").await;
    assert!(console(cx, window).ends_with("> typeof kept\nundefined\n"));

    // A script from a file takes the place of what is typed.
    let file = std::env::temp_dir().join(format!("{name}.js"));
    std::fs::write(&file, "\u{feff}// from a file\r\n1").unwrap();
    click(cx, window, "open-script").await;
    let chosen = file.clone();
    cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    wait_for(cx, window, "ok").await;
    click(cx, window, "ok").await;
    until(cx, window, 3, |window, _| {
        window.find_by_label("Script").value() == Some("// from a file\n1")
    })
    .await;
    // As it is in its file, there is nothing to lose.
    std::fs::write(&file, "2").unwrap();
    click(cx, window, "open-script").await;
    let chosen = file.clone();
    cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    until(cx, window, 3, |window, _| {
        window.find_by_label("Script").value() == Some("2")
    })
    .await;
    std::fs::write(&file, [0xff, 0xfe, 0x00]).unwrap();
    click(cx, window, "open-script").await;
    let chosen = file.clone();
    cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    wait_for_label(cx, window, "shell-error", "This file is not text.").await;
    std::fs::remove_file(&file).unwrap();
    click(cx, window, "close-shell").await;
    runtime.block_on(async { db.drop().await.unwrap() });
}

/// A stand-in for an AI provider: gives `answers` in turn, and keeps what it
/// was asked.
fn provider(answers: &[&str]) -> (AppSettings, Arc<Mutex<Vec<serde_json::Value>>>) {
    use std::io::{Read as _, Write as _};
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let mine = serde_json::json!({
        "id": "mine", "name": "Stand-in", "kind": "openai-compatible", "model": "small",
        "base_url": format!("http://{}/v1", listener.local_addr().unwrap()),
    });
    let settings = AppSettings {
        ai_provider: "mine".into(),
        ai_providers: vec![serde_json::from_value(mine).unwrap()],
        ..Default::default()
    };
    let answers: Vec<_> = answers.iter().map(|text| text.to_string()).collect();
    let asked = Arc::new(Mutex::new(Vec::new()));
    let keep = asked.clone();
    std::thread::spawn(move || {
        for answer in answers {
            let (mut stream, _) = listener.accept().unwrap();
            let (mut read, mut chunk) = (Vec::new(), [0; 4096]);
            let question = loop {
                let n = stream.read(&mut chunk).unwrap();
                read.extend_from_slice(&chunk[..n]);
                let text = String::from_utf8_lossy(&read);
                let sent = text.split_once("\r\n\r\n");
                if let Some(Ok(sent)) = sent.map(|(_, sent)| serde_json::from_str(sent)) {
                    break sent;
                }
            };
            keep.lock().unwrap().push(question);
            if answer.is_empty() {
                // Never answers.
                std::mem::forget(stream);
                continue;
            }
            let body = serde_json::json!({ "choices": [{ "message": { "content": answer } }] });
            let body = body.to_string();
            let head = "HTTP/1.1 200 OK\r\nconnection: close\r\ncontent-length:";
            write!(stream, "{head} {}\r\n\r\n{body}", body.len()).unwrap();
        }
    });
    (settings, asked)
}

#[gpui_kit::test]
async fn an_assistant_writes_queries(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_ai_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let db = runtime.block_on(async {
        let client = mongodb::Client::with_uri_str(&uri).await.unwrap();
        let db = client.database(&name);
        let people = (0..5).map(|i| doc! { "_id": i, "secret": format!("s{i}"), "a": i % 2 });
        db.collection("people").insert_many(people).await.unwrap();
        db
    });
    let (settings, asked) = provider(&[
        r#"{"explanation":"Odd ones, last first.","queryType":"find","filter":{"a":1},"sort":{"_id":-1}}"#,
        "I cannot do that.",
        r#"Counting.
{"explanation":"How many of each.","queryType":"aggregate","pipeline":[{"$match":{"a":0}},{"$count":"n"}]}"#,
        r#"{"explanation":"Copies them.","queryType":"aggregate","pipeline":[{"$out":"made"}]}"#,
        "",
    ]);
    let window = open(cx, &[&uri]);
    cx.update(|cx| assistant::init(Ok(settings), cx));
    click(cx, window, ("connect", 0usize)).await;
    let database = format!("0/{name}");
    click(cx, window, database.clone()).await;
    click(cx, window, format!("{database}/Collections/people")).await;
    wait_for_summary(cx, window, "Showing 1 to 5 of 5").await;
    click(cx, window, "ask-ai").await;
    let sent = "Your question and the names of the fields go to Stand-in, but no documents.";
    wait_for_label(cx, window, "assistant-note", sent).await;
    // Ready to type.
    cx.update_window(window, |_, window, cx| window.input("odd ones", cx))
        .unwrap();
    press(cx, window, "enter");
    wait_for_label(cx, window, ("answer", 0usize), "Odd ones, last first.").await;
    let typed = |cx: &mut TestAppContext, id: &'static str| {
        look(cx, window, |window| {
            window.find_by_label(id).value().map(str::to_string)
        })
    };
    assert_eq!(typed(cx, "Question").as_deref(), Some(""));
    // Nothing runs by itself.
    assert_eq!(typed(cx, "Filter").as_deref(), Some(""));
    write_in(cx, window, "fields", "{ a: 1 }");
    click(cx, window, ("run-answer", 0usize)).await;
    wait_for_summary(cx, window, "Showing 1 to 2 of 2").await;
    assert_eq!(first_row(cx, window), "3, s3, 1");
    assert_eq!(typed(cx, "Filter").as_deref(), Some("{ a: 1 }"));
    assert_eq!(typed(cx, "Sort").as_deref(), Some("{ _id: -1 }"));

    // What went out has names and no values.
    let first = asked.lock().unwrap()[0].to_string();
    assert!(
        first.contains("_id, a, secret") && !first.contains("s3"),
        "{first}"
    );

    write_in(cx, window, "question", "paint it");
    click(cx, window, "send").await;
    let why = "Model response contained no JSON object";
    wait_for_label(cx, window, "assistant-error", why).await;
    // Still there to be changed.
    assert_eq!(typed(cx, "Question").as_deref(), Some("paint it"));

    write_in(cx, window, "question", "count them");
    click(cx, window, "send").await;
    wait_for_label(cx, window, ("answer", 1usize), "How many of each.").await;
    click(cx, window, ("show-thoughts", 1usize)).await;
    wait_for_label(cx, window, ("thoughts", 1usize), "Counting.").await;
    assert!(label(cx, window, "assistant-error").is_none());
    // It is told what it said, but not of what went wrong.
    let third = asked.lock().unwrap()[2]["messages"]
        .as_array()
        .unwrap()
        .clone();
    let said: Vec<_> = third[1..]
        .iter()
        .map(|m| m["content"].as_str().unwrap())
        .collect();
    assert_eq!(
        (said.len(), said[0], said[2]),
        (3, "odd ones", "count them")
    );
    assert!(said[1].contains(r#""filter":{"a":1}"#), "{said:?}");

    // Into the pipeline, with the assistant still beside it.
    click(cx, window, ("use-answer", 1usize)).await;
    wait_for_label(cx, window, ("stage", 1usize), "Look at stage 2, $count").await;
    assert_eq!(label(cx, window, "pipeline-summary").as_deref(), Some(""));
    click(cx, window, ("run-answer", 1usize)).await;
    wait_for_label(cx, window, "pipeline-summary", "1 result").await;

    // One that writes still asks.
    write_in(cx, window, "question", "copy them");
    click(cx, window, "send").await;
    wait_for_label(cx, window, ("answer", 2usize), "Copies them.").await;
    click(cx, window, ("run-answer", 2usize)).await;
    wait_for(cx, window, "write-pipeline").await;
    let made = runtime.block_on(async { db.list_collection_names().await.unwrap() });
    assert_eq!(made, ["people"]);

    // Closed and opened again it is as it was, and a new chat is empty.
    click(cx, window, "show-documents").await;
    click(cx, window, "close-assistant").await;
    assert!(label(cx, window, ("answer", 0usize)).is_none());
    click(cx, window, "ask-ai").await;
    wait_for(cx, window, ("answer", 2usize)).await;
    // In a narrow window there is room for one of the two.
    let narrow = size(px(900.), px(2000.));
    VisualTestContext::from_window(window, cx).simulate_resize(narrow);
    assert!(label(cx, window, "results-summary").is_none());
    click(cx, window, ("run-answer", 0usize)).await;
    wait_for_summary(cx, window, "Showing 1 to 2 of 2").await;
    assert!(label(cx, window, ("answer", 0usize)).is_none());
    click(cx, window, "ask-ai").await;
    click(cx, window, ("use-answer", 1usize)).await;
    click(cx, window, ("stage", 0usize)).await;
    wait_for(cx, window, "stage-in").await;
    assert!(label(cx, window, "pipeline-summary").is_none());
    click(cx, window, "close-beside").await;
    click(cx, window, "show-documents").await;
    let wide = size(px(1200.), px(2000.));
    VisualTestContext::from_window(window, cx).simulate_resize(wide);
    click(cx, window, "ask-ai").await;
    write_in(cx, window, "question", "slow one");
    click(cx, window, "send").await;
    click(cx, window, "stop-asking").await;
    assert_eq!(typed(cx, "Question").as_deref(), Some("slow one"));
    click(cx, window, "new-chat").await;
    assert!(label(cx, window, ("answer", 0usize)).is_none());

    runtime.block_on(async { db.drop().await.unwrap() });
}

#[gpui_kit::test]
async fn a_provider_is_chosen_from_those_set_up(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let window = open(cx, &[&uri]);
    // The one saved has no key.
    cx.update(|cx| assistant::init(Ok(AppSettings::default()), cx));
    click(cx, window, ("connect", 0usize)).await;
    click(cx, window, "0/admin").await;
    click(cx, window, "0/admin/System").await;
    click(cx, window, "0/admin/System/system.version").await;
    click(cx, window, "ask-ai").await;
    wait_for_label(cx, window, "assistant-note", "Choose who is to answer.").await;
    click(cx, window, "choose-provider").await;
    choose(cx, window, "Codex, on this computer").await;
    let sent = "Your question and the names of the fields go to Codex, on this computer,";
    wait_for_label(cx, window, "assistant-note", sent).await;

    cx.update(|cx| assistant::init(Err("They are damaged.".into()), cx));
    click(cx, window, "new-chat").await;
    let why = "MQLens could not read the AI settings. They are damaged.";
    wait_for_label(cx, window, "assistant-note", why).await;
}

/// Calls `tool` as an agent would, and gives what it is told.
async fn call_as_agent(address: String, tool: &str, arguments: serde_json::Value) -> String {
    let tool = tool.to_string();
    let said = engine::run(async move {
        let mut session = None;
        let mut said = String::new();
        let hello = serde_json::json!({
            "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" },
        });
        for body in [
            serde_json::json!({ "jsonrpc": "2.0", "id": 1, "method": "initialize", "params": hello }),
            serde_json::json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }),
            serde_json::json!({ "jsonrpc": "2.0", "id": 2, "method": "tools/call",
                "params": { "name": tool, "arguments": arguments } }),
        ] {
            let mut post = reqwest::Client::new()
                .post(&address)
                .bearer_auth("a-token")
                .header("Accept", "application/json, text/event-stream")
                .json(&body);
            if let Some(session) = &session {
                post = post.header("mcp-session-id", session);
            }
            let answer = post.send().await.map_err(|_| "No answer")?;
            session = answer.headers().get("mcp-session-id").cloned().or(session);
            said = answer.text().await.map_err(|e| e.to_string())?;
        }
        Ok(said)
    });
    let said = said.await.unwrap_or_else(|error| error);
    let data = said.lines().filter_map(|line| line.strip_prefix("data:"));
    let mut answer = data.filter_map(|data| serde_json::from_str::<serde_json::Value>(data).ok());
    let answer = answer.next_back().unwrap_or_default();
    let text = answer["result"]["content"][0]["text"].as_str();
    text.map_or(said.clone(), str::to_string)
}

#[gpui_kit::test]
async fn agents_can_use_what_is_shared(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_desktop_agents_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = runtime.block_on(mongodb::Client::with_uri_str(&uri));
    let database = client.unwrap().database(&name);
    let people = database.collection::<mongodb::bson::Document>("people");
    let count = || {
        runtime
            .block_on(async { people.count_documents(doc! {}).await })
            .unwrap()
    };
    let settings = AppSettings {
        mcp_port: 0,
        mcp_token: "a-token".into(),
        ..Default::default()
    };
    cx.update(|cx| assistant::init(Ok(settings), cx));
    let window = open(cx, &[&uri, &uri]);

    click(cx, window, "show-agents").await;
    wait_for_label(cx, window, "agents-address", "Agents cannot use MQLens.").await;
    assert_eq!(label(cx, window, "shared-connections").unwrap(), "Server 0");
    click(cx, window, "agents-on").await;
    wait_for_label(
        cx,
        window,
        "agents-address",
        "Agents on this computer connect at",
    )
    .await;
    let address = label(cx, window, "agents-address").unwrap();
    let address = address.split_once("http").unwrap().1;
    let address = format!("http{}", address.trim_end_matches('.'));
    // The token is a secret.
    let command = label(cx, window, "agents-command").unwrap();
    assert!(command.starts_with("claude mcp add --transport http mqlens http://127.0.0.1:"));
    assert!(!command.contains("a-token"), "{command}");
    click(cx, window, "copy-command").await;
    let copied = cx
        .read_from_clipboard()
        .and_then(|item| item.text())
        .unwrap();
    assert!(
        copied.ends_with("--header \"Authorization: Bearer a-token\""),
        "{copied}"
    );
    click(cx, window, "show-token").await;
    assert_eq!(label(cx, window, "agents-command"), Some(copied));

    // They see what is open here, if it is shared.
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 0usize)).await;
    wait_for(cx, window, "0/admin").await;
    click(cx, window, "show-connections").await;
    click(cx, window, ("connect", 1usize)).await;
    wait_for(cx, window, "1/admin").await;
    let listed = call_as_agent(address.clone(), "list_connections", serde_json::json!({})).await;
    let listed: serde_json::Value = serde_json::from_str(&listed).unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 1, "{listed}");
    assert_eq!(
        (&listed[0]["name"], &listed[0]["viaMcp"]),
        (&"Server 0".into(), &false.into())
    );

    // A write waits for a click, whatever is on show. Enter is no answer.
    let insert = serde_json::json!({
        "connection_id": listed[0]["id"], "database": name, "collection": "people",
        "document": { "_id": 1, "name": "Ada" }, "_confirm": true,
    });
    let calling = cx.spawn({
        let (address, insert) = (address.clone(), insert.clone());
        async move |_| call_as_agent(address, "insert_one", insert).await
    });
    let what = format!("An agent wants to use insert_one on {name}.people, Server 0.");
    wait_for_label(cx, window, "agent-write", what.leak()).await;
    press(cx, window, "enter");
    press(cx, window, "space");
    assert!(label(cx, window, "agent-write").is_some());
    assert_eq!(count(), 0);
    click(cx, window, "refuse-write").await;
    assert!(
        calling
            .await
            .starts_with("insert_one was refused by the user.")
    );
    wait_until_gone(cx, window, "agent-write").await;
    assert_eq!(count(), 0);
    let calling = cx.spawn({
        let (address, insert) = (address.clone(), insert.clone());
        async move |_| call_as_agent(address, "insert_one", insert).await
    });
    wait_until_allowed(cx, window).await;
    click(cx, window, "allow-write").await;
    assert_eq!(calling.await, "{\"insertedId\":1}");
    assert_eq!(count(), 1);

    // What they did is told, the last one first.
    click(cx, window, "show-agents").await;
    let first = format!("insert_one, Server 0, {name}.people, You allowed it, 1 added");
    wait_for_label(cx, window, ("agent-call", 0usize), first.leak()).await;
    assert!(
        label(cx, window, ("agent-call", 1usize))
            .unwrap()
            .ends_with("You refused it")
    );

    // Another token shuts out who has the old one, and the page stays on.
    click(cx, window, "new-token").await;
    click(cx, window, "ok").await;
    wait_for_label(
        cx,
        window,
        "agents-address",
        "Agents on this computer connect at",
    )
    .await;
    let newer = label(cx, window, "agents-address").unwrap();
    let newer = newer
        .split_once("http")
        .unwrap()
        .1
        .trim_end_matches('.')
        .to_string();
    let refused = call_as_agent(format!("http{newer}"), "ping", serde_json::json!({})).await;
    assert!(
        refused.contains("missing or invalid bearer token"),
        "{refused}"
    );
    click(cx, window, "agents-on").await;
    wait_for_label(cx, window, "agents-address", "Agents cannot use MQLens.").await;
    let refused = call_as_agent(format!("http{newer}"), "ping", serde_json::json!({})).await;
    assert_eq!(refused, "No answer");

    // A port that cannot be had is said.
    let taken = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = taken.local_addr().unwrap().port();
    fill(cx, window, "agents-port", &port.to_string()).await;
    click(cx, window, "agents-on").await;
    wait_for_label(cx, window, "agents-error", "Port ").await;
    fill(cx, window, "agents-port", "70000").await;
    click(cx, window, "agents-on").await;
    wait_for_label(cx, window, "agents-error", "Type a port from 1 to 65535.").await;
    runtime.block_on(async { database.drop().await }).unwrap();
}

async fn wait_until_allowed(cx: &mut TestAppContext, window: AnyWindowHandle) {
    until(cx, window, 3, |window, _| {
        window
            .try_find("allow-write")
            .is_some_and(|button| button.disabled() != Some(true))
    })
    .await;
}

#[gpui_kit::test]
async fn a_question_goes_when_nobody_waits_for_it(cx: &mut TestAppContext) {
    let window = open(cx, &[]);
    let (answer, waiting) = tokio::sync::oneshot::channel();
    let write = mqlens_core::mcp::Write {
        tool: "delete_many",
        connection: "Server".into(),
        namespace: "shop.orders".into(),
        what: "{ filter: {} }".into(),
        affects: Affects::About(12),
        type_name: None,
        answer,
    };
    cx.update_window(window, |_, window, cx| agents::ask(write, window, cx))
        .unwrap();
    let what =
        "An agent wants to use delete_many on shop.orders, Server. It is about 12 documents.";
    wait_for_label(cx, window, "agent-write", what).await;
    drop(waiting);
    wait_until_gone(cx, window, "agent-write").await;

    // Closing it is a no.
    let (answer, waiting) = tokio::sync::oneshot::channel();
    let write = mqlens_core::mcp::Write {
        tool: "delete_many",
        connection: "Server".into(),
        namespace: "shop.orders".into(),
        what: "{ filter: {} }".into(),
        affects: Affects::Unknown,
        type_name: Some("orders".into()),
        answer,
    };
    cx.update_window(window, |_, window, cx| agents::ask(write, window, cx))
        .unwrap();
    let what = "An agent wants to use delete_many on shop.orders, Server. MQLens could not count the documents, so it may be all of them.";
    wait_for_label(cx, window, "agent-write", what).await;
    press(cx, window, "escape");
    assert_eq!(waiting.await, Ok(false));
    wait_until_gone(cx, window, "agent-write").await;

    // A click that was meant for something else allows nothing.
    let (answer, mut waiting) = tokio::sync::oneshot::channel();
    let write = mqlens_core::mcp::Write {
        tool: "delete_many",
        connection: "Server".into(),
        namespace: "shop.orders".into(),
        what: "{ filter: {} }".into(),
        affects: Affects::About(1),
        type_name: Some("orders".into()),
        answer,
    };
    cx.update_window(window, |_, window, cx| agents::ask(write, window, cx))
        .unwrap();
    fill(cx, window, "write-name", "orders").await;
    click_in_vain(cx, window, "allow-write").await;
    assert!(waiting.try_recv().is_err());
    // Later it still takes the right name.
    std::thread::sleep(Duration::from_millis(1100));
    fill(cx, window, "write-name", "order").await;
    click_in_vain(cx, window, "allow-write").await;
    assert!(waiting.try_recv().is_err());
    fill(cx, window, "write-name", "orders").await;
    wait_until_allowed(cx, window).await;
    click(cx, window, "allow-write").await;
    assert_eq!(waiting.await, Ok(true));
}

#[gpui_kit::test]
async fn a_server_shows_what_it_shares_once_signed_in(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    let mut account = env.account.clone();
    account
        .connection_modes
        .insert("c1".into(), ConnectionMode::ReadOnly);
    let window = open_with(cx, &[], vec![account]);
    let group = ("server", 0usize);
    let host = env.account.url.strip_prefix("http://").unwrap().to_string();
    assert_eq!(
        label(cx, window, group).unwrap(),
        format!("Acme, {host}, not signed in")
    );

    click(cx, window, ("server-sign-in", 0usize)).await;
    wait_for(cx, window, "server-password").await;
    let waits = look(cx, window, |window| {
        window.find("submit-sign-in").disabled()
    });
    assert_eq!(waits, Some(true));
    fill(cx, window, "server-password", "guess").await;
    click(cx, window, "submit-sign-in").await;
    wait_for(cx, window, "sign-in-error").await;
    let error = label(cx, window, "sign-in-error").unwrap();
    assert!(!error.contains("guess"), "{error}");
    // Typed again from the start.
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    wait_until_gone(cx, window, "server-password").await;
    assert_eq!(
        label(cx, window, group).unwrap(),
        format!("Acme, {host}, signed in as ops@acme.test")
    );
    wait_for(cx, window, "shared/0/c1").await;
    assert_eq!(
        label(cx, window, "shared/0/c1").unwrap(),
        "Orders, prod, Replica set, Read and write, Read-only"
    );

    click(cx, window, ("server-sign-out", 0usize)).await;
    wait_for(cx, window, ("server-sign-in", 0usize)).await;
    assert!(label(cx, window, "shared/0/c1").is_none());
    let left = || env.fake.with(|fake| fake.live_families());
    for _ in 0..100 {
        if left() == 0 {
            break;
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    assert_eq!(left(), 0);
}

#[gpui_kit::test]
async fn a_server_can_sign_in_through_the_browser(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::oidc().await) }).await.unwrap();
    env.fake.with(|fake| {
        fake.oidc_state = Some("issued".into());
        fake.connections.clear();
    });
    let window = open_with(cx, &[], vec![env.account.clone()]);
    let first = env.fake.with(|fake| fake.oidc_providers[0].name.clone());

    click(cx, window, ("server-sign-in", 0usize)).await;
    wait_for(cx, window, ("continue-with", 0usize)).await;
    assert_eq!(
        label(cx, window, ("continue-with", 0usize)).unwrap(),
        format!("Continue with {first}")
    );
    // Given up on, which stops the wait for the browser.
    click(cx, window, ("continue-with", 0usize)).await;
    wait_for(cx, window, "browser-sign-in").await;
    let page = env.fake.with(|fake| fake.oidc_authorization_url.clone());
    assert_eq!(cx.opened_url().unwrap(), page);
    click(cx, window, "cancel-sign-in").await;
    wait_for(cx, window, ("continue-with", 0usize)).await;
    let back = |env: &Env| {
        let last = env.fake.with(|fake| fake.oidc_starts.last().cloned());
        last.unwrap().redirect_uri
    };
    let old = back(&env);
    let refused = engine::run(async move { Ok(reqwest::get(old).await.is_err()) });
    assert!(refused.await.unwrap());

    click(cx, window, ("continue-with", 0usize)).await;
    wait_for(cx, window, "browser-sign-in").await;
    cx.update(|cx| cx.open_url("about:blank"));
    click(cx, window, "browser-again").await;
    assert_eq!(cx.opened_url().unwrap(), page);
    let answer = format!("{}?code=idp-code&state=issued", back(&env));
    engine::run(async move {
        reqwest::get(answer)
            .await
            .map_err(|error| error.to_string())
    })
    .await
    .unwrap();
    wait_for(cx, window, ("server-sign-out", 0usize)).await;
    assert!(label(cx, window, "browser-sign-in").is_none());
    wait_for_label(cx, window, ("server-note", 0usize), "Nobody has shared").await;
}

#[gpui_kit::test]
async fn a_server_that_stops_answering_says_so(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    let window = open_with(cx, &[], vec![env.account.clone()]);
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    wait_for(cx, window, "shared/0/c1").await;

    // Its session was ended there, as an administrator can.
    env.fake.forget_sessions();
    env.fake.revoke_access_tokens();
    click(cx, window, ("server-again", 0usize)).await;
    wait_for(cx, window, ("server-error", 0usize)).await;
    let error = label(cx, window, ("server-error", 0usize)).unwrap();
    assert!(error.contains("Sign in again"), "{error}");
    assert!(label(cx, window, "shared/0/c1").is_none());
    wait_for(cx, window, ("server-sign-in", 0usize)).await;

    // Signed in again, once the first question is gone, and out while the
    // server is away.
    cx.executor().advance_clock(Duration::from_secs(1));
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    wait_for(cx, window, "shared/0/c1").await;
    assert!(label(cx, window, ("server-error", 0usize)).is_none());
    env.fake
        .with(|fake| fake.logout_failures = vec![Code::Unavailable; 9]);
    click(cx, window, ("server-sign-out", 0usize)).await;
    let away = "You are signed out here. The server did not answer";
    wait_for_label(cx, window, ("server-error", 0usize), away).await;
}

#[gpui_kit::test]
async fn closing_the_app_signs_out_of_servers(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    let window = open_with(cx, &[], vec![env.account.clone()]);
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    wait_for(cx, window, "shared/0/c1").await;
    assert_eq!(env.fake.with(|fake| fake.live_families()), 1);
    cx.quit();
    assert_eq!(env.fake.with(|fake| fake.live_families()), 0);
}

#[gpui_kit::test]
async fn a_shared_connection_can_be_browsed(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    env.fake.with(|fake| {
        fake.version_failure = Some(Code::Unavailable);
        fake.documents = vec![doc! { "_id": 7, "customer": "Ada" }];
        fake.count_result = 1;
    });
    let saved = "mongodb://127.0.0.1:1";
    let window = open_with(cx, &[saved], vec![env.account.clone()]);
    let sign_in = async |cx: &mut TestAppContext| {
        click(cx, window, ("server-sign-in", 0usize)).await;
        fill(cx, window, "server-password", PASSWORD).await;
        press(cx, window, "enter");
        wait_for(cx, window, "shared/0/c1").await;
        cx.executor().advance_clock(Duration::from_secs(1));
    };
    sign_in(cx).await;

    let connect = "connect-shared/0/c1";
    assert_eq!(label(cx, window, connect).unwrap(), "Connect to Orders");
    click(cx, window, connect).await;
    wait_for(cx, window, "shared-error/0/c1").await;
    env.fake.with(|fake| fake.version_failure = None);
    click(cx, window, connect).await;
    wait_for(cx, window, "1/orders").await;
    assert!(label(cx, window, "shared-error/0/c1").is_none());
    assert_eq!(
        label(cx, window, connect).unwrap(),
        "Disconnect from Orders"
    );
    click(cx, window, "1/orders").await;
    wait_for(cx, window, "1/orders/Collections/customers").await;
    // Only what works through a server is offered.
    assert_eq!(
        tree(cx, window),
        [
            "Orders",
            "Monitor",
            "Live changes",
            "admin",
            "orders",
            "Live changes",
            "Collections, 3",
            "customers",
            "legacy",
            "metrics",
            "Views, 1"
        ]
    );
    let menu = async |cx: &mut TestAppContext, row: &str| {
        open_menu(cx, window, row).await;
        let items = look(cx, window, |window| {
            let items = window.elements().into_iter();
            let items = items.filter(|e| e.role() == Some(Role::MenuItem));
            let items: Vec<_> = items
                .filter_map(|e| e.label().map(str::to_string))
                .collect();
            items
        });
        press(cx, window, "escape");
        items
    };
    assert_eq!(menu(cx, "1").await, ["Read again"]);
    let items = menu(cx, "1/orders").await;
    assert_eq!(
        items,
        ["Read again", "Copy to", "Dump", "Import", "Generate"]
    );
    let items = menu(cx, "1/orders/Collections/customers").await;
    let all = [
        "Export",
        "Copy to",
        "Dump",
        "Compare with",
        "Import",
        "Generate",
    ];
    assert_eq!(items, all);

    choose_for(cx, window, "1/orders", "Read again").await;
    wait_for(cx, window, "1/orders/Collections/customers").await;
    choose_for(cx, window, "1/orders/Collections/customers", "Export").await;
    click(cx, window, "close-export").await;

    click(cx, window, "1/orders/Collections/customers").await;
    click_row(cx, window, "7, Ada").await;
    wait_for(cx, window, "document").await;
    // The role allows to write documents, and no more.
    assert!(label(cx, window, "writes-blocked").is_none());
    assert!(label(cx, window, "insert").is_some());
    click(cx, window, "show-indexes").await;
    wait_for(cx, window, "show-documents").await;
    assert!(label(cx, window, "add-index").is_none());
    click(cx, window, "show-documents").await;
    click(cx, window, "show-pipeline").await;
    wait_for(cx, window, "run-pipeline").await;
    assert!(label(cx, window, "save-view").is_none());

    // It ends with the sign-in.
    click(cx, window, "show-connections").await;
    click(cx, window, ("server-sign-out", 0usize)).await;
    wait_until_gone(cx, window, "1").await;
    sign_in(cx).await;
    assert_eq!(label(cx, window, connect).unwrap(), "Connect to Orders");
    click(cx, window, connect).await;
    wait_for_label(cx, window, connect, "Disconnect").await;
    click(cx, window, connect).await;
    assert_eq!(label(cx, window, connect).unwrap(), "Connect to Orders");
    assert!(tree(cx, window).is_empty());

    // Or when it is shared no longer.
    click(cx, window, connect).await;
    wait_for_label(cx, window, connect, "Disconnect").await;
    env.fake.with(|fake| fake.connections.clear());
    click(cx, window, ("server-again", 0usize)).await;
    let none = "Nobody has shared a connection with you yet.";
    wait_for_label(cx, window, ("server-note", 0usize), none).await;
    assert!(tree(cx, window).is_empty());
}

#[gpui_kit::test]
async fn documents_go_to_a_shared_connection_and_are_compared_there(cx: &mut TestAppContext) {
    let Ok(uri) = std::env::var("MQLENS_TEST_MONGO_URI") else {
        return;
    };
    let name = format!("mqlens_a_desktop_beside_{}", run());
    let runtime = tokio::runtime::Runtime::new().unwrap();
    let client = runtime.block_on(mongodb::Client::with_uri_str(&uri));
    let db = client.unwrap().database(&name);
    let orders = db.collection("orders");
    let added = async { orders.insert_one(doc! { "_id": 1, "n": 1 }).await };
    runtime.block_on(added).unwrap();
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    let old = doc! { "_id": 1, "n": 2 };
    env.fake.with(|fake| {
        fake.max_api_version = 14;
        fake.connections[0].op_classes = vec!["read".into(), "write".into(), "ddl".into()];
        fake.documents = vec![old.clone()];
    });

    let window = open_with(cx, &[&uri], vec![env.account.clone()]);
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    click(cx, window, "connect-shared/0/c1").await;
    wait_for(cx, window, "1/orders").await;
    click(cx, window, ("connect", 0usize)).await;
    click(cx, window, format!("0/{name}")).await;
    let orders = format!("0/{name}/Collections/orders");
    choose_for(cx, window, &orders, "Copy to").await;
    click(cx, window, "copy-to").await;
    choose(cx, window, "Orders").await;
    fill(cx, window, "copy-database", "sales").await;
    wait_for_label(cx, window, "start-copy", "Copy 1 collection").await;
    until(cx, window, 3, |window, _| {
        window.find("start-copy").disabled() != Some(true)
    })
    .await;
    click(cx, window, "start-copy").await;
    let done = "1 collection copied, 1 document added";
    wait_for_label(cx, window, "copy-status", done).await;
    let writes = env.fake.with(|fake| std::mem::take(&mut fake.writes));
    assert!(
        matches!(&writes[0], FakeWrite::CreateCollection(made) if made.collection == "orders"),
        "{writes:?}"
    );
    assert!(
        matches!(&writes[1], FakeWrite::InsertMany(sent) if sent.documents_bson.len() == 1),
        "{writes:?}"
    );
    click(cx, window, "close-copy").await;

    choose_for(cx, window, &orders, "Compare with").await;
    wait_for_label(cx, window, "compare-connection", "Connection, Orders").await;
    click(cx, window, "compare-database").await;
    choose(cx, window, "orders").await;
    wait_for(cx, window, "compare-collection").await;
    click(cx, window, "compare-collection").await;
    choose(cx, window, "customers").await;
    click(cx, window, "start-compare").await;
    wait_for_label(cx, window, "compare-status", "1 difference").await;
    env.fake.with(|fake| {
        fake.write_result.matched_count = 1;
        fake.write_result.before_bson = mongodb::bson::to_vec(&old).unwrap().into();
    });
    click(cx, window, "start-sync").await;
    wait_for_label(cx, window, "compare-status", "1 document updated").await;
    let sent = env.fake.with(|fake| fake.writes.pop());
    runtime.block_on(async { db.drop().await }).unwrap();
    assert!(
        matches!(&sent, Some(FakeWrite::Update(sent)) if sent.collection == "customers"),
        "{sent:?}"
    );
}

/// Documents can be added without the right to change what holds them.
#[gpui_kit::test]
async fn documents_are_imported_and_generated_into_a_shared_collection(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    env.fake.with(|fake| fake.max_api_version = 14);
    let window = open_with(cx, &[], vec![env.account.clone()]);
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    click(cx, window, "connect-shared/0/c1").await;
    click(cx, window, "0/orders").await;
    let customers = "0/orders/Collections/customers";
    wait_for(cx, window, customers).await;
    choose_for(cx, window, "0/orders", "Generate").await;
    fill(cx, window, "generate-into", "made").await;
    fill(cx, window, ("field-name", 0usize), "age").await;
    fill(cx, window, "generate-count", "3").await;
    click(cx, window, "start-generate").await;
    wait_for_label(cx, window, "generate-status", "3 documents added").await;
    let sent = env.fake.with(|fake| fake.writes.pop());
    assert!(
        matches!(&sent, Some(FakeWrite::InsertMany(sent)) if sent.collection == "made"),
        "{sent:?}"
    );
    click(cx, window, customers).await;
    click(cx, window, "show-import").await;
    wait_for(cx, window, "close-import").await;
}

#[gpui_kit::test]
async fn a_role_decides_what_a_shared_connection_offers(cx: &mut TestAppContext) {
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    let roles = |roles: &[&str]| {
        let roles = roles.iter().map(|role| role.to_string()).collect();
        env.fake.with(|fake| fake.connections[0].op_classes = roles);
    };
    env.fake.with(|fake| {
        fake.max_api_version = 14;
        fake.documents = vec![doc! { "_id": 7, "customer": "Ada" }];
        fake.count_result = 1;
    });
    roles(&["read", "write", "ddl"]);
    let window = open_with(cx, &[], vec![env.account.clone()]);
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    click(cx, window, "connect-shared/0/c1").await;
    click(cx, window, "0/orders").await;
    let customers = "0/orders/Collections/customers";
    wait_for(cx, window, customers).await;
    let menu = async |cx: &mut TestAppContext, row: &str| {
        open_menu(cx, window, row).await;
        let items = look(cx, window, |window| {
            let items = window.elements().into_iter();
            let items = items.filter(|e| e.role() == Some(Role::MenuItem));
            let items: Vec<_> = items
                .filter_map(|e| e.label().map(str::to_string))
                .collect();
            items
        });
        press(cx, window, "escape");
        items
    };
    // A dump of the whole server has its accounts too.
    let items = menu(cx, "0").await;
    assert_eq!(items, ["Read again", "Restore", "New database"]);
    let items = menu(cx, "0/orders").await;
    let all = [
        "Read again",
        "Copy to",
        "Dump",
        "New collection",
        "Import",
        "Generate",
        "New view",
        "Rename",
        "Drop database",
    ];
    assert_eq!(items, all);
    let items = menu(cx, customers).await;
    let all = [
        "Export",
        "Copy to",
        "Dump",
        "Compare with",
        "Import",
        "Generate",
        "New view",
        "Rename",
        "Drop collection",
    ];
    assert_eq!(items, all);

    // A server makes only one kind.
    choose_for(cx, window, "0/orders", "New collection").await;
    fill(cx, window, "change-name", "added").await;
    assert!(label(cx, window, ("kind", 1usize)).is_none());
    assert!(label(cx, window, "change-order").is_none());
    click(cx, window, "apply-change").await;
    wait_until_gone(cx, window, "apply-change").await;
    let made = env.fake.with(|fake| fake.writes.pop());
    assert!(
        matches!(&made, Some(FakeWrite::CreateCollection(made)) if made.collection == "added"),
        "{made:?}"
    );

    // One document, from the table to the server.
    click(cx, window, customers).await;
    click_row(cx, window, "7, Ada").await;
    wait_for(cx, window, "document").await;
    write_in(cx, window, "document", "{ _id: 7, customer: 'Bo' }");
    click(cx, window, "save").await;
    wait_for_document(cx, window, None).await;
    let saved = env.fake.with(|fake| fake.writes.pop());
    assert!(matches!(&saved, Some(FakeWrite::Update(_))), "{saved:?}");

    // An index can be made and dropped, but not hidden.
    click(cx, window, "show-indexes").await;
    click_row(cx, window, "z_1_a_-1").await;
    wait_for(cx, window, "drop-index").await;
    assert!(label(cx, window, "add-index").is_some());
    assert!(label(cx, window, "hide-index").is_none());

    // With another role nothing can be changed.
    roles(&["read"]);
    click(cx, window, "show-connections").await;
    click(cx, window, "connect-shared/0/c1").await;
    click(cx, window, "connect-shared/0/c1").await;
    click(cx, window, "1/orders").await;
    let customers = "1/orders/Collections/customers";
    wait_for(cx, window, customers).await;
    assert_eq!(
        menu(cx, "1/orders").await,
        ["Read again", "Copy to", "Dump"]
    );
    assert_eq!(menu(cx, "1").await, ["Read again"]);
    click(cx, window, customers).await;
    wait_for(cx, window, "writes-blocked").await;
}

#[gpui_kit::test]
async fn a_server_is_looked_after_as_far_as_the_role_goes(cx: &mut TestAppContext) {
    use mqlens_core::server::pb::mqlens::v1 as pb;
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    let roles = |roles: &[&str]| {
        let roles = roles.iter().map(|role| role.to_string()).collect();
        env.fake.with(|fake| fake.connections[0].op_classes = roles);
    };
    env.fake.with(|fake| {
        fake.max_api_version = 14;
        for name in ["fs.files", "fs.chunks"] {
            fake.collections.push(pb::CollectionInfo {
                name: name.into(),
                ..fake.collections[0].clone()
            });
        }
        fake.gridfs_files = vec![doc! { "_id": 1, "filename": "report.pdf", "length": 3_i64 }];
        fake.server_status.version = "8.0.4".into();
        fake.repl_set_status.cluster_type = "standalone".into();
        fake.current_ops = vec![pb::CurrentOp {
            opid: "7".into(),
            op: "command".into(),
            command: r#"{"find":"customers"}"#.into(),
            ..Default::default()
        }];
        let role = pb::RoleSpec {
            role: "read".into(),
            db: "orders".into(),
        };
        fake.users = vec![pb::DeploymentUser {
            user: "ada".into(),
            db: "admin".into(),
            roles: vec![role],
            mechanisms: Vec::new(),
        }];
        fake.roles = vec![pb::DeploymentRole {
            role: "auditor".into(),
            db: "admin".into(),
            is_builtin: false,
        }];
        fake.databases = vec!["admin".into(), "orders".into()];
    });
    roles(&["read", "write", "ddl", "admin"]);
    let window = open_with(cx, &[], vec![env.account.clone()]);
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    click(cx, window, "connect-shared/0/c1").await;

    click(cx, window, "0//monitor").await;
    wait_for(cx, window, "card-connections").await;
    // The server does not tell how many are active.
    let card = label(cx, window, "card-connections").unwrap();
    assert!(!card.contains("active"), "{card}");
    click(cx, window, "show-operations").await;
    click_row(cx, window, "0.0 s, Find").await;
    click(cx, window, "stop-operation").await;
    click(cx, window, "ok").await;
    until(cx, window, 3, |_, _| {
        env.fake.with(|fake| !fake.admin_calls.is_empty())
    })
    .await;
    let asked = env.fake.with(|fake| fake.admin_calls.pop());
    assert!(matches!(&asked, Some(FakeAdmin::KillOp(stop)) if stop.opid == "7"));

    click(cx, window, "0//users").await;
    wait_for(cx, window, "add").await;
    click_row(cx, window, "ada").await;
    wait_for(cx, window, "save-access").await;
    // What a role may do is not told, so none is made or changed.
    click(cx, window, "show-roles").await;
    click_row(cx, window, "auditor, admin, Not told").await;
    wait_for(cx, window, "role-untold").await;
    for id in ["add", "save-access", "drop-access", "role-text"] {
        assert!(label(cx, window, id).is_none(), "{id}");
    }

    click(cx, window, "0/orders").await;
    let bucket = "0/orders/GridFS buckets/fs";
    click(cx, window, "0/orders/GridFS buckets").await;
    click(cx, window, bucket).await;
    wait_for(cx, window, "upload").await;
    click(cx, window, "0/orders//changes").await;
    wait_for_label(cx, window, "watch-summary", "Watching. No changes yet").await;

    roles(&["read"]);
    click(cx, window, "show-connections").await;
    click(cx, window, "connect-shared/0/c1").await;
    click(cx, window, "connect-shared/0/c1").await;
    click(cx, window, "1//monitor").await;
    wait_for(cx, window, "show-cluster").await;
    assert!(label(cx, window, "show-operations").is_none());
    assert!(label(cx, window, "show-profiler").is_none());
    assert!(!tree(cx, window).contains(&"Users and roles".to_string()));
}

#[gpui_kit::test]
async fn a_server_runs_the_shell(cx: &mut TestAppContext) {
    let uri = std::env::var("MQLENS_TEST_MONGO_URI");
    let (Ok(uri), Ok(program)) = (uri, std::env::var("MQLENS_TEST_MONGOSH")) else {
        return;
    };
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    env.fake.with(|fake| {
        fake.max_api_version = 14;
        fake.connections[0].op_classes = ["read", "write", "ddl", "admin"].map(String::from).into();
        fake.shell_program = Some((program, uri));
    });
    let window = open_with(cx, &[], vec![env.account.clone()]);
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    click(cx, window, "connect-shared/0/c1").await;

    // No tool is needed here.
    choose_for(cx, window, "0/orders", "Open shell").await;
    let ready = "Ready. It runs on the MQLens Server, which is where its files are.";
    wait_for_label(cx, window, "shell-status", ready).await;
    let script = "print(db.getName());\n[{ _id: 1 }, { _id: 2 }]";
    write_in(cx, window, "shell-script", script);
    click(cx, window, "run-shell").await;
    wait_for_label(cx, window, "show-results", "Results, 2").await;

    // Its script ends on the server too.
    let ended = |ended: u32| {
        for _ in 0..200 {
            if env.fake.with(|fake| fake.shells_ended) == ended {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("the shell goes on");
    };
    write_in(cx, window, "shell-script", "while (true) sleep(50)");
    click(cx, window, "run-shell").await;
    click(cx, window, "stop-shell").await;
    ended(1);
    wait_for_label(cx, window, "shell-status", ready).await;

    // Why it ended is told.
    env.fake
        .with(|fake| (fake.shell_program, fake.shell_start_failure) = (None, true));
    click(cx, window, "restart-shell").await;
    let why = "mongosh: connection refused";
    wait_for_label(cx, window, "shell-error", why).await;
    ended(2);
}

#[gpui_kit::test]
async fn a_server_dumps_and_restores_with_its_own_tools(cx: &mut TestAppContext) {
    use mqlens_core::server::pb::mqlens::v1 as pb;
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    let roles = |roles: &[&str]| {
        let roles = roles.iter().map(|role| role.to_string()).collect();
        env.fake.with(|fake| fake.connections[0].op_classes = roles);
    };
    let part = |path: &str| pb::ArtifactChunk {
        path: path.into(),
        data: b"orders".to_vec().into(),
    };
    env.fake.with(|fake| {
        fake.max_api_version = 14;
        fake.artifact = vec![part("orders/customers.bson"), part("orders/new.bson")];
    });
    let ended = |state: &str| {
        env.fake.with(|fake| {
            fake.task_calls.clear();
            fake.task_updates = vec![pb::Task {
                state: state.into(),
                ..Default::default()
            }]
        })
    };
    roles(&["read", "write", "ddl"]);
    let folder = format!("mqlens_desktop_server_dump_{}", run());
    let folder = std::env::temp_dir().join(folder);
    std::fs::create_dir_all(&folder).unwrap();
    let to = folder.join("dump");
    let window = open_with(cx, &[], vec![env.account.clone()]);
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    click(cx, window, "connect-shared/0/c1").await;

    // No tool is needed here, and accounts are for who may see them.
    let dump = async |cx: &mut TestAppContext| {
        choose_for(cx, window, "0/orders", "Dump").await;
        click(cx, window, ("dump-as", 1usize)).await;
        fill(cx, window, "dump-path", &to.to_string_lossy()).await;
        click(cx, window, "start-dump").await;
    };
    ended("running");
    dump(cx).await;
    wait_for_label(cx, window, "dump-status", "Running").await;
    assert!(label(cx, window, "tool-missing").is_none());
    assert!(label(cx, window, "dump-users").is_none());
    click(cx, window, "show-tasks").await;
    click(cx, window, ("stop-task", 0usize)).await;
    until(cx, window, 3, |_, _| {
        env.fake
            .with(|fake| fake.task_calls == ["cancel:server-dump", "delete:server-dump"])
    })
    .await;
    ended("completed");
    dump(cx).await;
    wait_for_label(cx, window, "dump-status", "Dumped by the MQLens Server").await;
    assert!(to.join("orders/new.bson").is_file());

    choose_for(cx, window, "0", "Restore").await;
    click(cx, window, "restore-folder").await;
    let chosen = to.clone();
    cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    wait_for_label(cx, window, "restore-warning", "1 of them is there already").await;
    click(cx, window, "start-restore").await;
    let done = "Restored. The MQLens Server does not tell how many documents";
    wait_for_label(cx, window, "restore-status", done).await;
    let (asked, sent) = env.fake.with(|fake| fake.restores.pop()).unwrap();
    assert_eq!((asked.selections.len(), sent.len()), (2, 2));

    // Accounts in a dump are offered to who may restore them.
    std::fs::write(to.join("orders/%24admin.system.users.bson"), "ada").unwrap();
    click(cx, window, "restore-folder").await;
    let chosen = to.clone();
    cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    wait_for(cx, window, "restore-warning").await;
    assert!(label(cx, window, "restore-users").is_none());
    roles(&["read", "write", "ddl", "admin"]);
    click(cx, window, "show-connections").await;
    click(cx, window, "connect-shared/0/c1").await;
    click(cx, window, "connect-shared/0/c1").await;
    choose_for(cx, window, "1", "Restore").await;
    click(cx, window, "restore-folder").await;
    let chosen = to.clone();
    cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
    wait_for(cx, window, "restore-users").await;
    choose_for(cx, window, "1", "Dump").await;
    wait_for_label(cx, window, "dump-status", "Users and roles of the server").await;
    choose_for(cx, window, "1/orders", "Dump").await;
    wait_for(cx, window, "dump-users").await;
    std::fs::remove_dir_all(&folder).unwrap();
}

/// Signs in to a server as someone who manages it, and opens a page of that.
async fn manage(cx: &mut TestAppContext, role: &str, page: &'static str) -> (Env, AnyWindowHandle) {
    cx.executor().allow_parking();
    let env = engine::run(async { Ok(Env::new().await) }).await.unwrap();
    env.fake.with(|fake| {
        fake.max_api_version = 14;
        fake.console.my_roles = vec![role.into()];
    });
    let window = open_with(cx, &[], vec![env.account.clone()]);
    click(cx, window, ("server-sign-in", 0usize)).await;
    fill(cx, window, "server-password", PASSWORD).await;
    press(cx, window, "enter");
    wait_until_gone(cx, window, "server-password").await;
    wait_for(cx, window, "shared/0/c1").await;
    if role != "operator" {
        click(cx, window, ("server-manage", 0usize)).await;
        wait_for_label(cx, window, "manage-summary", "1 connection").await;
        click(cx, window, page).await;
    }
    (env, window)
}

fn rows(cx: &mut TestAppContext, window: AnyWindowHandle) -> Vec<String> {
    look(cx, window, |window| {
        let elements = window.elements();
        let rows = elements.iter().filter(|e| e.role() == Some(Role::Row));
        rows.filter_map(|e| e.label().map(str::to_string)).collect()
    })
}

#[gpui_kit::test]
async fn only_an_admin_manages_a_server(cx: &mut TestAppContext) {
    let (_env, window) = manage(cx, "operator", "").await;
    assert!(label(cx, window, ("server-manage", 0usize)).is_none());
}

#[gpui_kit::test]
async fn people_are_managed_by_an_admin(cx: &mut TestAppContext) {
    let (env, window) = manage(cx, "admin", "manage-people").await;
    wait_for_label(cx, window, "manage-summary", "3 of 25 seats").await;
    fill(cx, window, "manage-filter", "sam").await;
    assert_eq!(rows(cx, window).len(), 1, "{:?}", rows(cx, window));
    fill(cx, window, "manage-filter", "").await;

    // Changing a role signs the person out, so it asks.
    click_row(cx, window, "sam@acme.test").await;
    wait_for(cx, window, "role-viewer").await;
    assert!(label(cx, window, "role-owner").is_none());
    let can_save = |cx: &mut TestAppContext| {
        look(cx, window, |window| {
            window.find("manage-save").disabled() != Some(true)
        })
    };
    assert!(!can_save(cx));
    click(cx, window, "role-operator").await;
    assert!(can_save(cx));
    // What is not saved is not lost by a click.
    click(cx, window, "manage-access").await;
    wait_for(cx, window, "cancel").await;
    click(cx, window, "cancel").await;
    cx.executor().advance_clock(Duration::from_secs(1));
    click(cx, window, "manage-save").await;
    click(cx, window, "ok").await;
    wait_for_label(cx, window, "manage-summary", "Changed the role of sam").await;
    let sam = || env.fake.with(|fake| fake.console.people[2].clone());
    assert_eq!(sam().roles, ["operator"]);

    // Closed, and opened again.
    cx.executor().advance_clock(Duration::from_secs(1));
    click_row(cx, window, "sam@acme.test").await;
    click(cx, window, "close-beside").await;
    wait_until_gone(cx, window, "role-viewer").await;
    click_row(cx, window, "sam@acme.test").await;

    // Deactivated, and back.
    wait_for_label(cx, window, "reach-0", "Production, Through their role").await;
    click(cx, window, "link-p1").await;
    wait_for_label(
        cx,
        window,
        "manage-summary",
        "sam@acme.test can sign in with Okta",
    )
    .await;
    assert_eq!(sam().oidc_provider_ids, ["p1"]);
    click_row(cx, window, "sam@acme.test").await;
    click(cx, window, "manage-active").await;
    click(cx, window, "ok").await;
    wait_for_label(cx, window, "manage-summary", "Deactivated sam").await;
    assert_eq!(sam().status, "disabled");
    cx.executor().advance_clock(Duration::from_secs(1));
    click_row(cx, window, "sam@acme.test").await;
    click(cx, window, "manage-active").await;
    wait_for_label(cx, window, "manage-summary", "Reactivated sam").await;

    // An owner is for owners, and nobody locks themselves out.
    click_row(cx, window, "owner@acme.test").await;
    wait_for(cx, window, "manage-note").await;
    assert!(label(cx, window, "manage-save").is_none());
    assert!(label(cx, window, "manage-active").is_none());
    click_row(cx, window, "ops@acme.test").await;
    wait_for(cx, window, "manage-save").await;
    assert!(label(cx, window, "manage-active").is_none());

    click(cx, window, "manage-add").await;
    fill(cx, window, "person-email", "new@acme.test").await;
    assert!(!can_save(cx));
    fill(cx, window, "person-password", "secret").await;
    env.fake
        .with(|fake| fake.console.refuses = Some((Code::ResourceExhausted, "no free seat")));
    click(cx, window, "manage-save").await;
    wait_for(cx, window, "manage-error").await;
    let error = label(cx, window, "manage-error").unwrap();
    assert!(error.contains("no free seat"), "{error}");
    // What was typed is still there.
    click(cx, window, "manage-save").await;
    wait_for_label(cx, window, "manage-summary", "Added new@acme.test").await;
    let new = env.fake.with(|fake| fake.console.people[4].clone());
    assert_eq!(
        (new.kind.as_str(), new.roles[0].as_str()),
        ("local", "viewer")
    );
    click(cx, window, "manage-add").await;
    fill(cx, window, "person-email", "okta@acme.test").await;
    click(cx, window, "person-way").await;
    choose(cx, window, "Okta").await;
    assert!(label(cx, window, "person-password").is_none());
    click(cx, window, "manage-save").await;
    wait_for_label(cx, window, "manage-summary", "Added okta@acme.test").await;
    let new = env.fake.with(|fake| fake.console.people[5].clone());
    assert_eq!(new.oidc_provider_ids, ["p1"]);

    click(cx, window, "leave-manage").await;
    wait_for(cx, window, ("server-manage", 0usize)).await;
}

#[gpui_kit::test]
async fn connections_are_shared_by_an_admin(cx: &mut TestAppContext) {
    let (env, window) = manage(cx, "admin", "manage-connections").await;
    let kept = || env.fake.with(|fake| fake.console.connections.clone());
    let grants = || {
        env.fake.with(|fake| {
            let grants = fake.console.grants.iter();
            grants
                .map(|one| format!("{}:{}", one.principal_type, one.principal_id))
                .collect::<Vec<_>>()
        })
    };
    click(cx, window, "manage-add").await;
    let uri = "mongodb://app:fixture-password@db.example.com";
    fill(cx, window, "connection-uri", uri).await;
    env.fake
        .with(|fake| fake.console.unreachable = Some("no such host".into()));
    click(cx, window, "manage-try").await;
    wait_for_label(
        cx,
        window,
        "manage-error",
        "The server cannot reach it. no such host",
    )
    .await;
    env.fake.with(|fake| fake.console.unreachable = None);
    click(cx, window, "manage-try").await;
    wait_for_label(cx, window, "manage-note", "The server can reach it").await;
    // It is about what was typed then.
    fill(cx, window, "connection-uri", uri).await;
    assert!(label(cx, window, "manage-note").is_none());
    fill(cx, window, "connection-name", "Reviews").await;
    fill(cx, window, "connection-tags", "reviews, , team").await;
    click(cx, window, "connection-kind").await;
    choose(cx, window, "Sharded").await;
    click(cx, window, "manage-save").await;
    wait_for_label(cx, window, "manage-summary", "Added Reviews").await;
    let new = kept().remove(1);
    assert_eq!(
        (new.deployment_kind.as_str(), new.tags),
        ("sharded", vec!["reviews".to_string(), "team".into()])
    );

    // Shared with a group and a person, from the connection.
    click_row(cx, window, "Reviews").await;
    click(cx, window, "share-connection").await;
    click(cx, window, "share-with").await;
    choose(cx, window, "A group").await;
    fill(cx, window, "share-group", "team").await;
    click(cx, window, "manage-save").await;
    wait_for_label(cx, window, "manage-summary", "Shared Reviews with team").await;
    click_row(cx, window, "Reviews").await;
    click(cx, window, "share-connection").await;
    click(cx, window, "share-with").await;
    choose(cx, window, "A person").await;
    click(cx, window, "share-person").await;
    choose(cx, window, "sam@acme.test").await;
    click(cx, window, "manage-save").await;
    wait_for_label(
        cx,
        window,
        "manage-summary",
        "Shared Reviews with sam@acme.test",
    )
    .await;
    assert_eq!(grants(), ["role:operator", "group:team", "user:u3"]);
    click_row(cx, window, "Reviews").await;
    wait_for_label(cx, window, "grant-1", "sam@acme.test, Person").await;
    click(cx, window, ("unshare", 1usize)).await;
    wait_for_label(
        cx,
        window,
        "manage-summary",
        "sam@acme.test can no longer open Reviews",
    )
    .await;

    // All of it in one place.
    click(cx, window, "manage-access").await;
    wait_for(cx, window, "access/role:viewer/c1").await;
    let ticked = |cx: &mut TestAppContext, id: &'static str| {
        look(cx, window, |window| window.find(id).checked())
    };
    assert_eq!(ticked(cx, "access/role:operator/c1"), Some(true));
    assert_eq!(ticked(cx, "access/role:viewer/c1"), Some(false));
    click(cx, window, "access/role:viewer/c1").await;
    wait_for_label(
        cx,
        window,
        "manage-summary",
        "Shared Production with Viewers",
    )
    .await;
    click(cx, window, "access/role:operator/c1").await;
    wait_for_label(cx, window, "manage-summary", "Operators can no longer").await;
    assert_eq!(grants(), ["group:team", "role:viewer"]);
    fill(cx, window, "manage-filter", "team").await;
    assert!(label(cx, window, "access/role:viewer/c1").is_none());
    wait_for(cx, window, "access/group:team/new1").await;
    fill(cx, window, "manage-filter", "").await;

    click(cx, window, "manage-connections").await;
    click_row(cx, window, "Reviews").await;
    click(cx, window, "manage-remove").await;
    click(cx, window, "ok").await;
    wait_for_label(cx, window, "manage-summary", "Deleted Reviews").await;
    assert_eq!(kept().len(), 1);
}

#[gpui_kit::test]
async fn sign_in_providers_are_managed(cx: &mut TestAppContext) {
    let (env, window) = manage(cx, "admin", "manage-sign-in").await;
    let kept = |ix: usize| env.fake.with(|fake| fake.console.providers[ix].clone());
    env.fake.with(|fake| {
        let settings = fake.console.providers[0].settings.as_mut().unwrap();
        settings.scopes = vec!["groups".into()];
        let map = |claim: &str, value: &str, role: &str| OidcRoleMapping {
            claim: claim.into(),
            value: value.into(),
            role: role.into(),
        };
        settings.role_mappings = vec![
            map("team", "data", "viewer"),
            map("", "CN=dba; DC=acme", "admin"),
            map("", "support", "viewer"),
        ];
    });
    click(cx, window, "manage-again").await;
    wait_for_label(cx, window, "manage-summary", "1 identity provider").await;
    cx.run_until_parked();
    click_row(cx, window, "Okta").await;
    click(cx, window, "manage-try").await;
    wait_for_label(cx, window, "manage-note", "The server can reach it").await;
    fill(cx, window, "provider-viewer", "support\nsales, east").await;
    // A name may hold any sign, also when others are added to it.
    fill(
        cx,
        window,
        "provider-admin",
        "CN=dba; DC=acme\nCN=ops; DC=acme",
    )
    .await;
    click(cx, window, "provider-jit").await;
    click(cx, window, "manage-save").await;
    wait_for_label(cx, window, "manage-summary", "Saved Okta").await;
    let settings = kept(0).settings.unwrap();
    assert!(settings.jit_provisioning && kept(0).has_client_secret);
    assert_eq!(settings.scopes, ["groups"]);
    let mut mapped: Vec<_> = settings
        .role_mappings
        .iter()
        .map(|one| format!("{}/{}/{}", one.claim, one.value, one.role))
        .collect();
    mapped.sort();
    // What was not changed is as it was.
    let expected = [
        "/CN=dba; DC=acme/admin",
        "/CN=ops; DC=acme/admin",
        "/sales, east/viewer",
        "/support/viewer",
        "team/data/viewer",
    ];
    assert_eq!(mapped, expected);

    click(cx, window, "manage-add").await;
    fill(cx, window, "provider-issuer", "https://id.example.com").await;
    fill(cx, window, "provider-name", "Entra ID").await;
    fill(cx, window, "provider-client", "mqlens").await;
    fill(cx, window, "provider-secret", "hush").await;
    fill(cx, window, "provider-hours", "soon").await;
    click(cx, window, "manage-save").await;
    wait_for_label(cx, window, "manage-error", "Type the hours").await;
    fill(cx, window, "provider-hours", "8").await;
    // The server gives it to all of them, not only to those without a group.
    wait_for_label(
        cx,
        window,
        "provider-role",
        "Everyone who signs in gets at least",
    )
    .await;
    click(cx, window, "provider-role").await;
    choose(cx, window, "Viewer").await;
    click(cx, window, "manage-save").await;
    wait_for_label(cx, window, "manage-summary", "Added Entra ID").await;
    let settings = kept(1).settings.unwrap();
    assert_eq!(
        (settings.session_hours, settings.default_role.as_str()),
        (8, "viewer")
    );

    click_row(cx, window, "Entra ID").await;
    click(cx, window, "manage-remove").await;
    click(cx, window, "ok").await;
    wait_for_label(cx, window, "manage-summary", "Removed Entra ID").await;
}

#[gpui_kit::test]
async fn a_server_tells_how_it_is(cx: &mut TestAppContext) {
    let (env, window) = manage(cx, "owner", "manage-overview").await;
    wait_for_label(cx, window, "look-0", "mongorestore is missing").await;
    wait_for_label(cx, window, "told-seats", "Seats in use, 3 of 25").await;

    click(cx, window, "manage-audit").await;
    cx.run_until_parked();
    assert_eq!(rows(cx, window).len(), 3, "{:?}", rows(cx, window));
    fill(cx, window, "manage-filter", "failed").await;
    assert_eq!(rows(cx, window).len(), 1);
    let folder = std::env::temp_dir().join(format!("mqlens-audit-{}", run()));
    std::fs::create_dir_all(&folder).unwrap();
    let file = folder.join("audit.csv");
    click(cx, window, "manage-export").await;
    let chosen = file.clone();
    cx.simulate_new_path_selection(|_| Some(chosen));
    wait_for_label(cx, window, "manage-summary", "Exported 1 event").await;
    let text = std::fs::read_to_string(&file).unwrap();
    assert!(
        text.contains("sam@acme.test,Production,drop_collection"),
        "{text}"
    );
    // The names of the columns, and only what the filter finds.
    assert_eq!(text.lines().count(), 2, "{text}");
    std::fs::remove_dir_all(&folder).unwrap();
    // One that is not among those read.
    env.fake.with(|fake| {
        let mut old = fake.console.events[2].clone();
        old.correlation_id = "0123456789abcdef0123456789abcdef".into();
        old.coll = "found".into();
        fake.console.events.push(old);
    });
    fill(
        cx,
        window,
        "manage-filter",
        "0123456789abcdef0123456789abcdef",
    )
    .await;
    assert!(rows(cx, window).is_empty());
    press(cx, window, "enter");
    until(cx, window, 3, |window, _| {
        window.elements().iter().any(|e| {
            e.role() == Some(Role::Row) && e.label().is_some_and(|label| label.contains("found"))
        })
    })
    .await;

    click(cx, window, "manage-servers").await;
    cx.run_until_parked();
    assert!(
        rows(cx, window)[0].starts_with("This server, Single, Ready"),
        "{:?}",
        rows(cx, window)
    );
    click(cx, window, "manage-settings").await;
    wait_for_label(cx, window, "told-MQLENS_LISTEN_ADDR", "Listens on, :8443").await;
    click(cx, window, "manage-copy").await;
    let copied = cx.read_from_clipboard().unwrap().text().unwrap();
    assert!(copied.contains("MQLENS_LISTEN_ADDR=:8443"), "{copied}");

    click(cx, window, "manage-license").await;
    wait_for_label(cx, window, "told-state", "License, Trial").await;
    let file = std::env::temp_dir().join(format!("mqlens-{}.lic", run()));
    for (text, id, told) in [
        ("broken", "manage-error", "the file is not signed"),
        ("signed", "manage-summary", "Installed the license"),
    ] {
        std::fs::write(&file, text).unwrap();
        click(cx, window, "manage-install").await;
        let chosen = file.clone();
        cx.simulate_path_prompt_response(|_| Some(vec![chosen]));
        wait_for_label(cx, window, id, told).await;
    }
    std::fs::remove_file(&file).unwrap();
    wait_for_label(cx, window, "told-state", "License, Licensed").await;
}

#[test]
fn two_sentences_are_joined_as_the_language_does() {
    assert_eq!(both("Stopped", "1 change"), "Stopped. 1 change");
    crate::language::follow("zh-Hans");
    assert_eq!(both("已停止", "1 处更改"), "已停止。1 处更改");
}
