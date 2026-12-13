//! MongoDB user & role management: list/create/update/drop database users and
//! list grantable roles. Live commands run against the real client; mock
//! connections return synthetic users/roles so the view works in demo mode.

use crate::write_guard::{guard_writable, WriteOp};
use crate::{connection_is_mock, AppState};
use mongodb::bson::{doc, Bson, Document};
use serde::{Deserialize, Serialize};

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoleSpec {
    pub role: String,
    pub db: String,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct MongoUser {
    pub user: String,
    pub db: String,
    pub roles: Vec<RoleSpec>,
    pub mechanisms: Vec<String>,
}

#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct RoleInfo {
    pub role: String,
    pub db: String,
    pub is_builtin: bool,
}

fn parse_role_array(value: Option<&Bson>) -> Vec<RoleSpec> {
    value
        .and_then(|b| b.as_array())
        .map(|arr| {
            arr.iter()
                .filter_map(|b| b.as_document())
                .filter_map(|d| {
                    Some(RoleSpec {
                        role: d.get_str("role").ok()?.to_string(),
                        db: d.get_str("db").ok()?.to_string(),
                    })
                })
                .collect()
        })
        .unwrap_or_default()
}

fn parse_user(d: &Document) -> MongoUser {
    MongoUser {
        user: d.get_str("user").unwrap_or_default().to_string(),
        db: d.get_str("db").unwrap_or_default().to_string(),
        roles: parse_role_array(d.get("roles")),
        mechanisms: d
            .get_array("mechanisms")
            .map(|arr| {
                arr.iter()
                    .filter_map(|b| b.as_str().map(str::to_string))
                    .collect()
            })
            .unwrap_or_default(),
    }
}

fn validate_roles(roles: &[RoleSpec]) -> Result<(), String> {
    if roles
        .iter()
        .any(|r| r.role.trim().is_empty() || r.db.trim().is_empty())
    {
        return Err("Every role needs both a role name and a database".to_string());
    }
    Ok(())
}

fn roles_to_bson(roles: &[RoleSpec]) -> Vec<Bson> {
    roles
        .iter()
        .map(|r| Bson::Document(doc! { "role": &r.role, "db": &r.db }))
        .collect()
}

/// One privilege of a custom role. `resource` is kept as the server sent it
/// (`{db, collection}`, `{cluster: true}`, `{anyResource: true}`, ...), so a
/// resource the editor does not model goes back to `updateRole` untouched.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Privilege {
    pub resource: serde_json::Value,
    pub actions: Vec<String>,
}

/// A user-defined role: its own privileges and the roles it inherits from.
#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct CustomRole {
    pub role: String,
    pub db: String,
    pub privileges: Vec<Privilege>,
    pub roles: Vec<RoleSpec>,
}

fn user_roles_command(verb: &str, username: &str, roles: &[RoleSpec]) -> Result<Document, String> {
    if username.trim().is_empty() {
        return Err("Username is required".to_string());
    }
    if roles.is_empty() {
        return Err("Choose at least one role".to_string());
    }
    validate_roles(roles)?;
    Ok(doc! { verb: username, "roles": roles_to_bson(roles) })
}

fn grant_roles_command(username: &str, roles: &[RoleSpec]) -> Result<Document, String> {
    user_roles_command("grantRolesToUser", username, roles)
}

fn revoke_roles_command(username: &str, roles: &[RoleSpec]) -> Result<Document, String> {
    user_roles_command("revokeRolesFromUser", username, roles)
}

/// `createRole`/`updateRole`: both always carry `privileges` and `roles`, so
/// an update replaces the role's whole definition with what the editor holds.
fn role_command(
    verb: &str,
    role: &str,
    privileges: &[Privilege],
    roles: &[RoleSpec],
) -> Result<Document, String> {
    if role.trim().is_empty() {
        return Err("Role name is required".to_string());
    }
    let mut out = Vec::with_capacity(privileges.len());
    for p in privileges {
        let resource = match Bson::try_from(p.resource.clone()) {
            Ok(Bson::Document(d)) => d,
            _ => return Err("Every privilege needs a resource".to_string()),
        };
        if p.actions.iter().all(|a| a.trim().is_empty()) {
            return Err("Every privilege needs at least one action".to_string());
        }
        let actions: Vec<&str> = p.actions.iter().map(|a| a.trim()).filter(|a| !a.is_empty()).collect();
        out.push(Bson::Document(doc! { "resource": resource, "actions": actions }));
    }
    validate_roles(roles)?;
    Ok(doc! { verb: role, "privileges": out, "roles": roles_to_bson(roles) })
}

