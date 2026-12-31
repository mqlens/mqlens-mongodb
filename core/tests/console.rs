//! Managing an MQLens Server, against a stand-in and, where
//! `MQLENS_TEST_SERVER` names one, against a real server.
use mqlens_core::server::accounts;
use mqlens_core::server::console::{role_of, Console, Everything, Way};
use mqlens_core::server::fake::{Env, PASSWORD};
use mqlens_core::server::pb::mqlens::v1::{ConnectionGrant, OidcRoleMapping, OidcSettings};
use mqlens_core::server::signed_in::SignedIn;

fn grant(connection: &str, kind: &str, who: &str) -> ConnectionGrant {
    ConnectionGrant {
        connection_id: connection.into(),
        principal_type: kind.into(),
        principal_id: who.into(),
        ..Default::default()
    }
}

async fn console(env: &Env, role: &str) -> Result<Console, String> {
    env.fake.with(|fake| (fake.max_api_version, fake.console.my_roles) = (14, vec![role.into()]));
    SignedIn::with_password(&env.account, PASSWORD).await.unwrap().console().await
}

#[tokio::test]
async fn only_an_admin_gets_in() {
    let env = Env::new().await;
    for role in ["viewer", "operator"] {
        let error = console(&env, role).await.err().unwrap();
        assert!(error.contains("admin"), "{error}");
    }
    assert!(!console(&env, "admin").await.unwrap().is_owner());
    assert!(console(&env, "owner").await.unwrap().is_owner());
    let signed_in = SignedIn::with_password(&env.account, PASSWORD).await.unwrap();
    assert!(signed_in.manages().await);
    env.fake.with(|fake| fake.console.my_roles = vec!["operator".into()]);
    let signed_in = SignedIn::with_password(&env.account, PASSWORD).await.unwrap();
    assert!(!signed_in.manages().await);
}

