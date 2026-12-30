//! Its own test binary: it moves the home folder, where known_hosts is read.

#[path = "support/ssh_server.rs"]
mod ssh_server;

use mqlens_core::connect::Connection;
use mqlens_core::oidc::mock_idp::MockIdp;
use mqlens_core::oidc::test_support::{oidc_mongod, simulating_opener};
use mqlens_core::profiles::ConnectionProfile;

#[test]
fn a_server_behind_ssh_opens_once_its_host_is_known() {
    let home = tempfile::tempdir().unwrap();
    for name in ["HOME", "USERPROFILE"] {
        std::env::set_var(name, home.path());
    }
    std::fs::create_dir(home.path().join(".ssh")).unwrap();
    let known_hosts = home.path().join(".ssh/known_hosts");
    std::fs::write(&known_hosts, "").unwrap();

    tokio::runtime::Runtime::new().unwrap().block_on(async {
        let idp = MockIdp::start();
        let port = oidc_mongod(&idp.issuer(), false).rsplit(':').next().unwrap().to_string();
        let (ssh_port, known) = ssh_server::start().await;
        let server = |options: &str, password: &str| -> ConnectionProfile {
            serde_json::from_value(serde_json::json!({
                "id": "x", "name": "x",
                "uri": format!("mongodb://db.internal:{port}/{options}"),
                "oidc": { "allowed_hosts": ["db.internal"] },
                "ssh": { "enabled": true, "host": "127.0.0.1", "port": ssh_port, "user": "ops",
                         "auth": { "type": "password", "password": password } }
            }))
            .unwrap()
        };
        let open = async |server: ConnectionProfile| Connection::open(&server, simulating_opener().0).await;

        let error = open(server("", "fixture")).await.err().unwrap();
        assert!(error.contains("is not in ~/.ssh/known_hosts"), "{error}");

        std::fs::write(&known_hosts, known).unwrap();
        assert!(open(server("", "wrong")).await.is_err());
        for options in ["", "?authMechanism=MONGODB-OIDC"] {
            let connection = open(server(options, "fixture")).await.unwrap();
            assert_eq!(connection.databases().await.unwrap(), ["shop"]);
        }
    });
}