fn create_role_command(role: &str, privileges: &[Privilege], roles: &[RoleSpec]) -> Result<Document, String> {
    role_command("createRole", role, privileges, roles)
}

fn update_role_command(role: &str, privileges: &[Privilege], roles: &[RoleSpec]) -> Result<Document, String> {
    role_command("updateRole", role, privileges, roles)
}

/// The user-defined roles in a `rolesInfo` reply run with `showPrivileges`.
fn custom_roles_from(reply: &Document) -> Vec<CustomRole> {
    let Ok(roles) = reply.get_array("roles") else { return vec![] };
    roles
        .iter()
        .filter_map(|b| b.as_document())
        .filter(|d| !d.get_bool("isBuiltin").unwrap_or(false))
        .filter_map(|d| {
            Some(CustomRole {
                role: d.get_str("role").ok()?.to_string(),
                db: d.get_str("db").ok()?.to_string(),
                privileges: d
                    .get_array("privileges")
                    .map(|arr| {
                        arr.iter()
                            .filter_map(|b| b.as_document())
                            .map(|p| Privilege {
                                resource: p
                                    .get_document("resource")
                                    .map(|r| Bson::Document(r.clone()).into_relaxed_extjson())
                                    .unwrap_or(serde_json::Value::Null),
                                actions: p
                                    .get_array("actions")
                                    .map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect())
                                    .unwrap_or_default(),
                            })
                            .collect()
                    })
                    .unwrap_or_default(),
                roles: parse_role_array(d.get("roles")),
            })
        })
        .collect()
}

// ── Mock data (demo connections) ──────────────────────────────────────────────

fn mock_users() -> Vec<MongoUser> {
    vec![
        MongoUser {
            user: "admin".into(),
            db: "admin".into(),
            roles: vec![RoleSpec { role: "root".into(), db: "admin".into() }],
            mechanisms: vec!["SCRAM-SHA-256".into()],
        },
        MongoUser {
            user: "app_user".into(),
            db: "sales_db".into(),
            roles: vec![RoleSpec { role: "readWrite".into(), db: "sales_db".into() }],
            mechanisms: vec!["SCRAM-SHA-1".into(), "SCRAM-SHA-256".into()],
        },
        MongoUser {
            user: "analyst".into(),
            db: "sales_db".into(),
            roles: vec![RoleSpec { role: "read".into(), db: "sales_db".into() }],
            mechanisms: vec!["SCRAM-SHA-256".into()],
        },
    ]
}

fn mock_roles(database: &str) -> Vec<RoleInfo> {
    let builtin = [
        "read",
        "readWrite",
        "dbAdmin",
        "dbOwner",
        "userAdmin",
        "clusterAdmin",
        "readAnyDatabase",
        "readWriteAnyDatabase",
        "userAdminAnyDatabase",
        "dbAdminAnyDatabase",
        "root",
    ];
    builtin
        .iter()
        .map(|r| RoleInfo { role: (*r).to_string(), db: database.to_string(), is_builtin: true })
        .collect()
}

// ── Async command impls ───────────────────────────────────────────────────────

/// List users of one database, or of every database (`usersInfo.forAllDBs`,
/// run on `admin`) when `database` is `None`.
pub async fn list_users_impl(
    state: &AppState,
    id: &str,
    database: Option<&str>,
) -> Result<Vec<MongoUser>, String> {
    let started = std::time::Instant::now();
    let result = list_users_impl_inner(state, id, database).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        database,
        None,
        "list_users",
        crate::audit::OpClass::ReadOther,
        None,
        started,
        &format!("listUsers {}", database.unwrap_or("admin")),
        None,
        &result,
    );
    result
}

