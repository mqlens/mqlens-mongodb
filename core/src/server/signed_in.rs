//! A sign-in of 1.5's own. Today's app keeps its session in a file that only it
//! may write, and a server ends a session whose token is used twice, so 1.5
//! signs in beside it and keeps what it gets in memory.

use crate::connect::{in_words, Connection};
use crate::oidc::{BrowserOpener, OidcSession};
use crate::profiles::ConnectionMode;
use crate::server::accounts::ServerAccount;
use crate::server::channel::client;
use crate::server::console::{manages, Console};
use crate::server::pb::mqlens::v1::connection_service_client::ConnectionServiceClient;
use crate::server::pb::mqlens::v1::{ListConnectionsRequest, OidcProvider};
use crate::server::session::{self, AccountSession, Credentials, TokenStore, BROWSER_TIMEOUT};
use crate::server::shared::Shared;
use std::sync::{Arc, Mutex, PoisonError};
use zeroize::Zeroizing;

/// Holds the token of one session. That session takes turns using it, and
/// nobody else can reach it, so there is nothing to lock.
#[derive(Default)]
struct InMemory(Mutex<Option<Zeroizing<String>>>);

impl InMemory {
    fn set(&self, token: Option<&str>) {
        *self.0.lock().unwrap_or_else(PoisonError::into_inner) = token.map(|token| Zeroizing::new(token.into()));
    }
}

impl TokenStore for InMemory {
    fn lock(&self) -> Result<Box<dyn Send>, String> {
        Ok(Box::new(()))
    }

    fn lock_with_vault_operation_lock_held(&self) -> Result<Box<dyn Send>, String> {
        self.lock()
    }

    fn read(&self, _: &ServerAccount) -> Result<Option<Zeroizing<String>>, String> {
        Ok(self.0.lock().unwrap_or_else(PoisonError::into_inner).clone())
    }

    fn write(&self, _: &ServerAccount, token: Option<&str>) -> Result<(), String> {
        self.set(token);
        Ok(())
    }

    fn replace(&self, _: &ServerAccount, _: &str, token: &str) -> Result<Option<Zeroizing<String>>, String> {
        self.set(Some(token));
        Ok(None)
    }
}

pub struct SignedIn {
    account: ServerAccount,
    session: Arc<AccountSession>,
}

/// A connection the server lets this account open.
#[derive(Clone, Debug)]
pub struct SharedConnection {
    pub id: String,
    pub name: String,
    pub tags: Vec<String>,
    pub kind: String,
    /// Of "read", "write", "ddl" and "admin".
    pub allows: Vec<String>,
    /// As chosen in today's app.
    pub mode: ConnectionMode,
}

/// The ways to sign in through the browser that the account's server offers.
pub async fn providers(account: &ServerAccount) -> Result<Vec<OidcProvider>, String> {
    session::list_oidc_providers(account).await
}

impl SignedIn {
    pub async fn with_password(account: &ServerAccount, password: &str) -> Result<Self, String> {
        Self::with(account, Credentials::Local(password)).await
    }

    /// Sends the person to `open`, and waits for them until this is dropped.
    pub async fn with_browser(account: &ServerAccount, provider: &str, open: &BrowserOpener) -> Result<Self, String> {
        let login = OidcSession::new(Arc::new(|_| {}));
        let code = session::browser_code(account, provider, &login, open, BROWSER_TIMEOUT).await.map_err(in_words)?;
        Self::with(account, Credentials::OidcCode(code)).await
    }

    async fn with(account: &ServerAccount, credentials: Credentials<'_>) -> Result<Self, String> {
        let session = AccountSession::sign_in_with(account, credentials, Arc::new(InMemory::default())).await?;
        Ok(Self { account: account.clone(), session })
    }

    pub fn email(&self) -> &str {
        self.session.email()
    }

    /// Whether it is over, so that only a new sign-in helps.
    pub fn is_ended(&self) -> bool {
        self.session.is_ended()
    }

    /// Whether this was the role of someone who manages the server at the sign-in.
    pub async fn manages(&self) -> bool {
        self.session.principal().await.is_some_and(|me| manages(&me.roles))
    }

    /// For managing the server, for as long as this sign-in.
    pub async fn console(&self) -> Result<Console, String> {
        Console::open(self.session.clone()).await
    }

    pub async fn connections(&self) -> Result<Vec<SharedConnection>, String> {
        let listed = self.session.call(ListConnectionsRequest {}, |channel, request| async move {
            client!(ConnectionServiceClient, channel).list_connections(request).await
        });
        let shared = listed.await?.connections.into_iter().map(|shared| SharedConnection {
            kind: kind_name(&shared.deployment_kind),
            mode: self.account.connection_modes.get(&shared.id).copied().unwrap_or_default(),
            id: shared.id,
            name: shared.name,
            tags: shared.tags,
            allows: shared.op_classes,
        });
        Ok(shared.collect())
    }

    /// Opens one through the server. It works for as long as this sign-in.
    pub async fn open(&self, shared: &SharedConnection) -> Result<Connection, String> {
        let link = Shared::open(self.session.clone(), shared.id.clone()).await?;
        Ok(Connection::through(link, shared.mode))
    }

    /// Tells whether the server confirmed it. Here it is over in any case.
    pub async fn sign_out(&self) -> Result<bool, String> {
        self.session.sign_out().await
    }
}

/// Those a server knows, with what each is called here.
pub const KINDS: [(&str, &str); 4] =
    [("standalone", "Single server"), ("replica_set", "Replica set"), ("sharded", "Sharded"), ("atlas", "Atlas")];

pub fn kind_name(kind: &str) -> String {
    KINDS.iter().find(|(id, _)| *id == kind).map_or(kind, |(_, name)| name).into()
}
