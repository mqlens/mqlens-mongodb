//! Who may sign in to a server, and what they may do there.

use crate::connect::{refusal_of, Connection};
use crate::edit::ADMIN;
use crate::query_text::{parse, to_text};
use futures::StreamExt;
use mongodb::bson::{doc, Array, Bson, Document};
use std::collections::BTreeSet;
use std::fmt;

/// Where those sign in whom another service vouches for.
pub const OUTSIDE: &str = "$external";

/// What a role is made of.
const PARTS: [&str; 3] = ["privileges", "roles", "authenticationRestrictions"];

#[derive(Clone, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub struct RoleName {
    pub name: String,
    pub database: String,
}

impl fmt::Display for RoleName {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "{} on {}", self.name, self.database)
    }
}

impl RoleName {
    fn read(role: &Document, name: &str) -> Self {
        let text = |field| role.get_str(field).unwrap_or_default().to_string();
        Self { name: text(name), database: text("db") }
    }

    fn all(of: &Document) -> Vec<Self> {
        let roles = of.get_array("roles").into_iter().flatten();
        roles.filter_map(Bson::as_document).map(|role| Self::read(role, "role")).collect()
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct User {
    pub name: String,
    /// Where the user signs in.
    pub database: String,
    pub roles: Vec<RoleName>,
    pub methods: Vec<String>,
}

impl User {
    fn read(user: &Document) -> Self {
        let RoleName { name, database } = RoleName::read(user, "user");
        let methods = user.get_array("mechanisms").into_iter().flatten();
        let methods = methods.filter_map(Bson::as_str).map(String::from).collect();
        Self { name, database, roles: RoleName::all(user), methods }
    }
}

/// A role that someone made here.
#[derive(Clone, Debug, PartialEq)]
pub struct Role {
    pub name: RoleName,
    /// Those it takes over.
    pub roles: Vec<RoleName>,
    /// All of its parts, to be changed.
    pub text: String,
}

impl Role {
    fn read(role: &Document) -> Self {
        let mut parts = Document::new();
        for part in PARTS {
            let mut values = role.get_array(part).cloned().unwrap_or_default();
            // They are told as a list of lists, and taken as a list.
            if part == PARTS[2] {
                let flat = |value| if let Bson::Array(values) = value { values } else { vec![value] };
                values = values.into_iter().flat_map(flat).collect();
                if values.is_empty() {
                    continue;
                }
            }
            parts.insert(part, values);
        }
        Self { name: RoleName::read(role, "role"), roles: RoleName::all(role), text: to_text(&parts) }
    }
}

/// The parts in `text`, each of them.
fn parts(text: &str) -> Result<[Bson; 3], String> {
    let mut role = parse(text)?;
    let parts = PARTS.map(|part| role.remove(part).unwrap_or_else(|| Array::new().into()));
    match role.keys().next() {
        Some(other) => Err(format!("A role has privileges, roles and authenticationRestrictions, not {other}.")),
        None => Ok(parts),
    }
}

/// Everyone who may sign in, and the roles there are.
#[derive(Debug, Default)]
pub struct Access {
    pub users: Vec<User>,
    pub roles: Vec<Role>,
    built_in: Vec<RoleName>,
    /// Why there may be more than this.
    pub unread: Option<String>,
}

impl Access {
    /// The roles to choose from in a database.
    pub fn roles_of(&self, database: &str) -> Vec<String> {
        // All but admin have the same ones, also a database that is yet to be.
        let same = |role: &&RoleName| (role.database == "admin") == (database == "admin");
        let made = self.roles.iter().map(|role| &role.name).filter(|name| name.database == database);
        made.chain(self.built_in.iter().filter(same)).map(|role| role.name.clone()).collect()
    }
}

fn listed(reply: Document, list: &str) -> Vec<Document> {
    let documents = reply.get_array(list).into_iter().flatten().filter_map(Bson::as_document);
    documents.cloned().collect()
}

fn named(name: &str) -> Result<&str, String> {
    if name.trim().is_empty() {
        return Err("Type a name.".into());
    }
    Ok(name)
}

fn to_bson(roles: &[RoleName]) -> Vec<Document> {
    roles.iter().map(|role| doc! { "role": &role.name, "db": &role.database }).collect()
}

impl Connection {
    async fn ask(&self, database: &str, what: &str, command: Document) -> Result<Document, String> {
        if let Some(shared) = self.shared() {
            return Ok(doc! { "roles": shared.roles(database).await? });
        }
        let reply = self.client()?.database(database).run_command(command).await;
        reply.map_err(|e| refusal_of("read", what, e))
    }

    /// Runs `command` in each database. Gives what they list, and why the last
    /// one that refused did.
    async fn ask_each(
        &self,
        databases: &BTreeSet<String>,
        what: &str,
        command: Document,
    ) -> (Vec<Document>, Option<String>) {
        let ask = databases.iter().map(|database| self.ask(database, what, command.clone()));
        let mut replies = futures::stream::iter(ask.collect::<Vec<_>>()).buffered(8);
        let (mut found, mut unread) = (Vec::new(), None);
        while let Some(reply) = replies.next().await {
            match reply {
                Ok(reply) => found.extend(listed(reply, what)),
                Err(error) => unread = Some(error),
            }
        }
        (found, unread)
    }

    pub async fn access(&self) -> Result<Access, String> {
        let databases = self.databases().await;
        let mut databases: BTreeSet<_> = databases.unwrap_or_default().into_iter().collect();
        let everyone = match self.shared() {
            Some(shared) => shared.users().await,
            None => {
                let reply = self.ask("admin", "users", doc! { "usersInfo": { "forAllDBs": true } }).await;
                reply.map(|reply| listed(reply, "users"))
            }
        };
        let (users, unread) = match everyone {
            Ok(users) => (users, None),
            Err(error) if self.is_shared() => return Err(error),
            // Who may not see all of them may see those of a database.
            Err(error) => match self.ask_each(&databases, "users", doc! { "usersInfo": 1 }).await.0 {
                users if users.is_empty() => return Err(error),
                users => (users, Some(error)),
            },
        };
        let users: Vec<_> = users.iter().map(User::read).collect();
        // A database with nothing in it is not listed, and can have roles.
        databases.insert("admin".into());
        for user in &users {
            databases.extend(user.roles.iter().map(|role| role.database.clone()));
            databases.insert(user.database.clone());
        }
        databases.remove(OUTSIDE);
        let all = doc! { "rolesInfo": 1, "showBuiltinRoles": true };
        let (all, unread_all) = self.ask_each(&databases, "roles", all).await;
        let (built_in, made): (Vec<_>, Vec<_>) =
            all.into_iter().partition(|role| role.get_bool("isBuiltin").unwrap_or(false));
        let (made, unread_roles) = if self.is_shared() {
            (made, unread_all)
        } else {
            let made = doc! { "rolesInfo": 1, "showPrivileges": true, "showAuthenticationRestrictions": true };
            self.ask_each(&databases, "roles", made).await
        };
        let mut built_in: Vec<_> = built_in.iter().map(|role| RoleName::read(role, "role")).collect();
        // Those are for servers among themselves.
        built_in.retain(|role| !role.name.starts_with("__"));
        // Every database but admin tells the same.
        built_in.sort_by(|a, b| (a.database == "admin", &a.name).cmp(&(b.database == "admin", &b.name)));
        built_in.dedup_by_key(|role| (role.database == "admin", role.name.clone()));
        Ok(Access { users, roles: made.iter().map(Role::read).collect(), built_in, unread: unread.or(unread_roles) })
    }

    async fn manage(&self, database: &str, what: &str, command: Document) -> Result<(), String> {
        self.writable(database, "")?;
        let done = self.client()?.database(database).run_command(command).await;
        done.map(drop).map_err(|e| refusal_of("change", what, e))
    }

    pub async fn create_user(
        &self,
        database: &str,
        name: &str,
        password: &str,
        roles: &[RoleName],
    ) -> Result<(), String> {
        let mut command = doc! { "createUser": named(name)?, "roles": to_bson(roles) };
        if database != OUTSIDE {
            if password.is_empty() {
                return Err("Type a password.".into());
            }
            command.insert("pwd", password);
        }
        if let Some(shared) = self.shared() {
            self.may(ADMIN)?;
            if database == OUTSIDE {
                return Err("An MQLens Server cannot add a user who signs in elsewhere.".into());
            }
            return shared.create_user(database, name, password, roles).await;
        }
        self.manage(database, "the user", command).await
    }

    /// Gives `user` these roles, and another password if there is one. Leaves
    /// alone what is as it was.
    pub async fn change_user(&self, user: &User, password: &str, roles: &[RoleName]) -> Result<(), String> {
        if let Some(shared) = self.shared() {
            self.may(ADMIN)?;
            let roles = Some(roles).filter(|roles| user.roles != *roles);
            return shared.change_user(&user.database, &user.name, password, roles).await;
        }
        let mut command = doc! { "updateUser": &user.name };
        if !password.is_empty() {
            command.insert("pwd", password);
        }
        if user.roles != roles {
            command.insert("roles", to_bson(roles));
        }
        self.manage(&user.database, "the user", command).await
    }

    pub async fn drop_user(&self, user: &User) -> Result<(), String> {
        if let Some(shared) = self.shared() {
            self.may(ADMIN)?;
            return shared.drop_user(&user.database, &user.name).await;
        }
        self.manage(&user.database, "the user", doc! { "dropUser": &user.name }).await
    }

    pub async fn create_role(&self, role: &RoleName, text: &str) -> Result<(), String> {
        let mut command = doc! { "createRole": named(&role.name)? };
        command.extend(PARTS.map(String::from).into_iter().zip(parts(text)?));
        self.manage(&role.database, "the role", command).await
    }

    /// Makes `role` what `text` says. Leaves alone the parts that are as they
    /// were.
    pub async fn change_role(&self, role: &Role, text: &str) -> Result<(), String> {
        let mut command = doc! { "updateRole": &role.name.name };
        for ((part, before), after) in PARTS.into_iter().zip(parts(&role.text)?).zip(parts(text)?) {
            if before != after {
                command.insert(part, after);
            }
        }
        self.manage(&role.name.database, "the role", command).await
    }

    pub async fn drop_role(&self, role: &RoleName) -> Result<(), String> {
        self.manage(&role.database, "the role", doc! { "dropRole": &role.name }).await
    }
}
