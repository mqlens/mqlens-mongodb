use mongodb::bson::{doc, oid::ObjectId, Document};
use mqlens_core::connect::Connection;
use mqlens_core::mcp::{Affects, Agents, Event, Server, Write};
use mqlens_core::oidc_login::no_browser_opener;
use mqlens_core::profiles::ConnectionProfile;
use serde_json::{json, Value};
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedReceiver;

/// An agent, as one that speaks the protocol over HTTP.
struct Agent {
    url: String,
    token: String,
    session: Option<String>,
}

impl Agent {
    async fn new(server: &Server) -> Self {
        let mut agent = Self { url: server.address(), token: server.token().into(), session: None };
        let hello = json!({ "protocolVersion": "2025-06-18", "capabilities": {}, "clientInfo": { "name": "t", "version": "1" } });
        let said = agent.request("initialize", hello).await.unwrap();
        assert!(said["result"]["instructions"].as_str().unwrap().contains("WORK IN THIS ORDER"));
        let done = json!({ "jsonrpc": "2.0", "method": "notifications/initialized" });
        agent.post(done).await.unwrap();
        agent
    }

    async fn post(&mut self, body: Value) -> Result<String, u16> {
        let mut post = reqwest::Client::new()
            .post(&self.url)
            .bearer_auth(&self.token)
            .header("Accept", "application/json, text/event-stream")
            .json(&body);
        if let Some(session) = &self.session {
            post = post.header("mcp-session-id", session);
        }
        let answer = post.send().await.map_err(|_| 0u16)?;
        if !answer.status().is_success() {
            return Err(answer.status().as_u16());
        }
        if let Some(session) = answer.headers().get("mcp-session-id") {
            self.session = Some(session.to_str().unwrap().into());
        }
        Ok(answer.text().await.unwrap())
    }

    async fn request(&mut self, method: &str, params: Value) -> Result<Value, u16> {
        let said = self.post(json!({ "jsonrpc": "2.0", "id": 1, "method": method, "params": params })).await?;
        let data = said.lines().filter_map(|line| line.strip_prefix("data:"));
        Ok(data.filter_map(|data| serde_json::from_str(data.trim()).ok()).next_back().unwrap())
    }

    /// What a tool answers, or why it would not.
    async fn call(&mut self, tool: &str, arguments: Value) -> Result<Value, String> {
        let said = self.request("tools/call", json!({ "name": tool, "arguments": arguments })).await;
        let result = said.map_err(|status| format!("HTTP {status}"))?["result"].take();
        let text = result["content"][0]["text"].as_str().unwrap().to_string();
        if result["isError"] == true {
            return Err(text);
        }
        Ok(serde_json::from_str(&text).unwrap_or(Value::String(text)))
    }
}

fn profile(id: &str, uri: &str, mode: &str, shared: bool) -> ConnectionProfile {
    let profile =
        json!({ "id": id, "name": format!("Server {id}"), "uri": uri, "connection_mode": mode, "mcp_enabled": shared });
    serde_json::from_value(profile).unwrap()
}

async fn start(profiles: Vec<ConnectionProfile>) -> (Server, Arc<Agents>, UnboundedReceiver<Event>) {
    let (agents, events) = Agents::new("1.5.0", profiles);
    (Server::start(0, "a-token".into(), agents.clone()).await.unwrap(), agents, events)
}

#[tokio::test]
async fn agents_see_the_same_tools_as_before() {
    let (server, ..) = start(Vec::new()).await;
    let mut agent = Agent::new(&server).await;
    let mut tools = agent.request("tools/list", json!({})).await.unwrap()["result"]["tools"].take();
    tools.as_array_mut().unwrap().sort_by_key(|tool| tool["name"].as_str().unwrap().to_string());
    let expected: Value = serde_json::from_str(include_str!("../../fixtures/mcp-tools-golden.json")).unwrap();
    assert_eq!(tools, expected);
    assert_eq!(agent.call("ping", json!({})).await, Ok(json!("pong 1.5.0")));
}

