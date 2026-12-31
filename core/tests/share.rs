use mqlens_core::profiles::ConnectionProfile;
use mqlens_core::share::{all, one, save, Share};
use serde_json::{json, Value};

const OPEN: Share = Share { passwords: true, settings: true };
const SAFE: Share = Share { passwords: false, settings: true };
const BARE: Share = Share { passwords: false, settings: false };

fn profile(uri: &str, more: Value) -> ConnectionProfile {
    let mut all = json!({ "id": "1", "name": "Shop", "uri": uri });
    all.as_object_mut().unwrap().extend(more.as_object().unwrap().clone());
    serde_json::from_value(all).unwrap()
}

#[test]
fn an_address_keeps_only_what_is_asked_for() {
    let uri =
        "mongodb://alice:pw@db1:27017,db2:27017/sales?replicaSet=rs0&proxyHost=p&proxyPassword=ppw&appName=MQLens";
    let read = |uri, share| one(uri, share).unwrap();
    assert_eq!(read(uri, OPEN), uri);
    let safe = "mongodb://alice@db1:27017,db2:27017/sales?replicaSet=rs0&proxyHost=p&appName=MQLens";
    assert_eq!(read(uri, SAFE), safe);
    assert_eq!(read(uri, BARE), "mongodb://alice@db1:27017,db2:27017/sales");
    let bare = Share { passwords: true, settings: false };
    assert_eq!(read(uri, bare), "mongodb://alice:pw@db1:27017,db2:27017/sales");
    assert_eq!(read("mongodb+srv://c.x.net", SAFE), "mongodb+srv://c.x.net");
    assert_eq!(read("mongodb://h/", BARE), "mongodb://h/");
}

#[test]
fn no_secret_stays_in_an_address_to_share() {
    let secrets = [
        "mongodb://u:s3cret@h/",
        "MONGODB://u:s3cret@h/",
        // These need escaping, and were saved without.
        "mongodb://u:s3cret/more@h/",
        "mongodb://u:s3cret@s3cret@h/",
        "mongodb://h/?SSLPEMKeyPassword=s3cret",
        "mongodb://h/?tls=true;tlsCertificateKeyFilePassword=s3cret",
        "mongodb://h/?sslCertificateKeyFilePassword=s3cret&sslClientCertificateKeyPassword=s3cret",
        "mongodb://h/?authMechanismProperties=AWS_SESSION_TOKEN:s3cret",
        "mongodb://h/?authMechanismProperties=A:b,aws_session_token:s3cret",
        "mongodb://h/?tls=true#s3cret",
        "mongodb://h/#s3cret",
        "mongodb://h/?authMechanismProperties=AWS%5FSESSION%5fTOKEN:s3cret",
        "mongodb://h/?proxy%50assword=s3cret",
        "mongodb://h/? proxyPassword=s3cret",
    ];
    for uri in secrets {
        let shared = one(uri, SAFE).unwrap();
        assert!(!shared.contains("s3cret"), "{uri} became {shared}");
    }
    // All of it could be a password.
    let unclear = [
        "mongodb://u:s3?cret@h/",
        "mongodb://bob@corp.com:s3?cret@h/",
        "mongodb://u:s3@cr?et@h/",
        "mongodb://u:s3@cr?x=et@h/",
    ];
    for uri in unclear {
        assert!(one(uri, SAFE).is_err() && one(uri, BARE).is_err(), "{uri}");
        assert_eq!(one(uri, OPEN).unwrap(), uri);
    }
    let known = "mongodb://u@h/?proxyUsername=a%40b";
    assert_eq!(one(known, SAFE).unwrap(), known);
}

#[test]
fn several_are_written_the_way_todays_app_reads_them() {
    let tunnel = |enabled: bool, auth: Value| {
        profile(
            "mongodb://app:pw@10.0.0.5:27017/",
            json!({ "ssh": { "enabled": enabled, "host": "bastion", "port": 2222, "user": "ops", "auth": auth } }),
        )
    };
    let read = |profile: &ConnectionProfile, share| -> Value {
        let text = all(std::slice::from_ref(profile), share).unwrap();
        serde_json::from_str::<Value>(&text).unwrap()["connections"][0].clone()
    };
    let key = tunnel(true, json!({ "type": "key", "path": "/keys/id", "passphrase": "kp" }));
    let safe = json!({
        "name": "Shop", "uri": "mongodb://app@10.0.0.5:27017/",
        "ssh": { "host": "bastion", "port": 2222, "user": "ops", "auth": { "type": "key", "path": "/keys/id" } },
    });
    assert_eq!(read(&key, SAFE), safe);
    assert_eq!(read(&key, OPEN)["ssh"]["auth"]["passphrase"], "kp");
    let password = tunnel(true, json!({ "type": "password", "password": "s3cret" }));
    assert_eq!(read(&password, SAFE)["ssh"]["auth"], json!({ "type": "password" }));
    assert_eq!(read(&password, OPEN)["ssh"]["auth"]["password"], "s3cret");
    let agent = tunnel(true, json!({ "type": "agent" }));
    assert_eq!(read(&agent, SAFE)["ssh"]["auth"], json!({ "type": "agent" }));
    let off = tunnel(false, json!({ "type": "agent" }));
    assert!(read(&off, OPEN).get("ssh").is_none());

    let unclear = profile("mongodb://u:s3?cret@h/", json!({}));
    let error = all(&[key, unclear], SAFE).unwrap_err();
    assert!(error.starts_with("Shop: "), "{error}");
    assert!(!error.contains("cret"), "{error}");
}

#[test]
fn a_file_is_replaced_and_only_its_owner_can_read_it() {
    let folder = tempfile::tempdir().unwrap();
    let file = folder.path().join("connections.json");
    std::fs::write(&file, "before").unwrap();
    save(&file, "after").unwrap();
    assert_eq!(std::fs::read_to_string(&file).unwrap(), "after");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(std::fs::metadata(&file).unwrap().permissions().mode() & 0o777, 0o600);
    }
    assert!(save(&folder.path().join("none").join("x.json"), "x").is_err());
}
