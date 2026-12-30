//! What a connection list shows about a saved connection.

use crate::profiles::ConnectionProfile;

pub struct Summary {
    /// Hosts and ports only, never credentials. Empty when the URI has no
    /// MongoDB scheme, since then nothing tells credentials from hosts.
    pub hosts: String,
    pub topology: &'static str,
    pub sign_in: String,
}

pub fn summarize(profile: &ConnectionProfile) -> Summary {
    let uri = profile.uri.trim();
    let srv = uri.strip_prefix("mongodb+srv://");
    let rest = srv.or_else(|| uri.strip_prefix("mongodb://")).unwrap_or("");
    let (before_query, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (credentials, after) = match before_query.rsplit_once('@') {
        Some((credentials, after)) => (Some(credentials), after),
        None => (None, before_query),
    };
    let hosts = after.split('/').next().unwrap_or("");
    let option = |name: &str| {
        query
            .split(['&', ';'])
            .filter_map(|part| part.split_once('='))
            .find(|(key, _)| key.eq_ignore_ascii_case(name))
            .map(|(_, value)| value)
    };

    Summary {
        hosts: hosts.to_string(),
        topology: if srv.is_some() {
            "Cluster, found through DNS"
        } else if hosts.contains(',') || option("replicaSet").is_some() {
            "Replica set"
        } else {
            "Single server"
        },
        sign_in: match option("authMechanism") {
            Some("MONGODB-OIDC") => "OIDC".into(),
            Some("MONGODB-X509") => "Certificate".into(),
            Some("MONGODB-AWS") => "AWS".into(),
            Some("GSSAPI") => "Kerberos".into(),
            Some(other) => other.into(),
            None if credentials.is_some() => "Password".into(),
            None => "No sign-in".into(),
        },
    }
}
