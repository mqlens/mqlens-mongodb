//! What the stand-in for an MQLens Server knows of managing one. It keeps what
//! it is told, and checks as little as the real one does.

use crate::server::fake::{Fake, FakeState};
use crate::server::pb::mqlens::v1::admin_service_server::AdminService;
use crate::server::pb::mqlens::v1::*;
use tonic::{Request, Response, Status};

pub struct FakeConsole {
    pub my_roles: Vec<String>,
    pub people: Vec<AdminUser>,
    pub connections: Vec<AdminConnection>,
    pub grants: Vec<ConnectionGrant>,
    pub providers: Vec<OidcConfig>,
    pub events: Vec<AuditEvent>,
    pub license: LicenseInfo,
    pub settings: GetServerSettingsResponse,
    pub servers: Vec<ServerNode>,
    /// Why neither a deployment nor an issuer is reached.
    pub unreachable: Option<String>,
    /// Why the next change is refused.
    pub refuses: Option<(tonic::Code, &'static str)>,
    /// How often anything was read or changed.
    pub calls: usize,
}

impl Default for FakeConsole {
    fn default() -> Self {
        let person = |id: &str, email: &str, role: &str, status: &str| AdminUser {
            id: id.into(),
            email: email.into(),
            kind: "local".into(),
            roles: vec![role.into()],
            status: status.into(),
            oidc_provider_ids: Vec::new(),
        };
        let event = |id: &str, ts, actor: &str, op: &str, status: &str| AuditEvent {
            id: id.into(),
            ts,
            actor: actor.into(),
            connection_id: "c1".into(),
            op: op.into(),
            db: "orders".into(),
            coll: "customers".into(),
            status: status.into(),
            duration_ms: 2,
            correlation_id: format!("request-{id}"),
            ..Default::default()
        };
        let tool = |name: &str, found| ServerTool { name: name.into(), path: format!("/usr/bin/{name}"), found };
        Self {
            my_roles: vec!["operator".into()],
            people: vec![
                person("u1", super::fake::EMAIL, "admin", "active"),
                person("u2", "owner@acme.test", "owner", "active"),
                person("u3", "sam@acme.test", "viewer", "active"),
                person("u4", "tom@acme.test", "viewer", "disabled"),
            ],
            connections: vec![AdminConnection {
                id: "c1".into(),
                name: "Production".into(),
                tags: vec!["prod".into()],
                deployment_kind: "replica_set".into(),
                created_at: 1_700_000_000,
            }],
            grants: vec![ConnectionGrant {
                connection_id: "c1".into(),
                principal_type: "role".into(),
                principal_id: "operator".into(),
                created_at: 1_700_000_000,
            }],
            providers: vec![OidcConfig {
                id: "p1".into(),
                issuer: "https://login.example.com".into(),
                has_client_secret: true,
                settings: Some(OidcSettings {
                    name: "Okta".into(),
                    client_id: "mqlens".into(),
                    groups_claim: "groups".into(),
                    session_hours: 12,
                    ..Default::default()
                }),
                created_at: 1_700_000_000,
            }],
            events: vec![
                event("e3", 1_700_000_300, "u3", "drop_collection", "error"),
                event("e2", 1_700_000_200, "u2", "admin_create_user", "ok"),
                event("e1", 1_700_000_100, "u1", "find", "ok"),
            ],
            license: LicenseInfo {
                state: "trial".into(),
                seats_used: 3,
                seats_limit: 25,
                tenants_used: 1,
                tenants_limit: 3,
                expires_at: 4_000_000_000,
                ..Default::default()
            },
            settings: GetServerSettingsResponse {
                server_version: "1.0.0".into(),
                listen_addr: ":8443".into(),
                data_dir: "/data".into(),
                session_ttl: "15m0s".into(),
                refresh_ttl: "720h0m0s".into(),
                audit_retention: "0s".into(),
                task_limit: 4,
                tools: vec![tool("mongosh", true), tool("mongodump", true), tool("mongorestore", false)],
                ..Default::default()
            },
            servers: vec![ServerNode {
                role: "single".into(),
                status: "ready".into(),
                version: "1.0.0".into(),
                started_at: 1_700_000_000_000,
                this_node: true,
                ..Default::default()
            }],
            unreachable: None,
            refuses: None,
            calls: 0,
        }
    }
}

impl Fake {
    fn admin<M, R>(
        &self,
        request: Request<M>,
        answer: impl FnOnce(&mut FakeConsole, M) -> R,
    ) -> Result<Response<R>, Status> {
        self.with(|state: &mut FakeState| {
            state.authenticate(&request)?;
            let console = &mut state.console;
            if !super::console::manages(&console.my_roles) {
                return Err(Status::permission_denied("admin role required"));
            }
            console.calls += 1;
            Ok(Response::new(answer(console, request.into_inner())))
        })
    }

