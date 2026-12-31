//! Managing an MQLens Server: who may use it, what it shares, and how it runs.
//! For its owners and admins, who are told so by the server and not by this app.

use crate::server::channel::client;
use crate::server::pb::mqlens::v1::admin_service_client::AdminServiceClient;
use crate::server::pb::mqlens::v1::capability_service_client::CapabilityServiceClient;
use crate::server::pb::mqlens::v1::{
    AdminConnection, AdminListConnectionsRequest, AdminUser, AuditEvent, ConnectionGrant, CreateConnectionRequest,
    CreateOidcConfigRequest, CreateUserRequest, DeleteConnectionRequest, DeleteOidcConfigRequest,
    GetCapabilitiesRequest, GetLicenseRequest, GetServerSettingsRequest, GetServerSettingsResponse,
    GrantConnectionRequest, InstallLicenseRequest, LicenseInfo, LinkOidcUserRequest, ListAuditEventsRequest,
    ListGrantsRequest, ListOidcConfigsRequest, ListServersRequest, ListUsersRequest, OidcConfig, OidcSettings,
    Principal, RevokeConnectionRequest, ServerNode, SetUserActiveRequest, SetUserRolesRequest, TestConnectionRequest,
    TestOidcDiscoveryRequest, UnlinkOidcUserRequest, UpdateOidcConfigRequest,
};
use crate::server::session::{AccountSession, Speaking};
use crate::server::shared::negotiate;
use std::sync::Arc;

/// Each may do what the ones before it may.
pub const ROLES: [&str; 4] = ["viewer", "operator", "admin", "owner"];

pub struct Console {
    pub me: Principal,
    speaking: Speaking,
}

/// How a person signs in.
pub enum Way<'a> {
    Password(&'a str),
    /// By its id.
    Provider(&'a str),
}

/// The one role that counts, or "" for someone with none that is known.
pub fn role_of(person: &AdminUser) -> &'static str {
    let held = |role: &&&str| person.roles.iter().any(|held| held == **role);
    ROLES.iter().rev().find(held).copied().unwrap_or_default()
}

/// Whether these roles let someone manage the server.
pub(super) fn manages(roles: &[String]) -> bool {
    roles.iter().any(|role| role == "admin" || role == "owner")
}

const DAY: i64 = 24 * 60 * 60;

/// All there is to manage. What an older server lacks, or cannot tell, says why.
pub struct Everything {
    pub people: Vec<AdminUser>,
    pub connections: Vec<AdminConnection>,
    pub grants: Vec<ConnectionGrant>,
    /// The newest first.
    pub events: Vec<AuditEvent>,
    pub providers: Result<Vec<OidcConfig>, String>,
    pub license: Result<LicenseInfo, String>,
    pub settings: Result<GetServerSettingsResponse, String>,
    pub servers: Result<Vec<ServerNode>, String>,
}

/// A moment as this computer's clock has it.
pub fn when(seconds: i64) -> String {
    let at = chrono::DateTime::from_timestamp(seconds, 0).unwrap_or_default();
    at.with_timezone(&chrono::Local).format("%Y-%m-%d %H:%M:%S").to_string()
}

/// A day as the server has it, which counts in UTC.
pub fn day(seconds: i64) -> String {
    chrono::DateTime::from_timestamp(seconds, 0).unwrap_or_default().format("%Y-%m-%d").to_string()
}

/// "drop_collection" as "Drop collection".
fn words(name: &str) -> String {
    let words = name.trim_start_matches("admin_").replace('_', " ");
    let mut letters = words.chars();
    letters.next().map_or(String::new(), |first| first.to_uppercase().chain(letters).collect())
}

impl Everything {
    fn person(&self, id: &str) -> Option<&str> {
        self.people.iter().find(|person| person.id == id).map(|person| person.email.as_str())
    }

    fn connection(&self, id: &str) -> Option<&str> {
        self.connections.iter().find(|one| one.id == id).map(|one| one.name.as_str())
    }

    /// Who a grant is for.
    pub fn whom(&self, grant: &ConnectionGrant) -> String {
        let id = grant.principal_id.as_str();
        match grant.principal_type.as_str() {
            "user" => self.person(id).unwrap_or(id).into(),
            "role" => format!("{}s", words(id)),
            _ => id.into(),
        }
    }

