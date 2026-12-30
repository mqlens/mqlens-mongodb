//! An SSH server on this computer that forwards to a private network's hosts.

use russh::keys::{Algorithm, PrivateKey, PublicKey};
use russh::server::{self, Auth, ChannelOpenHandle, Msg, Session, VerifiedPublicKey};
use russh::Channel;
use std::sync::Arc;

#[derive(Clone)]
struct Bastion {
    user_key: PublicKey,
}

impl server::Handler for Bastion {
    type Error = russh::Error;

    async fn auth_password(&mut self, user: &str, password: &str) -> Result<Auth, Self::Error> {
        Ok(if (user, password) == ("ops", "fixture") { Auth::Accept } else { Auth::reject() })
    }

    async fn auth_publickey(&mut self, user: &str, key: VerifiedPublicKey<'_>) -> Result<Auth, Self::Error> {
        let known = user == "ops" && key.public_key.key_data() == self.user_key.key_data();
        Ok(if known { Auth::Accept } else { Auth::reject() })
    }

    /// "db.internal" is this computer, seen from behind the server.
    async fn channel_open_direct_tcpip(
        &mut self,
        channel: Channel<Msg>,
        host: &str,
        port: u32,
        _: &str,
        _: u32,
        reply: ChannelOpenHandle,
        _: &mut Session,
    ) -> Result<(), Self::Error> {
        assert_eq!(host, "db.internal");
        let mut target = tokio::net::TcpStream::connect(("127.0.0.1", port as u16)).await?;
        reply.accept().await;
        tokio::spawn(async move { tokio::io::copy_bidirectional(&mut channel.into_stream(), &mut target).await });
        Ok(())
    }
}

/// Starts it, letting in the owner of a key as well. Returns its port and its
/// line for known_hosts.
pub async fn start(user_key: PublicKey) -> (u16, String) {
    let key = PrivateKey::random(&mut rand::rng(), Algorithm::Ed25519).unwrap();
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let port = listener.local_addr().unwrap().port();
    let known = format!("[127.0.0.1]:{port} {}\n", key.public_key().to_openssh().unwrap());
    let config = Arc::new(server::Config { keys: vec![key], ..Default::default() });
    let bastion = Bastion { user_key };
    tokio::spawn(async move {
        while let Ok((socket, _)) = listener.accept().await {
            let (config, bastion) = (config.clone(), bastion.clone());
            tokio::spawn(async move { server::run_stream(config, socket, bastion).await?.await });
        }
    });
    (port, known)
}
