//! What a connection list shows about a saved connection.

use crate::profiles::ConnectionProfile;

pub struct Summary {
    /// Hosts and ports only, never credentials. Empty when the URI does
    /// not show for certain where its credentials end.
    pub hosts: String,
    pub topology: &'static str,
    pub sign_in: String,
}

pub fn summarize(profile: &ConnectionProfile) -> Summary {
    let uri = profile.uri.trim();
    let srv = uri.strip_prefix("mongodb+srv://");
    let rest = srv.or_else(|| uri.strip_prefix("mongodb://")).unwrap_or("");
    let (before_query, query) = rest.split_once('?').unwrap_or((rest, ""));
    let (has_credentials, after, query) = match before_query.rsplit_once('@') {
        // An `@` after the `?` may mean the `?` belongs to an unescaped password,
        // so everything here could be part of it.
        _ if query.contains('@') => (true, "", ""),
        Some((_, after)) => (true, after, query),
        None => (false, before_query, query),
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
            None if has_credentials => "Password".into(),
            None => "No sign-in".into(),
        },
    }
}