    /// What a person can open, and why. Their groups are known only to the server.
    pub fn reach(&self, person: &AdminUser) -> Vec<(String, &'static str)> {
        let how = |one: &AdminConnection| {
            if manages(&person.roles) {
                return Some("Always");
            }
            let mut grants = self.grants.iter().filter(|grant| grant.connection_id == one.id);
            let directly = |grant: &&ConnectionGrant| grant.principal_type == "user" && grant.principal_id == person.id;
            if grants.clone().any(|grant| directly(&grant)) {
                return Some("Shared directly");
            }
            grants
                .any(|grant| grant.principal_type == "role" && person.roles.contains(&grant.principal_id))
                .then_some("Through their role")
        };
        self.connections.iter().filter_map(|one| Some((one.name.clone(), how(one)?))).collect()
    }

    /// Time, person, connection, operation, target and result.
    pub fn tell(&self, event: &AuditEvent) -> [String; 6] {
        let connection = match event.connection_id.as_str() {
            "" => "Server",
            id => self.connection(id).unwrap_or(id),
        };
        let place: Vec<_> = [&event.db, &event.coll].into_iter().filter(|name| !name.is_empty()).cloned().collect();
        let target = match place.is_empty() {
            // It names people by their id.
            true => {
                let word = |word: &str| {
                    let id = word.strip_prefix("user:").unwrap_or(word);
                    self.person(id).unwrap_or(word).to_string()
                };
                event.summary.split(' ').map(word).collect::<Vec<_>>().join(" ")
            }
            false => place.join("."),
        };
        [
            when(event.ts),
            self.person(&event.actor).unwrap_or(&event.actor).into(),
            connection.into(),
            words(&event.op),
            target,
            if event.status == "ok" { "Done" } else { "Failed" }.into(),
        ]
    }

    /// Those events, by their place in the list.
    pub fn csv(&self, events: &[usize]) -> Result<String, String> {
        let mut csv = csv::Writer::from_writer(Vec::new());
        let head = [
            "time",
            "person",
            "connection",
            "operation",
            "database",
            "collection",
            "summary",
            "documents",
            "milliseconds",
            "status",
            "request",
        ];
        csv.write_record(head).map_err(|e| e.to_string())?;
        for event in events.iter().filter_map(|ix| self.events.get(*ix)) {
            let [_, person, connection, ..] = self.tell(event);
            let at = chrono::DateTime::from_timestamp(event.ts, 0).unwrap_or_default();
            let row = [
                at.to_rfc3339_opts(chrono::SecondsFormat::Secs, true),
                person,
                connection,
                event.op.clone(),
                event.db.clone(),
                event.coll.clone(),
                event.summary.clone(),
                event.doc_count.to_string(),
                event.duration_ms.to_string(),
                event.status.clone(),
                event.correlation_id.clone(),
            ];
            // A spreadsheet runs what starts like a formula, and people name collections.
            let safe = row.map(|cell| match cell.starts_with(['=', '+', '-', '@', '\t', '\r']) {
                true => format!("'{cell}"),
                false => cell,
            });
            csv.write_record(safe).map_err(|e| e.to_string())?;
        }
        let written = csv.into_inner().map_err(|e| e.to_string())?;
        String::from_utf8(written).map_err(|e| e.to_string())
    }

    /// What someone who manages the server should know, at `now` in seconds.
    pub fn needs_a_look(&self, now: i64) -> Vec<String> {
        let mut looks = Vec::new();
        if let Ok(license) = &self.license {
            if !license.problem.is_empty() {
                looks.push(format!("The license has a problem. {}", license.problem));
            }
            if license.read_only {
                looks.push("The server is read-only until it has a license: nobody can change data.".into());
            }
            if license.seat_limited {
                looks.push("More people are active than the license has seats for, so some cannot sign in.".into());
            }
            if !license.read_only && license.expires_at > 0 && license.expires_at < now + 30 * DAY {
                let ends = if license.expires_at < now { "ended" } else { "ends" };
                looks.push(format!("The license {ends} on {}.", day(license.expires_at)));
            }
        }
        for server in self.servers.iter().flatten() {
            let name = if server.address.is_empty() { "The server" } else { &server.address };
            match server.status.as_str() {
                "not ready" => looks.push(format!("{name} is not taking new work.")),
                "unreachable" => looks.push(format!("{name} does not answer.")),
                _ => {}
            }
        }
        for tool in self.settings.iter().flat_map(|settings| &settings.tools).filter(|tool| !tool.found) {
            let name = &tool.name;
            looks.push(format!("{name} is missing on the server. What needs it fails until it is installed there."));
        }
        let mut failed = std::collections::BTreeMap::<&str, usize>::new();
        for event in self.events.iter().filter(|event| event.status != "ok" && event.ts > now - DAY) {
            *failed.entry(&event.actor).or_default() += 1;
        }
        for (actor, times) in failed.into_iter().filter(|(_, times)| *times >= 3) {
            let who = self.person(actor).unwrap_or("Someone unknown");
            looks.push(format!("{who} failed {times} times in the last day."));
        }
        looks
    }
}

