use mqlens_core::profiles::ConnectionProfile;
use mqlens_core::summary::{summarize, Summary};

fn summary(uri: &str) -> Summary {
    let profile: ConnectionProfile =
        serde_json::from_value(serde_json::json!({ "id": "x", "name": "x", "uri": uri })).unwrap();
    summarize(&profile)
}

#[test]
fn a_local_server_without_sign_in() {
    let s = summary("mongodb://localhost:27017/");
    assert_eq!((s.hosts.as_str(), s.topology, s.sign_in.as_str()), ("localhost:27017", "Single server", "No sign-in"));
}

#[test]
fn credentials_never_reach_the_summary() {
    // The last `@` ends the credentials: a password may hold an unescaped one.
    let s = summary("mongodb://reader:not@secret@db.example.net:27017/admin?tls=true");
    assert_eq!(s.hosts, "db.example.net:27017");
    assert_eq!(s.sign_in, "Password");
}

#[test]
fn an_unreadable_uri_shows_nothing_rather_than_its_text() {
    assert_eq!(summary("reader:not-a-secret@db.example.net").hosts, "");
}

#[test]
fn several_hosts_or_a_set_name_make_a_replica_set() {
    assert_eq!(summary("mongodb://a:1,b:2/").topology, "Replica set");
    assert_eq!(summary("mongodb://a:1/?replicaSet=rs0").topology, "Replica set");
}

#[test]
fn an_srv_address_is_a_cluster_found_through_dns() {
    let s = summary("mongodb+srv://prod.example.net/?retryWrites=true");
    assert_eq!((s.hosts.as_str(), s.topology), ("prod.example.net", "Cluster, found through DNS"));
}

#[test]
fn the_sign_in_follows_the_mechanism() {
    for (mechanism, label) in [
        ("MONGODB-OIDC", "OIDC"),
        ("MONGODB-X509", "Certificate"),
        ("MONGODB-AWS", "AWS"),
        ("GSSAPI", "Kerberos"),
        ("SCRAM-SHA-256", "SCRAM-SHA-256"),
    ] {
        assert_eq!(summary(&format!("mongodb://a:1/?authMechanism={mechanism}")).sign_in, label);
    }
}

#[test]
fn an_unescaped_question_mark_in_a_password_shows_no_host() {
    // Nothing tells where such credentials end, so no part may be shown.
    for uri in [
        "mongodb://reader:pa?ss@db.example.net/",
        "mongodb://reader@corp:pa?ss@db.example.net/",
        "mongodb+srv://reader:pa?authMechanism=ss@db.example.net/",
    ] {
        let s = summary(uri);
        assert_eq!((s.hosts.as_str(), s.sign_in.as_str()), ("", "Password"), "{uri}");
    }
}