    fn change<M>(
        &self,
        request: Request<M>,
        change: impl FnOnce(&mut FakeConsole, M),
    ) -> Result<Response<AdminAck>, Status> {
        self.refused()?;
        self.admin(request, |console, asked| {
            change(console, asked);
            AdminAck {}
        })
    }

    fn refused(&self) -> Result<(), Status> {
        self.with(|state: &mut FakeState| state.console.refuses.take())
            .map_or(Ok(()), |(code, why)| Err(Status::new(code, why)))
    }
}

fn of<'a>(people: &'a mut [AdminUser], id: &str) -> &'a mut AdminUser {
    people.iter_mut().find(|person| person.id == id).expect("a person")
}

#[tonic::async_trait]
impl AdminService for Fake {
    async fn list_connections(
        &self,
        request: Request<AdminListConnectionsRequest>,
    ) -> Result<Response<AdminListConnectionsResponse>, Status> {
        self.admin(request, |console, _| AdminListConnectionsResponse { connections: console.connections.clone() })
    }

    async fn create_connection(
        &self,
        request: Request<CreateConnectionRequest>,
    ) -> Result<Response<CreateConnectionResponse>, Status> {
        self.refused()?;
        self.admin(request, |console, new| {
            let id = format!("new{}", console.connections.len());
            console.connections.push(AdminConnection {
                id: id.clone(),
                name: new.name,
                tags: new.tags,
                deployment_kind: new.deployment_kind,
                created_at: 1_700_000_000,
            });
            CreateConnectionResponse { id }
        })
    }

    async fn delete_connection(&self, request: Request<DeleteConnectionRequest>) -> Result<Response<AdminAck>, Status> {
        self.change(request, |console, asked| {
            console.connections.retain(|one| one.id != asked.id);
            console.grants.retain(|one| one.connection_id != asked.id);
        })
    }

    async fn test_connection(
        &self,
        request: Request<TestConnectionRequest>,
    ) -> Result<Response<TestConnectionResponse>, Status> {
        self.admin(request, |console, _| TestConnectionResponse {
            ok: console.unreachable.is_none(),
            error: console.unreachable.clone().unwrap_or_default(),
        })
    }

    async fn list_users(&self, request: Request<ListUsersRequest>) -> Result<Response<ListUsersResponse>, Status> {
        self.admin(request, |console, _| ListUsersResponse { users: console.people.clone() })
    }

    async fn create_user(&self, request: Request<CreateUserRequest>) -> Result<Response<CreateUserResponse>, Status> {
        self.refused()?;
        self.admin(request, |console, new| {
            let id = format!("u{}", console.people.len() + 1);
            let provider = Some(new.oidc_provider_id).filter(|id| !id.is_empty());
            console.people.push(AdminUser {
                id: id.clone(),
                email: new.email,
                kind: if provider.is_some() { "oidc" } else { "local" }.into(),
                roles: new.roles,
                status: "active".into(),
                oidc_provider_ids: provider.into_iter().collect(),
            });
            CreateUserResponse { id }
        })
    }

    async fn set_user_roles(&self, request: Request<SetUserRolesRequest>) -> Result<Response<AdminAck>, Status> {
        self.change(request, |console, asked| of(&mut console.people, &asked.user_id).roles = asked.roles)
    }

    async fn set_user_active(&self, request: Request<SetUserActiveRequest>) -> Result<Response<AdminAck>, Status> {
        self.change(request, |console, asked| {
            let status = if asked.active { "active" } else { "disabled" };
            of(&mut console.people, &asked.user_id).status = status.into();
        })
    }

    async fn link_oidc_user(&self, request: Request<LinkOidcUserRequest>) -> Result<Response<AdminAck>, Status> {
        self.change(request, |console, asked| {
            of(&mut console.people, &asked.user_id).oidc_provider_ids.push(asked.provider_id)
        })
    }

    async fn unlink_oidc_user(&self, request: Request<UnlinkOidcUserRequest>) -> Result<Response<AdminAck>, Status> {
        self.change(request, |console, asked| {
            of(&mut console.people, &asked.user_id).oidc_provider_ids.retain(|id| *id != asked.provider_id)
        })
    }