async fn list_users_impl_inner(
    state: &AppState,
    id: &str,
    database: Option<&str>,
) -> Result<Vec<MongoUser>, String> {
    if connection_is_mock(state, id)? {
        let users = mock_users();
        return Ok(match database {
            Some(db) => users.into_iter().filter(|u| u.db == db).collect(),
            None => users,
        });
    }
    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            return crate::server::ops::users::list_users(state, &conn, database).await;
        }
    };
    let (db_name, users_info) = match database {
        Some(db) => (db.to_string(), Bson::Int32(1)),
        None => ("admin".to_string(), Bson::Document(doc! { "forAllDBs": true })),
    };
    let raw = client
        .database(&db_name)
        .run_command(doc! { "usersInfo": users_info })
        .await
        .map_err(|e| format!("usersInfo failed: {}", e))?;
    let users = raw
        .get_array("users")
        .map_err(|_| "usersInfo returned no users".to_string())?;
    Ok(users
        .iter()
        .filter_map(|b| b.as_document())
        .map(parse_user)
        .collect())
}

pub async fn create_user_impl(
    state: &AppState,
    id: &str,
    database: &str,
    username: &str,
    password: &str,
    roles: &[RoleSpec],
) -> Result<(), String> {
    let started = std::time::Instant::now();
    let result = create_user_inner(state, id, database, username, password, roles).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        None,
        "create_user",
        crate::audit::OpClass::Write,
        None,
        started,
        &format!("createUser {database}.{username}"),
        None,
        &result,
    );
    result
}

async fn create_user_inner(
    state: &AppState,
    id: &str,
    database: &str,
    username: &str,
    password: &str,
    roles: &[RoleSpec],
) -> Result<(), String> {
    guard_writable(state, id, WriteOp::UserWrite, false)?;

    if username.trim().is_empty() {
        return Err("Username is required".to_string());
    }
    if password.is_empty() {
        return Err("Password is required".to_string());
    }
    validate_roles(roles)?;
    if connection_is_mock(state, id)? {
        return Ok(());
    }
    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            use crate::server::ops::users;
            return users::create_user(state, &conn, database, username, password, roles).await;
        }
    };
    client
        .database(database)
        .run_command(doc! {
            "createUser": username,
            "pwd": password,
            "roles": roles_to_bson(roles),
        })
        .await
        .map(|_| ())
        .map_err(|e| format!("Failed to create user: {}", e))
}

/// Update a user's password and/or replace its role set. At least one of the
/// two must be provided.
pub async fn update_user_impl(
    state: &AppState,
    id: &str,
    database: &str,
    username: &str,
    password: Option<&str>,
    roles: Option<&[RoleSpec]>,
) -> Result<(), String> {
    let started = std::time::Instant::now();
    let result = update_user_inner(state, id, database, username, password, roles).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        None,
        "update_user",
        crate::audit::OpClass::Write,
        None,
        started,
        &format!("updateUser {database}.{username}"),
        None,
        &result,
    );
    result
}

async fn update_user_inner(
    state: &AppState,
    id: &str,
    database: &str,
    username: &str,
    password: Option<&str>,
    roles: Option<&[RoleSpec]>,
) -> Result<(), String> {
    guard_writable(state, id, WriteOp::UserWrite, false)?;

    if username.trim().is_empty() {
        return Err("Username is required".to_string());
    }
    if password.map_or(true, str::is_empty) && roles.is_none() {
        return Err("Nothing to update: provide a new password and/or roles".to_string());
    }
    if let Some(roles) = roles {
        validate_roles(roles)?;
    }
    if connection_is_mock(state, id)? {
        return Ok(());
    }
    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            use crate::server::ops::users;
            return users::update_user(state, &conn, database, username, password, roles).await;
        }
    };
    let mut cmd = doc! { "updateUser": username };
    if let Some(pwd) = password.filter(|p| !p.is_empty()) {
        cmd.insert("pwd", pwd);
    }
    if let Some(roles) = roles {
        cmd.insert("roles", roles_to_bson(roles));
    }
    client
        .database(database)
        .run_command(cmd)
        .await
        .map(|_| ())
        .map_err(|e| format!("Failed to update user: {}", e))
}

pub async fn drop_user_impl(
    state: &AppState,
    id: &str,
    database: &str,
    username: &str,
) -> Result<(), String> {
    let started = std::time::Instant::now();
    let result = drop_user_inner(state, id, database, username).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        None,
        "drop_user",
        crate::audit::OpClass::Write,
        None,
        started,
        &format!("dropUser {database}.{username}"),
        None,
        &result,
    );
    result
}