macro_rules! ask {
    ($self:ident.$method:ident($request:expr)) => {
        $self
            .speaking
            .call(
                $request,
                |channel, request| async move { client!(AdminServiceClient, channel).$method(request).await },
            )
            .await
    };
}

impl Console {
    pub(super) async fn open(session: Arc<AccountSession>) -> Result<Self, String> {
        let able = session.call(GetCapabilitiesRequest::default(), |channel, request| async move {
            client!(CapabilityServiceClient, channel).get_capabilities(request).await
        });
        let able = able.await?;
        let version = negotiate(able.min_api_version, able.max_api_version)?;
        // A role may have changed since the sign-in.
        let me = able.principal.filter(|me| manages(&me.roles));
        let me = me.ok_or("Only an owner or an admin of this server can manage it.")?;
        Ok(Self { me, speaking: Speaking::new(session, version) })
    }

    pub fn is_owner(&self) -> bool {
        self.me.roles.iter().any(|role| role == "owner")
    }

    fn needs(&self, version: u32, what: &str) -> Result<(), String> {
        if self.speaking.version() >= version {
            return Ok(());
        }
        Err(format!("This MQLens Server is too old for {what}. Update MQLens Server."))
    }

    /// With the newest `limit` events.
    pub async fn everything(&self, limit: i64) -> Result<Everything, String> {
        Ok(Everything {
            people: self.people().await?,
            connections: self.connections().await?,
            grants: self.grants().await?,
            events: self.events(limit, "").await?,
            providers: self.providers().await,
            license: self.license().await,
            settings: self.settings().await,
            servers: self.servers().await,
        })
    }

    pub async fn people(&self) -> Result<Vec<AdminUser>, String> {
        Ok(ask!(self.list_users(ListUsersRequest {}))?.users)
    }

    /// The server would take an empty password or a role that does nothing.
    pub async fn add_person(&self, email: &str, way: Way<'_>, role: &str) -> Result<(), String> {
        let email = email.trim();
        if email.is_empty() {
            return Err("Type an email address.".into());
        }
        if !ROLES.contains(&role) {
            return Err("Choose a role.".into());
        }
        let mut new = CreateUserRequest { email: email.into(), roles: vec![role.into()], ..Default::default() };
        match way {
            Way::Password("") => return Err("Type a password.".into()),
            Way::Password(password) => new.password = password.into(),
            Way::Provider(id) => {
                self.needs(11, "people who sign in through a provider")?;
                new.oidc_provider_id = id.into();
            }
        }
        ask!(self.create_user(new)).map(drop)
    }

    /// In place of the roles that are known. It signs the person out.
    pub async fn set_role(&self, person: &AdminUser, role: &str) -> Result<(), String> {
        let others = person.roles.iter().filter(|held| !ROLES.contains(&held.as_str()));
        let roles = [role.to_string()].into_iter().chain(others.cloned()).collect();
        ask!(self.set_user_roles(SetUserRolesRequest { user_id: person.id.clone(), roles })).map(drop)
    }

    pub async fn set_active(&self, person: &str, active: bool) -> Result<(), String> {
        self.needs(12, "deactivating people")?;
        ask!(self.set_user_active(SetUserActiveRequest { user_id: person.into(), active })).map(drop)
    }

    /// Lets a person sign in through a provider, or no longer.
    pub async fn link(&self, person: &str, provider: &str, linked: bool) -> Result<(), String> {
        self.needs(11, "identity providers")?;
        let (user_id, provider_id) = (person.to_string(), provider.to_string());
        match linked {
            true => ask!(self.link_oidc_user(LinkOidcUserRequest { user_id, provider_id })),
            false => ask!(self.unlink_oidc_user(UnlinkOidcUserRequest { user_id, provider_id })),
        }
        .map(drop)
    }

    pub async fn connections(&self) -> Result<Vec<AdminConnection>, String> {
        Ok(ask!(self.list_connections(AdminListConnectionsRequest {}))?.connections)
    }

    /// Whether the server, and not this computer, reaches it.
    pub async fn try_connection(&self, uri: &str) -> Result<(), String> {
        let told = ask!(self.test_connection(TestConnectionRequest { uri: uri.trim().into() }))?;
        match told.ok {
            true => Ok(()),
            false => Err(told.error.replace(uri.trim(), "…")),
        }
    }