#[tokio::test]
async fn people_are_added_and_changed() {
    let env = Env::new().await;
    let console = console(&env, "admin").await.unwrap();
    let before = console.people().await.unwrap().len();

    // The server takes an empty password, which would let anyone in.
    for (email, way, role, why) in [
        (" ", Way::Password("secret"), "viewer", "email"),
        ("a@acme.test", Way::Password(""), "viewer", "password"),
        ("a@acme.test", Way::Password("secret"), "reader", "role"),
    ] {
        let error = console.add_person(email, way, role).await.unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    assert_eq!(console.people().await.unwrap().len(), before);

    console.add_person(" new@acme.test ", Way::Password("secret"), "viewer").await.unwrap();
    console.add_person("okta@acme.test", Way::Provider("p1"), "operator").await.unwrap();
    let people = console.people().await.unwrap();
    let new = &people[before];
    assert_eq!((new.email.as_str(), role_of(new), new.status.as_str()), ("new@acme.test", "viewer", "active"));
    assert_eq!(people[before + 1].oidc_provider_ids, ["p1"]);

    // What this app does not know stays.
    let mut odd = new.clone();
    odd.roles = vec!["viewer".into(), "auditor".into(), "operator".into()];
    assert_eq!(role_of(&odd), "operator");
    console.set_role(&odd, "admin").await.unwrap();
    assert_eq!(console.people().await.unwrap()[before].roles, ["admin", "auditor"]);
    console.set_active(&new.id, false).await.unwrap();
    assert_eq!(console.people().await.unwrap()[before].status, "disabled");
    console.set_active(&new.id, true).await.unwrap();
    console.link(&new.id, "p1", true).await.unwrap();
    assert_eq!(console.people().await.unwrap()[before].oidc_provider_ids, ["p1"]);
    console.link(&new.id, "p1", false).await.unwrap();
    assert!(console.people().await.unwrap()[before].oidc_provider_ids.is_empty());
}

#[tokio::test]
async fn connections_are_added_and_shared() {
    let env = Env::new().await;
    let console = console(&env, "admin").await.unwrap();
    let uri = "mongodb://app:fixture-password@db.example.com";
    console.try_connection(uri).await.unwrap();
    env.fake.with(|fake| fake.console.unreachable = Some(format!("cannot reach {uri}")));
    let error = console.try_connection(uri).await.unwrap_err();
    assert!(error.contains("cannot reach") && !error.contains("fixture-password"), "{error}");

    let tags = vec!["orders".to_string()];
    for (uri, name, why) in [("db.example.com", "New", "connection string"), (uri, " ", "name")] {
        let error = console.add_connection(uri, name, "standalone", &tags).await.unwrap_err();
        assert!(error.contains(why), "{error}");
    }
    let id = console.add_connection(uri, " New ", "standalone", &tags).await.unwrap();
    let connections = console.connections().await.unwrap();
    let new = connections.iter().find(|one| one.id == id).unwrap();
    assert_eq!((new.name.as_str(), new.deployment_kind.as_str(), &new.tags), ("New", "standalone", &tags));

    let to = grant(&id, "role", "viewer");
    console.share(&to, true).await.unwrap();
    let shared = |grants: Vec<ConnectionGrant>| grants.iter().any(|one| one.principal_id == "viewer");
    assert!(shared(console.grants().await.unwrap()));
    console.share(&to, false).await.unwrap();
    assert!(!shared(console.grants().await.unwrap()));
    console.delete_connection(&id).await.unwrap();
    assert!(console.connections().await.unwrap().iter().all(|one| one.id != id));
}

fn settings(name: &str) -> OidcSettings {
    OidcSettings {
        name: name.into(),
        client_id: "mqlens".into(),
        role_mappings: vec![OidcRoleMapping { claim: "".into(), value: "dba".into(), role: "admin".into() }],
        session_hours: 12,
        ..Default::default()
    }
}

#[tokio::test]
async fn sign_in_providers_the_license_and_the_rest_are_told() {
    let env = Env::new().await;
    let console = console(&env, "owner").await.unwrap();
    let before = console.providers().await.unwrap().len();
    console.add_provider("https://id.example.com", "hush", settings("Entra ID")).await.unwrap();
    let added = console.providers().await.unwrap().remove(before);
    assert!(added.has_client_secret);
    // Unless it is typed, the secret stays as it is.
    console.change_provider(&added.id, None, settings("Entra")).await.unwrap();
    let changed = console.providers().await.unwrap().remove(before);
    assert_eq!((changed.settings.unwrap().name.as_str(), changed.has_client_secret), ("Entra", true));
    console.change_provider(&added.id, Some(""), settings("Entra")).await.unwrap();
    assert!(!console.providers().await.unwrap()[before].has_client_secret);
    console.remove_provider(&added.id).await.unwrap();
    assert_eq!(console.providers().await.unwrap().len(), before);
    console.try_issuer("https://id.example.com").await.unwrap();
    env.fake.with(|fake| fake.console.unreachable = Some("no such host".into()));
    assert_eq!(console.try_issuer("https://id.example.com").await.unwrap_err(), "no such host");

    let events = console.events(2, "").await.unwrap();
    assert_eq!(events.len(), 2);
    let one = console.events(500, &events[0].correlation_id).await.unwrap();
    assert!(one.iter().all(|event| event.correlation_id == events[0].correlation_id));
    assert_eq!(console.license().await.unwrap().state, "trial");
    assert_eq!(console.install_license(b"signed".to_vec()).await.unwrap().state, "licensed");
    let error = console.install_license(b"broken".to_vec()).await.unwrap_err();
    assert!(error.contains("not signed"), "{error}");
    assert_eq!(console.settings().await.unwrap().tools.len(), 3);
    assert_eq!(console.servers().await.unwrap()[0].role, "single");
}

#[tokio::test]
async fn what_an_older_server_lacks_is_said() {
    let env = Env::new().await;
    env.fake.with(|fake| (fake.max_api_version, fake.console.my_roles) = (9, vec!["owner".into()]));
    let console = SignedIn::with_password(&env.account, PASSWORD).await.unwrap().console().await.unwrap();
    console.people().await.unwrap();
    for (what, told) in [
        ("settings", console.settings().await.map(drop)),
        ("providers", console.providers().await.map(drop)),
        ("license", console.license().await.map(drop)),
        ("servers", console.servers().await.map(drop)),
        ("deactivating", console.set_active("u2", false).await),
        ("linking", console.link("u2", "p1", true).await),
        ("a provider's person", console.add_person("a@b.test", Way::Provider("p1"), "viewer").await),
    ] {
        let error = told.expect_err(what);
        assert!(error.contains("Update MQLens Server"), "{what}: {error}");
    }
}

#[tokio::test]
async fn all_is_read_at_once() {
    let env = Env::new().await;
    let console = console(&env, "admin").await.unwrap();
    let all = console.everything(2).await.unwrap();
    assert_eq!((all.people.len(), all.connections.len(), all.events.len()), (4, 1, 2));
    assert_eq!(all.license.as_ref().unwrap().seats_limit, 25);

    let reach = |email: &str| all.reach(all.people.iter().find(|one| one.email == email).unwrap());
    assert_eq!(reach("owner@acme.test"), [("Production".to_string(), "Always")]);
    assert!(reach("sam@acme.test").is_empty());
    let mut operator = all.people[2].clone();
    operator.roles = vec!["operator".into()];
    assert_eq!(all.reach(&operator)[0].1, "Through their role");

    // An older server lacks some, and the rest is there.
    env.fake.with(|fake| fake.max_api_version = 9);
    let console = SignedIn::with_password(&env.account, PASSWORD).await.unwrap().console().await.unwrap();
    let all = console.everything(500).await.unwrap();
    assert!(all.settings.is_err() && all.people.len() == 4);
}

#[tokio::test]
async fn what_needs_a_look_is_found() {
    const DAY: i64 = 24 * 60 * 60;
    let env = Env::new().await;
    let console = console(&env, "admin").await.unwrap();
    let mut all = console.everything(500).await.unwrap();
    let now = 1_700_000_400;
    let looks = |all: &Everything| all.needs_a_look(now);
    assert_eq!(
        looks(&all),
        ["mongorestore is missing on the server. What needs it fails until it is installed there."]
    );

    all.settings.as_mut().unwrap().tools.clear();
    assert!(looks(&all).is_empty());
    all.license.as_mut().unwrap().expires_at = now + 20 * DAY;
    assert!(looks(&all)[0].starts_with("The license ends"));
    all.license.as_mut().unwrap().read_only = true;
    assert!(looks(&all)[0].starts_with("The server is read-only"));
    all.license.as_mut().unwrap().problem = "It is for another server.".into();
    assert!(looks(&all)[0].contains("another server"));

    all.license = Err("too old".into());
    all.servers.as_mut().unwrap()[0].status = "not ready".into();
    assert!(looks(&all)[0].contains("not taking new work"));
    all.servers.as_mut().unwrap()[0].status = "unreachable".into();
    assert!(looks(&all)[0].contains("does not answer"));
    all.servers.as_mut().unwrap().clear();

    let failed = all.events[0].clone();
    all.events = vec![failed.clone(), failed.clone(), failed.clone()];
    assert_eq!(looks(&all), ["sam@acme.test failed 3 times in the last day."]);
    all.events[0].ts = now - 2 * DAY;
    assert!(looks(&all).is_empty());
}

#[tokio::test]
async fn events_are_told_in_words_and_as_csv() {
    let env = Env::new().await;
    let console = console(&env, "admin").await.unwrap();
    let mut all = console.everything(500).await.unwrap();
    let told = all.tell(&all.events[1]);
    assert_eq!(told[1..], ["owner@acme.test", "Production", "Create user", "orders.customers", "Done"]);
    assert_eq!(all.tell(&all.events[0])[3..], ["Drop collection", "orders.customers", "Failed"]);
    // Of the server itself, by who is gone, and about someone.
    all.events[1].connection_id.clear();
    all.events[1].actor = "u9".into();
    (all.events[1].db, all.events[1].coll) = Default::default();
    all.events[1].summary = "user:u3".into();
    assert_eq!(all.tell(&all.events[1])[1..], ["u9", "Server", "Create user", "sam@acme.test", "Done"]);

    // A spreadsheet would run it.
    all.events[2].coll = "=1+1".into();
    all.events[2].db.clear();
    all.events[2].summary = "a, b".into();
    let csv = all.csv(&[2]).unwrap();
    let lines: Vec<_> = csv.lines().collect();
    assert!(lines[0].starts_with("time,person,connection,operation,"), "{csv}");
    assert!(lines[1].starts_with("2023-11-14T22:15:00Z,ops@acme.test,Production,find,,'=1+1,\"a, b\","), "{csv}");
    assert_eq!(lines.len(), 2);
}

/// Of everyone on the throwaway server.
const REAL_PASSWORD: &str = "fixture-password";

/// What the stand-in cannot tell.
#[tokio::test]
async fn a_real_server_is_managed() {
    let Ok(url) = std::env::var("MQLENS_TEST_SERVER") else { return };
    let account = |email: &str| {
        accounts::ServerAccountInput {
            name: "Real".into(),
            url: url.clone(),
            tenant: "acme".into(),
            email: email.into(),
            allow_insecure_http: true,
            ..Default::default()
        }
        .into_account()
        .unwrap()
    };
    let signed_in = SignedIn::with_password(&account("owner@acme.test"), REAL_PASSWORD).await.unwrap();
    let console = signed_in.console().await.unwrap();
    assert!(console.is_owner());

    let email = format!("person-{}@acme.test", std::process::id());
    console.add_person(&email, Way::Password(REAL_PASSWORD), "viewer").await.unwrap();
    let find = async || console.people().await.unwrap().into_iter().find(|one| one.email == email).unwrap();
    let person = find().await;
    let theirs = SignedIn::with_password(&account(&email), REAL_PASSWORD).await.unwrap();
    assert!(!theirs.manages().await);

    let id = console.add_connection("mongodb://127.0.0.1:1", "Test of 1.5", "standalone", &[]).await.unwrap();
    assert!(console.try_connection("mongodb://127.0.0.1:1/?serverSelectionTimeoutMS=100").await.is_err());
    let has_it = async || theirs.connections().await.map(|all| all.iter().any(|one| one.id == id));
    assert!(!has_it().await.unwrap());
    console.share(&grant(&id, "user", &person.id), true).await.unwrap();
    assert!(has_it().await.unwrap());
    console.set_role(&person, "admin").await.unwrap();
    assert_eq!(role_of(&find().await), "admin");
    // Their sign-in is over.
    assert!(has_it().await.is_err());
    console.set_active(&person.id, false).await.unwrap();
    assert_ne!(find().await.status, "active");
    console.delete_connection(&id).await.unwrap();
    assert!(console.grants().await.unwrap().iter().all(|one| one.connection_id != id));

    let name = format!("Test {}", std::process::id());
    let error = console.add_provider("http://id.example.com", "", settings(&name)).await.unwrap_err();
    assert!(error.contains("https"), "{error}");
    console.add_provider("https://id.example.com", "hush", settings(&name)).await.unwrap();
    let is_it = |one: &OidcSettings| one.name == name;
    let all = console.providers().await.unwrap();
    let added = all.iter().find(|one| one.settings.as_ref().is_some_and(is_it)).unwrap();
    console.change_provider(&added.id, None, settings(&name)).await.unwrap();
    console.remove_provider(&added.id).await.unwrap();

    let events = console.events(50, "").await.unwrap();
    assert!(events.iter().any(|event| event.op == "admin_create_user" && event.summary == email));
    console.license().await.unwrap();
    assert!(console.install_license(b"broken".to_vec()).await.is_err());
    assert!(console.settings().await.unwrap().tools.iter().any(|tool| tool.name == "mongodump"));
    assert!(console.servers().await.unwrap()[0].this_node);
}
