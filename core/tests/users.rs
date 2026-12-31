use mongodb::bson::{doc, Document};
use mqlens_core::connect::Connection;
use mqlens_core::oidc_login::no_browser_opener;
use mqlens_core::users::{Access, Role, RoleName, User};

const PASSWORD: &str = "fixture-password";

async fn open(uri: &str, mode: &str) -> Result<Connection, String> {
    let profile = serde_json::json!({ "id": "x", "name": "x", "uri": uri, "connection_mode": mode });
    Connection::open(&serde_json::from_value(profile).unwrap(), no_browser_opener()).await
}

fn role(name: &str, database: &str) -> RoleName {
    RoleName { name: name.into(), database: database.into() }
}

fn user(access: &Access, name: &str) -> Option<User> {
    access.users.iter().find(|user| user.name == name).cloned()
}

fn made(access: &Access, name: &RoleName) -> Option<Role> {
    access.roles.iter().find(|role| role.name == *name).cloned()
}

/// `uri` with another user, who signs in at `database`.
fn signed_in(uri: &str, name: &str, password: &str, database: &str) -> String {
    let host = uri.trim_start_matches("mongodb://").rsplit('@').next().unwrap();
    format!("mongodb://{name}:{password}@{}/?authSource={database}", host.split('/').next().unwrap())
}