    async fn list_audit_events(
        &self,
        request: Request<ListAuditEventsRequest>,
    ) -> Result<Response<ListAuditEventsResponse>, Status> {
        self.admin(request, |console, asked| {
            let is_it =
                |event: &&AuditEvent| asked.correlation_id.is_empty() || event.correlation_id == asked.correlation_id;
            let events = console.events.iter().filter(is_it).take(asked.limit as usize);
            ListAuditEventsResponse { events: events.cloned().collect() }
        })
    }

    async fn list_grants(&self, request: Request<ListGrantsRequest>) -> Result<Response<ListGrantsResponse>, Status> {
        self.admin(request, |console, _| ListGrantsResponse { grants: console.grants.clone() })
    }

    async fn grant_connection(&self, request: Request<GrantConnectionRequest>) -> Result<Response<AdminAck>, Status> {
        self.change(request, |console, asked| {
            console.grants.push(ConnectionGrant {
                connection_id: asked.connection_id,
                principal_type: asked.principal_type,
                principal_id: asked.principal_id,
                created_at: 1_700_000_000,
            })
        })
    }

    async fn revoke_connection(&self, request: Request<RevokeConnectionRequest>) -> Result<Response<AdminAck>, Status> {
        self.change(request, |console, asked| {
            console.grants.retain(|one| {
                (&one.connection_id, &one.principal_type, &one.principal_id)
                    != (&asked.connection_id, &asked.principal_type, &asked.principal_id)
            })
        })
    }

    async fn get_server_settings(
        &self,
        request: Request<GetServerSettingsRequest>,
    ) -> Result<Response<GetServerSettingsResponse>, Status> {
        self.admin(request, |console, _| console.settings.clone())
    }

    async fn list_oidc_configs(
        &self,
        request: Request<ListOidcConfigsRequest>,
    ) -> Result<Response<ListOidcConfigsResponse>, Status> {
        self.admin(request, |console, _| ListOidcConfigsResponse { configs: console.providers.clone() })
    }

    async fn create_oidc_config(
        &self,
        request: Request<CreateOidcConfigRequest>,
    ) -> Result<Response<CreateOidcConfigResponse>, Status> {
        self.refused()?;
        self.admin(request, |console, new| {
            let id = format!("p{}", console.providers.len() + 1);
            console.providers.push(OidcConfig {
                id: id.clone(),
                issuer: new.issuer,
                has_client_secret: !new.client_secret.is_empty(),
                settings: new.settings,
                created_at: 1_700_000_000,
            });
            CreateOidcConfigResponse { id }
        })
    }

    async fn update_oidc_config(
        &self,
        request: Request<UpdateOidcConfigRequest>,
    ) -> Result<Response<AdminAck>, Status> {
        self.change(request, |console, asked| {
            let provider = console.providers.iter_mut().find(|one| one.id == asked.id).expect("a provider");
            provider.settings = asked.settings;
            if let Some(secret) = asked.client_secret {
                provider.has_client_secret = !secret.is_empty();
            }
        })
    }

    async fn delete_oidc_config(
        &self,
        request: Request<DeleteOidcConfigRequest>,
    ) -> Result<Response<AdminAck>, Status> {
        self.change(request, |console, asked| console.providers.retain(|one| one.id != asked.id))
    }

    async fn test_oidc_discovery(
        &self,
        request: Request<TestOidcDiscoveryRequest>,
    ) -> Result<Response<TestOidcDiscoveryResponse>, Status> {
        self.admin(request, |console, _| TestOidcDiscoveryResponse {
            ok: console.unreachable.is_none(),
            error: console.unreachable.clone().unwrap_or_default(),
        })
    }

    async fn get_license(&self, request: Request<GetLicenseRequest>) -> Result<Response<LicenseInfo>, Status> {
        self.admin(request, |console, _| console.license.clone())
    }

    async fn install_license(&self, request: Request<InstallLicenseRequest>) -> Result<Response<LicenseInfo>, Status> {
        if request.get_ref().file.as_ref() != b"signed" {
            return Err(Status::invalid_argument("the file is not signed"));
        }
        self.admin(request, |console, _| {
            console.license.state = "licensed".into();
            console.license.customer = "Acme".into();
            console.license.clone()
        })
    }

    async fn list_servers(
        &self,
        request: Request<ListServersRequest>,
    ) -> Result<Response<ListServersResponse>, Status> {
        self.admin(request, |console, _| ListServersResponse { servers: console.servers.clone() })
    }
}