#[tokio::test]
async fn only_the_token_opens_it_and_only_while_it_runs() {
    let (server, agents, _events) = start(Vec::new()).await;
    let mut agent = Agent::new(&server).await;
    agent.token = "a-tokem".into();
    assert_eq!(agent.call("ping", json!({})).await, Err("HTTP 401".into()));
    agent.token = String::new();
    assert_eq!(agent.call("ping", json!({})).await, Err("HTTP 401".into()));
    // Without a token there would be nothing to know.
    assert!(Server::start(0, String::new(), agents.clone()).await.is_err());

    let port = server.port();
    let taken = Server::start(port, "b".into(), agents.clone()).await.err().unwrap();
    assert!(taken.starts_with(&format!("Port {port} is in use")), "{taken}");

    agent.token = "a-token".into();
    assert!(agent.call("ping", json!({})).await.is_ok());
    drop(server);
    assert!(agent.call("ping", json!({})).await.is_err());
    // The port is free again.
    let mut again = Server::start(port, "b".into(), agents.clone()).await;
    for _ in 0..50 {
        if again.is_ok() {
            break;
        }
        tokio::time::sleep(Duration::from_millis(20)).await;
        again = Server::start(port, "b".into(), agents.clone()).await;
    }
    assert_eq!(again.unwrap().port(), port);
}

#[tokio::test]
async fn agents_reach_only_what_is_shared_with_them() {
    let sign_in = "mongodb://localhost/?authMechanism=MONGODB-OIDC";
    let profiles = vec![
        profile("1", "mongodb://user:secret@127.0.0.1:1", "normal", true),
        profile("2", "mongodb://127.0.0.1:1", "normal", false),
        profile("3", sign_in, "normal", true),
    ];
    let (server, ..) = start(profiles).await;
    let mut agent = Agent::new(&server).await;
    let listed = agent.call("list_profiles", json!({})).await.unwrap();
    assert_eq!(listed, json!([{ "id": "1", "name": "Server 1" }, { "id": "3", "name": "Server 3" }]));
    for hidden in ["2", "4"] {
        let refused = agent.call("connect", json!({ "profile_id": hidden })).await;
        assert_eq!(refused, Err("profile not found".into()));
    }
    // It would put a sign-in page on the screen.
    let refused = agent.call("connect", json!({ "profile_id": "3" })).await.unwrap_err();
    assert!(refused.starts_with("interactive login required"), "{refused}");
    let refused = agent.call("list_databases", json!({ "connection_id": "x" })).await;
    assert_eq!(refused, Err("connection not found".into()));
}

fn server_uri() -> Option<String> {
    let uri = std::env::var("MQLENS_TEST_MONGO_URI").ok();
    if uri.is_none() {
        eprintln!("skipped: MQLENS_TEST_MONGO_URI is not set");
    }
    uri
}

/// The next write that waits for the person, or none if a call ends first.
async fn asked(events: &mut UnboundedReceiver<Event>) -> Write {
    loop {
        match tokio::time::timeout(Duration::from_secs(10), events.recv()).await.unwrap().unwrap() {
            Event::Write(write) => return write,
            Event::Called(_) => {}
        }
    }
}