    /// Returns its id.
    pub async fn add_connection(&self, uri: &str, name: &str, kind: &str, tags: &[String]) -> Result<String, String> {
        let (uri, name) = (uri.trim(), name.trim());
        if !uri.starts_with("mongodb://") && !uri.starts_with("mongodb+srv://") {
            return Err("Type a connection string that starts with mongodb:// or mongodb+srv://.".into());
        }
        if name.is_empty() {
            return Err("Type a name.".into());
        }
        let new = CreateConnectionRequest {
            uri: uri.into(),
            name: name.into(),
            deployment_kind: kind.into(),
            tags: tags.to_vec(),
        };
        Ok(ask!(self.create_connection(new))?.id)
    }

    pub async fn delete_connection(&self, id: &str) -> Result<(), String> {
        ask!(self.delete_connection(DeleteConnectionRequest { id: id.into() })).map(drop)
    }

    /// Who may open which connection. Owners and admins may open all without one.
    pub async fn grants(&self) -> Result<Vec<ConnectionGrant>, String> {
        Ok(ask!(self.list_grants(ListGrantsRequest::default()))?.grants)
    }

    pub async fn share(&self, grant: &ConnectionGrant, shared: bool) -> Result<(), String> {
        let ConnectionGrant { connection_id, principal_type, principal_id, .. } = grant.clone();
        match shared {
            true => ask!(self.grant_connection(GrantConnectionRequest { connection_id, principal_type, principal_id })),
            false => {
                ask!(self.revoke_connection(RevokeConnectionRequest { connection_id, principal_type, principal_id }))
            }
        }
        .map(drop)
    }

    pub async fn providers(&self) -> Result<Vec<OidcConfig>, String> {
        self.needs(11, "identity providers")?;
        Ok(ask!(self.list_oidc_configs(ListOidcConfigsRequest {}))?.configs)
    }

    pub async fn add_provider(&self, issuer: &str, secret: &str, settings: OidcSettings) -> Result<(), String> {
        self.needs(11, "identity providers")?;
        let new = CreateOidcConfigRequest {
            issuer: issuer.trim().into(),
            client_secret: secret.into(),
            settings: Some(settings),
        };
        ask!(self.create_oidc_config(new)).map(drop)
    }

    /// Without a `secret` it keeps the one it has, and an empty one takes that away.
    pub async fn change_provider(&self, id: &str, secret: Option<&str>, settings: OidcSettings) -> Result<(), String> {
        self.needs(11, "identity providers")?;
        let change = UpdateOidcConfigRequest {
            id: id.into(),
            client_secret: secret.map(String::from),
            settings: Some(settings),
        };
        ask!(self.update_oidc_config(change)).map(drop)
    }

    pub async fn remove_provider(&self, id: &str) -> Result<(), String> {
        self.needs(11, "identity providers")?;
        ask!(self.delete_oidc_config(DeleteOidcConfigRequest { id: id.into() })).map(drop)
    }

    /// Whether the server reaches the sign-in service at `issuer`.
    pub async fn try_issuer(&self, issuer: &str) -> Result<(), String> {
        self.needs(11, "identity providers")?;
        let told = ask!(self.test_oidc_discovery(TestOidcDiscoveryRequest { issuer: issuer.trim().into() }))?;
        match told.ok {
            true => Ok(()),
            false => Err(told.error),
        }
    }

    /// The newest first, at most `limit`, or those of one request.
    pub async fn events(&self, limit: i64, request: &str) -> Result<Vec<AuditEvent>, String> {
        let request = ListAuditEventsRequest { limit, correlation_id: request.trim().into() };
        if !request.correlation_id.is_empty() {
            self.needs(3, "finding a request")?;
        }
        Ok(ask!(self.list_audit_events(request))?.events)
    }

    pub async fn license(&self) -> Result<LicenseInfo, String> {
        self.needs(12, "showing its license")?;
        ask!(self.get_license(GetLicenseRequest {}))
    }

    /// For an owner only, as the server sees to.
    pub async fn install_license(&self, file: Vec<u8>) -> Result<LicenseInfo, String> {
        self.needs(12, "a license")?;
        ask!(self.install_license(InstallLicenseRequest { file: file.into() }))
    }

    pub async fn settings(&self) -> Result<GetServerSettingsResponse, String> {
        self.needs(10, "showing its settings")?;
        ask!(self.get_server_settings(GetServerSettingsRequest {}))
    }

    pub async fn servers(&self) -> Result<Vec<ServerNode>, String> {
        self.needs(13, "listing its servers")?;
        Ok(ask!(self.list_servers(ListServersRequest {}))?.servers)
    }
}