async fn drop_user_inner(
    state: &AppState,
    id: &str,
    database: &str,
    username: &str,
) -> Result<(), String> {
    guard_writable(state, id, WriteOp::UserWrite, false)?;

    if username.trim().is_empty() {
        return Err("Username is required".to_string());
    }
    if connection_is_mock(state, id)? {
        return Ok(());
    }
    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            use crate::server::ops::users;
            return users::drop_user(state, &conn, database, username).await;
        }
    };
    client
        .database(database)
        .run_command(doc! { "dropUser": username })
        .await
        .map(|_| ())
        .map_err(|e| format!("Failed to drop user: {}", e))
}

/// List roles grantable on a database, including built-in roles.
pub async fn list_roles_impl(
    state: &AppState,
    id: &str,
    database: &str,
) -> Result<Vec<RoleInfo>, String> {
    let started = std::time::Instant::now();
    let result = list_roles_impl_inner(state, id, database).await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        None,
        "list_roles",
        crate::audit::OpClass::ReadOther,
        None,
        started,
        &format!("listRoles {database}"),
        None,
        &result,
    );
    result
}

async fn list_roles_impl_inner(
    state: &AppState,
    id: &str,
    database: &str,
) -> Result<Vec<RoleInfo>, String> {
    if connection_is_mock(state, id)? {
        return Ok(mock_roles(database));
    }
    let client = match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => client,
        crate::server::remote::Route::Remote(conn) => {
            return crate::server::ops::users::list_roles(state, &conn, database).await;
        }
    };
    let raw = client
        .database(database)
        .run_command(doc! { "rolesInfo": 1, "showBuiltinRoles": true })
        .await
        .map_err(|e| format!("rolesInfo failed: {}", e))?;
    let roles = raw
        .get_array("roles")
        .map_err(|_| "rolesInfo returned no roles".to_string())?;
    Ok(roles
        .iter()
        .filter_map(|b| b.as_document())
        .filter_map(|d| {
            Some(RoleInfo {
                role: d.get_str("role").ok()?.to_string(),
                db: d.get_str("db").ok()?.to_string(),
                is_builtin: d.get_bool("isBuiltin").unwrap_or(false),
            })
        })
        .collect())
}

// ── Role grants and custom roles (desktop-direct only) ───────────────────────
//
// MQLens Server has no RPC for these yet, so each refuses a server connection
// first (`routes::USER_ROLES`), before any work.

/// The driver client of a direct connection; a server connection was refused
/// before this is reached.
fn direct_client(state: &AppState, id: &str) -> Result<mongodb::Client, String> {
    match crate::server::remote::route(state, id)? {
        crate::server::remote::Route::Local(client) => Ok(client),
        crate::server::remote::Route::Remote(_) => Err(crate::server::routes::USER_ROLES.to_string()),
    }
}

/// One write to a user or role: refused on a read-only connection, checked,
/// a no-op on the sample server, and audited under `op`.
async fn user_admin_write(
    state: &AppState,
    id: &str,
    database: &str,
    op: &str,
    summary: String,
    failure: &str,
    command: Result<Document, String>,
) -> Result<(), String> {
    let started = std::time::Instant::now();
    let result = async {
        guard_writable(state, id, WriteOp::UserWrite, false)?;
        let command = command?;
        if connection_is_mock(state, id)? {
            return Ok(());
        }
        direct_client(state, id)?
            .database(database)
            .run_command(command)
            .await
            .map(|_| ())
            .map_err(|e| format!("{failure}: {e}"))
    }
    .await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        None,
        op,
        crate::audit::OpClass::Write,
        None,
        started,
        &summary,
        None,
        &result,
    );
    result
}

fn role_names(roles: &[RoleSpec]) -> String {
    roles.iter().map(|r| format!("{}@{}", r.role, r.db)).collect::<Vec<_>>().join(", ")
}

/// Add roles to a user, keeping the ones it has (`grantRolesToUser`).
pub async fn grant_roles_impl(
    state: &AppState,
    id: &str,
    database: &str,
    username: &str,
    roles: &[RoleSpec],
) -> Result<(), String> {
    crate::server::routes::refuse_deferred(state, "grant_roles", &[id])?;
    let summary = format!("grantRolesToUser {database}.{username} [{}]", role_names(roles));
    let command = grant_roles_command(username, roles);
    user_admin_write(state, id, database, "grant_roles", summary, "Failed to grant roles", command).await
}