#[tokio::test]
async fn users_and_roles_are_made_changed_and_dropped() {
    let Ok(uri) = std::env::var("MQLENS_TEST_AUTH_URI") else {
        return;
    };
    let name = format!("mqlens_core_users_{}", std::process::id());
    let db = mongodb::Client::with_uri_str(&uri).await.unwrap().database(&name);
    let connection = open(&uri, "normal").await.unwrap();
    let read = role("read", &name);

    // The database has nothing in it, and still its users and roles are listed.
    connection.create_user(&name, "ann", PASSWORD, std::slice::from_ref(&read)).await.unwrap();
    let ann = user(&connection.access().await.unwrap(), "ann").unwrap();
    assert_eq!((ann.database.as_str(), ann.roles.as_slice()), (name.as_str(), [read.clone()].as_slice()));
    assert_eq!(ann.methods, ["SCRAM-SHA-1", "SCRAM-SHA-256"]);
    open(&signed_in(&uri, "ann", PASSWORD, &name), "normal").await.unwrap();

    let refused = connection.create_user(&name, "bo", "", &[]).await.unwrap_err();
    assert_eq!(refused, "Type a password.");
    let refused = connection.create_user(&name, " ", PASSWORD, &[]).await.unwrap_err();
    assert_eq!(refused, "Type a name.");
    let refused = connection.create_user(&name, "ann", PASSWORD, &[]).await.unwrap_err();
    assert!(refused.contains("already exists") && !refused.contains(PASSWORD), "{refused}");
    // Those who sign in elsewhere have no password here.
    connection.create_user("$external", &format!("CN={name}"), "", &[]).await.unwrap();
    let outside = user(&connection.access().await.unwrap(), &format!("CN={name}")).unwrap();
    connection.drop_user(&outside).await.unwrap();

    // Changing one thing leaves the rest.
    db.run_command(doc! { "updateUser": "ann", "customData": { "a": 1 } }).await.unwrap();
    let write = role("readWrite", &name);
    connection.change_user(&ann, "", std::slice::from_ref(&write)).await.unwrap();
    let ann = user(&connection.access().await.unwrap(), "ann").unwrap();
    assert_eq!(ann.roles, [write]);
    open(&signed_in(&uri, "ann", PASSWORD, &name), "normal").await.unwrap();
    // Someone else gives ann a role, which a new password does not take away.
    db.run_command(doc! { "grantRolesToUser": "ann", "roles": ["dbAdmin"] }).await.unwrap();
    connection.change_user(&ann, "another-fixture", &ann.roles).await.unwrap();
    assert!(open(&signed_in(&uri, "ann", PASSWORD, &name), "normal").await.is_err());
    open(&signed_in(&uri, "ann", "another-fixture", &name), "normal").await.unwrap();
    let ann = user(&connection.access().await.unwrap(), "ann").unwrap();
    assert_eq!(ann.roles.len(), 2);
    let told: Document = db.run_command(doc! { "usersInfo": "ann" }).await.unwrap();
    let told = told.get_array("users").unwrap()[0].as_document().unwrap();
    assert_eq!(told.get_document("customData").unwrap(), &doc! { "a": 1 });

    // A role goes back as it came, also what it may do beyond collections.
    let clerk = role("clerk", &name);
    let text = format!(
        "{{ privileges: [{{ resource: {{ db: '{name}', collection: 'a' }}, actions: ['find'] }}], \
         authenticationRestrictions: [{{ clientSource: ['0.0.0.0/0'] }}] }}"
    );
    connection.create_role(&clerk, &text).await.unwrap();
    let access = connection.access().await.unwrap();
    let before = made(&access, &clerk).unwrap();
    assert!(before.text.contains("clientSource") && before.text.contains("\"find\""), "{}", before.text);
    assert!(!before.text.contains("inherited") && !before.text.contains("isBuiltin"), "{}", before.text);
    let after = before.text.replace("\"find\"", "\"find\", \"insert\"");
    connection.change_role(&before, &after).await.unwrap();
    assert_eq!(made(&connection.access().await.unwrap(), &clerk).unwrap().text, after);
    // What is taken out is gone.
    connection.change_role(&Role { text: after, ..before }, "{ roles: ['read'] }").await.unwrap();
    let clerk = made(&connection.access().await.unwrap(), &clerk).unwrap();
    assert_eq!(clerk.roles, [read]);
    assert!(!clerk.text.contains("clientSource") && !clerk.text.contains("find"), "{}", clerk.text);
    let refused = connection.change_role(&clerk, "{ role: [] }").await.unwrap_err();
    assert!(refused.starts_with("A role has privileges, roles and authenticationRestrictions, not role"), "{refused}");

    assert_eq!(access.unread, None);
    // The roles to choose from in a database, those made here too.
    let here = access.roles_of(&name);
    assert!(["clerk", "read", "userAdmin"].iter().all(|role| here.iter().any(|name| name == role)), "{here:?}");
    assert!(!here.iter().any(|name| name == "clusterAdmin"));
    assert!(access.roles_of("admin").iter().any(|name| name == "clusterAdmin"));
    // Those are for servers among themselves.
    assert!(!access.roles_of("admin").iter().any(|name| name.starts_with("__")));
    assert!(access.roles_of("not_there_yet").iter().any(|name| name == "readWrite"));

    // One who sees a single database is shown what there is in it.
    let manager = [role("userAdmin", &name), role("readWrite", &name)];
    connection.create_user(&name, "sam", PASSWORD, &manager).await.unwrap();
    db.collection("a").insert_one(doc! {}).await.unwrap();
    let limited = open(&signed_in(&uri, "sam", PASSWORD, &name), "normal").await.unwrap();
    let access = limited.access().await.unwrap();
    assert!(user(&access, "ann").is_some() && user(&access, "root").is_none());
    assert_eq!(access.roles.len(), 1);
    assert!(access.unread.is_some());
    assert!(access.roles_of(&name).iter().any(|name| name == "readWrite"));
    // And one who may see none is told so.
    let blind = open(&signed_in(&uri, "ann", "another-fixture", &name), "normal").await.unwrap();
    assert!(blind.access().await.unwrap_err().contains("not authorized"));

    // On a read-only connection nothing changes.
    let reader = open(&uri, "read_only").await.unwrap();
    let refusals = [
        reader.create_user(&name, "x", PASSWORD, &[]).await,
        reader.change_user(&ann, "x", &[]).await,
        reader.drop_user(&ann).await,
        reader.create_role(&role("x", &name), "{}").await,
        reader.change_role(&clerk, "{}").await,
        reader.drop_role(&clerk.name).await,
    ];
    assert!(refusals.into_iter().all(|refused| refused.is_err_and(|why| why.contains("read-only"))));

    connection.drop_role(&clerk.name).await.unwrap();
    connection.drop_user(&ann).await.unwrap();
    let access = connection.access().await.unwrap();
    assert!(user(&access, "ann").is_none() && made(&access, &clerk.name).is_none());
    assert!(connection.drop_user(&ann).await.is_err());
    db.run_command(doc! { "dropAllUsersFromDatabase": 1 }).await.unwrap();
    db.drop().await.unwrap();
}
