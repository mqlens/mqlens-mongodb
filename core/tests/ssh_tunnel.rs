//! Its own test binary: it moves the home folder, where known_hosts is read.

#[path = "support/ssh_server.rs"]
mod ssh_server;

use mqlens_core::connect::Connection;
use mqlens_core::oidc::mock_idp::MockIdp;
use mqlens_core::oidc::test_support::{oidc_mongod, simulating_opener};
use mqlens_core::profiles::ConnectionProfile;
use russh::keys::{ssh_key::LineEnding, Algorithm, PrivateKey};

#[test]
fn a_server_behind_ssh_opens_once_its_host_is_known() {
    let home = tempfile::tempdir().unwrap();
    for name in ["HOME", "USERPROFILE"] {
        std::env::set_var(name, home.path());
    }
    std::fs::create_dir(home.path().join(".ssh")).unwrap();
    let known_hosts = home.path().join(".ssh/known_hosts");
    std::fs::write(&known_hosts, "").unwrap();
    let key_file = |name: &str, key: &PrivateKey| {
        let path = home.path().join(name);
        let locked = key.encrypt(&mut rand::rng(), "open sesame").unwrap();
        locked.write_openssh_file(&path, LineEnding::LF).unwrap();
        path
    };
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let mine = key_file("mine", &key);
    let other = key_file("other", &PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap());

    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let idp = MockIdp::start();
        let port = oidc_mongod(&idp.issuer(), false).rsplit(':').next().unwrap().to_string();
        let (ssh_port, known) = ssh_server::start(key.public_key().clone()).await;
        let server = |options: &str, auth: serde_json::Value| -> ConnectionProfile {
            serde_json::from_value(serde_json::json!({
                "id": "x", "name": "x",
                "uri": format!("mongodb://db.internal:{port}/{options}"),
                "oidc": { "allowed_hosts": ["db.internal"] },
                "ssh": { "enabled": true, "host": "127.0.0.1", "port": ssh_port, "user": "ops",
                         "auth": auth }
            }))
            .unwrap()
        };
        let password = |password: &str| serde_json::json!({ "type": "password", "password": password });
        let key = |path, passphrase| serde_json::json!({ "type": "key", "path": path, "passphrase": passphrase });
        let open = async |server: ConnectionProfile| Connection::open(&server, simulating_opener().0).await;

        let error = open(server("", password("fixture"))).await.err().unwrap();
        assert!(error.contains("is not in ~/.ssh/known_hosts"), "{error}");

        std::fs::write(&known_hosts, known).unwrap();
        for refused in [password("wrong"), key(&other, "open sesame"), key(&mine, "wrong")] {
            assert!(open(server("", refused)).await.is_err());
        }
        for (options, auth) in [
            ("", password("fixture")),
            ("?authMechanism=MONGODB-OIDC", password("fixture")),
            ("", key(&mine, "open sesame")),
        ] {
            let connection = open(server(options, auth)).await.unwrap();
            assert_eq!(connection.databases().await.unwrap(), ["shop"]);
        }
    });
}