/// Take roles from a user, leaving the rest (`revokeRolesFromUser`).
pub async fn revoke_roles_impl(
    state: &AppState,
    id: &str,
    database: &str,
    username: &str,
    roles: &[RoleSpec],
) -> Result<(), String> {
    crate::server::routes::refuse_deferred(state, "revoke_roles", &[id])?;
    let summary = format!("revokeRolesFromUser {database}.{username} [{}]", role_names(roles));
    let command = revoke_roles_command(username, roles);
    user_admin_write(state, id, database, "revoke_roles", summary, "Failed to revoke roles", command).await
}

pub async fn create_role_impl(
    state: &AppState,
    id: &str,
    database: &str,
    role: &str,
    privileges: &[Privilege],
    roles: &[RoleSpec],
) -> Result<(), String> {
    crate::server::routes::refuse_deferred(state, "create_role", &[id])?;
    let command = create_role_command(role, privileges, roles);
    let summary = format!("createRole {database}.{role}");
    user_admin_write(state, id, database, "create_role", summary, "Failed to create role", command).await
}

/// Replace a role's privileges and inherited roles with the ones given.
pub async fn update_role_impl(
    state: &AppState,
    id: &str,
    database: &str,
    role: &str,
    privileges: &[Privilege],
    roles: &[RoleSpec],
) -> Result<(), String> {
    crate::server::routes::refuse_deferred(state, "update_role", &[id])?;
    let command = update_role_command(role, privileges, roles);
    let summary = format!("updateRole {database}.{role}");
    user_admin_write(state, id, database, "update_role", summary, "Failed to update role", command).await
}

pub async fn drop_role_impl(state: &AppState, id: &str, database: &str, role: &str) -> Result<(), String> {
    crate::server::routes::refuse_deferred(state, "drop_role", &[id])?;
    let command = if role.trim().is_empty() {
        Err("Role name is required".to_string())
    } else {
        Ok(doc! { "dropRole": role })
    };
    let summary = format!("dropRole {database}.{role}");
    user_admin_write(state, id, database, "drop_role", summary, "Failed to drop role", command).await
}

fn mock_custom_roles(database: &str) -> Vec<CustomRole> {
    vec![CustomRole {
        role: "reportReader".into(),
        db: database.into(),
        privileges: vec![Privilege {
            resource: serde_json::json!({ "db": database, "collection": "" }),
            actions: vec!["find".into(), "listCollections".into()],
        }],
        roles: vec![RoleSpec { role: "read".into(), db: database.into() }],
    }]
}