#[tokio::test]
async fn agents_read_through_connections() {
    let Some(uri) = server_uri() else { return };
    let name = format!("mqlens_core_mcp_read_{}", std::process::id());
    let database = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let id = ObjectId::new();
    let mut people = vec![doc! { "_id": id, "name": "Ada", "n": 0 }];
    people.extend((1..80).map(|n| doc! { "name": "Bo", "n": n }));
    database.collection::<Document>("people").insert_many(people).await.unwrap();

    let shared = profile("1", &uri, "normal", true);
    let hidden = profile("2", &uri, "normal", false);
    let (server, agents, mut events) = start(vec![shared.clone(), hidden.clone()]).await;
    let mut agent = Agent::new(&server).await;

    // What the person opened is there too, unless it is not shared.
    let open = |profile: ConnectionProfile| async move {
        Arc::new(Connection::open(&profile, no_browser_opener()).await.unwrap())
    };
    let theirs = agents.share("1", open(shared).await);
    agents.share("2", open(hidden).await);
    let listed = agent.call("list_connections", json!({})).await.unwrap();
    let entry = |id: &Value, via: bool| json!({ "id": id, "profileId": "1", "name": "Server 1", "viaMcp": via, "mode": "normal" });
    assert_eq!(listed, json!([entry(&json!(theirs.id()), false)]));
    let ours = agent.call("connect", json!({ "profile_id": "1" })).await.unwrap()["connectionId"].take();
    let listed = agent.call("list_connections", json!({})).await.unwrap();
    assert_eq!(listed.as_array().unwrap().len(), 2);
    assert!(listed.as_array().unwrap().contains(&entry(&ours, true)));

    let at = |more: Value| {
        let mut all = json!({ "connection_id": ours, "database": name, "collection": "people" });
        all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        all
    };
    let databases = agent.call("list_databases", json!({ "connection_id": ours })).await.unwrap();
    assert!(databases.as_array().unwrap().contains(&json!(name)));
    let collections = agent.call("list_collections", json!({ "connection_id": ours, "database": name })).await;
    assert_eq!(collections.unwrap(), json!([{ "name": "people", "type": "collection" }]));

    let by_id = json!({ "filter": format!(r#"{{"_id":{{"$oid":"{}"}}}}"#, id.to_hex()), "include_count": true });
    let found = agent.call("find", at(by_id)).await.unwrap();
    let ada = json!({ "_id": { "$oid": id.to_hex() }, "name": "Ada", "n": 0 });
    assert_eq!(found, json!({ "documents": [ada], "count": 1 }));
    let sorted = json!({ "sort": r#"{"name":-1,"n":-1}"#, "projection": r#"{"_id":0,"n":1}"#, "limit": 2, "skip": 1 });
    let found = agent.call("find", at(sorted)).await.unwrap();
    assert_eq!(found, json!({ "documents": [{ "n": 78 }, { "n": 77 }] }));
    let many = agent.call("find", at(json!({ "limit": 70 }))).await.unwrap();
    assert_eq!(many["documents"].as_array().unwrap().len(), 50);
    assert!(many["truncated"].as_str().unwrap().contains("50 of 70"));
    assert!(agent.call("find", at(json!({ "filter": "{" }))).await.is_err());

    let pipeline = json!({ "pipeline": [{ "$match": { "name": "Bo" } }, { "$count": "n" }] });
    let counted = agent.call("aggregate", at(pipeline.clone())).await.unwrap();
    assert_eq!(counted, json!({ "documents": [{ "n": 79 }] }));
    let refusal = "aggregation stages $out/$merge are not allowed via MCP";
    for tool in ["aggregate", "explain"] {
        for writes in [json!({ "$out": "other" }), json!({ "$merge": { "into": "other" } })] {
            let refused = agent.call(tool, at(json!({ "pipeline": [writes] }))).await;
            assert_eq!(refused, Err(refusal.into()));
        }
    }
    let explained = agent.call("explain", at(pipeline)).await.unwrap();
    assert!(explained.to_string().contains("COLLSCAN"));
    let explained = agent.call("explain", at(json!({ "find_filter": r#"{"n":3}"# }))).await.unwrap();
    assert_eq!(explained["executionStats"]["nReturned"], 1);

    let schema = agent.call("schema_analysis", at(json!({ "sample_size": 5 }))).await.unwrap();
    assert!(schema.to_string().contains("\"name\""), "{schema}");
    let indexes = agent.call("list_indexes", at(json!({}))).await.unwrap();
    let index = &indexes[0];
    assert_eq!((&index["name"], &index["keys"]), (&json!("_id_"), &json!(r#"{"_id":1}"#)));
    assert!(index["sizeBytes"].as_i64().unwrap() > 0 && index["unique"] == false);

    // Each call is told, without what was looked for.
    let mut told = Vec::new();
    while let Ok(event) = events.try_recv() {
        if let Event::Called(call) = event {
            told.push(call);
        }
    }
    let find = told.iter().find(|call| call.tool == "find").unwrap();
    assert_eq!(
        (find.place.as_str(), find.said.as_str(), find.ok),
        (&*format!("Server 1, {name}.people"), "1 document", true)
    );
    let refused = told.iter().find(|call| call.tool == "explain").unwrap();
    assert_eq!((refused.said.as_str(), refused.ok), (refusal, false));
    assert!(told.iter().all(|call| !call.said.contains(&id.to_hex())));

    // An agent closes what an agent opened, and nothing else.
    let refused = agent.call("disconnect", json!({ "connection_id": theirs.id() })).await;
    assert_eq!(refused, Err("connection not found".into()));
    agent.call("disconnect", json!({ "connection_id": ours })).await.unwrap();
    assert!(agent.call("list_databases", json!({ "connection_id": ours })).await.is_err());
    // What the person closes is gone for agents as well.
    drop(theirs);
    assert_eq!(agent.call("list_connections", json!({})).await, Ok(json!([])));
    // And what agents opened closes with the server.
    agent.call("connect", json!({ "profile_id": "1" })).await.unwrap();
    drop(server);
    let again = Server::start(0, "a-token".into(), agents).await.unwrap();
    assert_eq!(Agent::new(&again).await.call("list_connections", json!({})).await, Ok(json!([])));
    database.drop().await.unwrap();
}

async fn allow(events: &mut UnboundedReceiver<Event>) {
    asked(events).await.answer.send(true).unwrap();
}

#[tokio::test]
async fn a_person_decides_each_write() {
    let Some(uri) = server_uri() else { return };
    let name = format!("mqlens_core_mcp_write_{}", std::process::id());
    let database = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let people = database.collection::<Document>("people");
    people.insert_many([doc! { "_id": 1, "a": 1 }, doc! { "_id": 2, "a": 1 }]).await.unwrap();
    let profiles = ["normal", "read_only", "confirm_destructive"].map(|mode| profile(mode, &uri, mode, true));
    let (server, _agents, mut events) = start(profiles.to_vec()).await;
    let mut agent = Agent::new(&server).await;
    let normal = agent.call("connect", json!({ "profile_id": "normal" })).await.unwrap()["connectionId"].take();
    let read_only = agent.call("connect", json!({ "profile_id": "read_only" })).await.unwrap()["connectionId"].take();
    let at = |id: &Value, more: Value| {
        let mut all = json!({ "connection_id": id, "database": name, "collection": "people", "_confirm": true });
        all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
        all
    };
    let update = json!({ "filter": { "a": 1 }, "update": { "$set": { "b": { "$date": "2026-01-01T00:00:00Z" } } } });

    // Refused before anyone is asked.
    let refused = agent.call("update_many", at(&read_only, update.clone())).await.unwrap_err();
    assert!(refused.to_lowercase().contains("read-only"), "{refused}");
    let mut unconfirmed = at(&normal, update.clone());
    unconfirmed["_confirm"] = json!(false);
    let refused = agent.call("update_many", unconfirmed).await.unwrap_err();
    assert!(refused.starts_with("Destructive operation blocked"), "{refused}");
    let replaces = at(&normal, json!({ "filter": {}, "update": { "a": 2 } }));
    assert!(agent.call("update_many", replaces).await.is_err());
    while let Ok(event) = events.try_recv() {
        assert!(!matches!(event, Event::Write(_)));
    }

    // Asked, with what would happen, and refused.
    let arguments = at(&normal, update);
    let (refused, _) = tokio::join!(agent.call("update_many", arguments.clone()), async {
        let write = asked(&mut events).await;
        assert_eq!((write.tool, write.connection.as_str()), ("update_many", "Server normal"));
        assert_eq!((write.namespace.as_str(), write.affects), (&*format!("{name}.people"), Affects::About(2)));
        assert!(write.what.contains("$set") && write.what.contains("ISODate"), "{}", write.what);
        assert_eq!(people.count_documents(doc! { "b": { "$exists": true } }).await.unwrap(), 0);
        write.answer.send(false).unwrap();
    });
    assert!(refused.unwrap_err().starts_with("update_many was refused by the user."));
    // Closing the question is no yes.
    let (refused, _) = tokio::join!(agent.call("update_many", arguments.clone()), async {
        drop(asked(&mut events).await);
    });
    assert!(refused.unwrap_err().starts_with("update_many was not confirmed by the user"));
    assert_eq!(people.count_documents(doc! { "b": { "$exists": true } }).await.unwrap(), 0);

    // One question at a time: a click on one must not land on the next.
    let mut second = Agent::new(&server).await;
    let (first, other, _) = tokio::join!(
        agent.call("update_many", arguments.clone()),
        second.call("update_many", arguments.clone()),
        async {
            let write = asked(&mut events).await;
            tokio::time::sleep(Duration::from_millis(300)).await;
            assert!(!matches!(events.try_recv(), Ok(Event::Write(_))));
            // Counted when it is shown, for much may have changed by then.
            people.insert_one(doc! { "_id": 9, "a": 1 }).await.unwrap();
            write.answer.send(false).unwrap();
            let write = asked(&mut events).await;
            assert_eq!(write.affects, Affects::About(3));
            write.answer.send(false).unwrap();
        }
    );
    assert!(first.is_err() && other.is_err());
    people.delete_one(doc! { "_id": 9 }).await.unwrap();

    // The person is told when nobody knows how much it is, and types the name
    // where the connection asks for that.
    let careful = agent.call("connect", json!({ "profile_id": "confirm_destructive" })).await.unwrap();
    let odd = json!({ "filter": { "$nothing": 1 }, "update": { "$set": { "b": 1 } } });
    let odd = at(&careful["connectionId"], odd);
    for tool in ["update_many", "delete_many"] {
        let (refused, _) = tokio::join!(agent.call(tool, odd.clone()), async {
            let write = asked(&mut events).await;
            assert_eq!((write.affects, write.type_name.as_deref()), (Affects::Unknown, Some("people")));
            write.answer.send(false).unwrap();
        });
        assert!(refused.is_err());
    }
    let insert = at(&careful["connectionId"], json!({ "document": { "a": 3 } }));
    let (refused, _) = tokio::join!(agent.call("insert_one", insert), async {
        let write = asked(&mut events).await;
        assert_eq!((write.affects, write.type_name), (Affects::New, None));
        write.answer.send(false).unwrap();
    });
    assert!(refused.is_err());

    let (done, _) = tokio::join!(agent.call("update_many", arguments), allow(&mut events));
    assert_eq!(done, Ok(json!({ "modifiedCount": 2 })));
    let changed = people.find_one(doc! { "_id": 1 }).await.unwrap().unwrap();
    assert!(changed.get_datetime("b").is_ok(), "{changed}");

    let id = ObjectId::new().to_hex();
    let insert = at(&normal, json!({ "document": { "_id": { "$oid": id }, "a": 3 } }));
    let (done, _) = tokio::join!(agent.call("insert_one", insert), allow(&mut events));
    assert_eq!(done, Ok(json!({ "insertedId": { "$oid": id } })));
    let index = at(&normal, json!({ "keys": { "b": 1, "a": -1 }, "unique": false, "sparse": true }));
    let (done, _) = tokio::join!(agent.call("create_index", index), allow(&mut events));
    assert_eq!(done, Ok(json!({ "name": "b_1_a_-1" })));
    let made = people.list_index_names().await.unwrap();
    assert_eq!(made, ["_id_", "b_1_a_-1"]);
    let delete = at(&normal, json!({ "filter": { "a": 1 } }));
    let (done, _) = tokio::join!(agent.call("delete_many", delete), allow(&mut events));
    assert_eq!(done, Ok(json!({ "deletedCount": 2 })));
    assert_eq!(people.count_documents(doc! {}).await.unwrap(), 1);

    // Nothing is written for an agent once it is turned off.
    let delete = at(&normal, json!({ "filter": {} }));
    let (refused, _) = tokio::join!(agent.call("delete_many", delete), async {
        let write = asked(&mut events).await;
        drop(server);
        let _ = write.answer.send(true);
    });
    assert!(refused.is_err());
    tokio::time::sleep(Duration::from_millis(200)).await;
    assert_eq!(people.count_documents(doc! {}).await.unwrap(), 1);
    database.drop().await.unwrap();
}