/// The user-defined roles of a database, with their privileges.
pub async fn list_custom_roles_impl(state: &AppState, id: &str, database: &str) -> Result<Vec<CustomRole>, String> {
    crate::server::routes::refuse_deferred(state, "list_custom_roles", &[id])?;
    let started = std::time::Instant::now();
    let result = async {
        if connection_is_mock(state, id)? {
            return Ok(mock_custom_roles(database));
        }
        let reply = direct_client(state, id)?
            .database(database)
            .run_command(doc! { "rolesInfo": 1, "showPrivileges": true })
            .await
            .map_err(|e| format!("rolesInfo failed: {e}"))?;
        Ok(custom_roles_from(&reply))
    }
    .await;
    crate::audit::maybe_record_result(
        state,
        Some(id),
        Some(database),
        None,
        "list_custom_roles",
        crate::audit::OpClass::ReadOther,
        None,
        started,
        &format!("rolesInfo {database}"),
        None,
        &result,
    );
    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    fn rw(db: &str) -> Vec<RoleSpec> {
        vec![RoleSpec { role: "readWrite".into(), db: db.into() }]
    }

    #[test]
    fn grant_and_revoke_send_only_the_roles_named() {
        assert_eq!(
            grant_roles_command("bob", &rw("sales")).unwrap(),
            doc! { "grantRolesToUser": "bob", "roles": [{ "role": "readWrite", "db": "sales" }] }
        );
        assert_eq!(
            revoke_roles_command("bob", &rw("sales")).unwrap(),
            doc! { "revokeRolesFromUser": "bob", "roles": [{ "role": "readWrite", "db": "sales" }] }
        );
    }

    #[test]
    fn grant_and_revoke_refuse_no_user_no_roles_or_half_a_role() {
        for build in [grant_roles_command, revoke_roles_command] {
            assert_eq!(build(" ", &rw("sales")).unwrap_err(), "Username is required");
            assert_eq!(build("bob", &[]).unwrap_err(), "Choose at least one role");
            assert!(build("bob", &rw(" ")).unwrap_err().contains("role name and a database"));
        }
    }

    fn privilege(resource: serde_json::Value, actions: &[&str]) -> Privilege {
        Privilege { resource, actions: actions.iter().map(|a| a.to_string()).collect() }
    }

    #[test]
    fn create_role_always_sends_privileges_and_roles() {
        assert_eq!(
            create_role_command("auditor", &[], &[]).unwrap(),
            doc! { "createRole": "auditor", "privileges": [], "roles": [] }
        );
        let privileges = [privilege(json!({ "db": "sales", "collection": "orders" }), &["find", "insert"])];
        assert_eq!(
            create_role_command("auditor", &privileges, &rw("sales")).unwrap(),
            doc! {
                "createRole": "auditor",
                "privileges": [{ "resource": { "db": "sales", "collection": "orders" }, "actions": ["find", "insert"] }],
                "roles": [{ "role": "readWrite", "db": "sales" }],
            }
        );
    }

    // updateRole replaces every privilege, so a resource the editor does not
    // model (anyResource, system_buckets) must go back exactly as it came.
    #[test]
    fn update_role_sends_resources_it_does_not_model_back_untouched() {
        let privileges = [
            privilege(json!({ "anyResource": true }), &["anyAction"]),
            privilege(json!({ "db": "sales", "system_buckets": "" }), &["find"]),
            privilege(json!({ "cluster": true }), &["serverStatus"]),
        ];
        assert_eq!(
            update_role_command("auditor", &privileges, &[]).unwrap(),
            doc! {
                "updateRole": "auditor",
                "privileges": [
                    { "resource": { "anyResource": true }, "actions": ["anyAction"] },
                    { "resource": { "db": "sales", "system_buckets": "" }, "actions": ["find"] },
                    { "resource": { "cluster": true }, "actions": ["serverStatus"] },
                ],
                "roles": [],
            }
        );
    }

    #[test]
    fn a_role_is_refused_without_a_name_or_with_an_empty_privilege() {
        for build in [create_role_command, update_role_command] {
            assert_eq!(build(" ", &[], &[]).unwrap_err(), "Role name is required");
            let no_actions = [privilege(json!({ "db": "sales", "collection": "" }), &[])];
            assert_eq!(build("r", &no_actions, &[]).unwrap_err(), "Every privilege needs at least one action");
            let not_a_resource = [privilege(json!("sales"), &["find"])];
            assert_eq!(build("r", &not_a_resource, &[]).unwrap_err(), "Every privilege needs a resource");
            assert!(build("r", &[], &rw("")).unwrap_err().contains("role name and a database"));
        }
    }

    #[test]
    fn rolesinfo_is_read_into_custom_roles_only() {
        let reply = doc! { "roles": [
            {
                "role": "auditor", "db": "sales", "isBuiltin": false,
                "privileges": [
                    { "resource": { "db": "sales", "collection": "" }, "actions": ["find"] },
                    { "resource": { "anyResource": true }, "actions": ["anyAction"] },
                ],
                "roles": [{ "role": "read", "db": "sales" }],
                "inheritedRoles": [{ "role": "read", "db": "sales" }],
            },
            { "role": "read", "db": "sales", "isBuiltin": true, "privileges": [], "roles": [] },
        ] };
        assert_eq!(
            custom_roles_from(&reply),
            vec![CustomRole {
                role: "auditor".into(),
                db: "sales".into(),
                privileges: vec![
                    privilege(json!({ "db": "sales", "collection": "" }), &["find"]),
                    privilege(json!({ "anyResource": true }), &["anyAction"]),
                ],
                roles: vec![RoleSpec { role: "read".into(), db: "sales".into() }],
            }]
        );
    }
}
