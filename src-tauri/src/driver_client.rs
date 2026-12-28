//! Building the MongoDB driver's client.

use base64::Engine as _;
use mongodb::options::{ClientOptions, Tls};
use std::io::Write as _;

/// A driver client that trusts the operating system's certificate store as
/// well as Mozilla's bundled roots, the only ones the driver knows. A network
/// that inspects TLS signs with a company root found only in the OS store.
///
/// The driver takes extra roots only as a CA file, and that file replaces its
/// bundled roots, so both sets are written to it. It is read while the client
/// is built and can go afterwards. A CA file of the user's own is left alone,
/// and nothing is needed when certificates are not checked.
pub fn new_client(mut options: ClientOptions) -> mongodb::error::Result<mongodb::Client> {
    let mut bundle = None;
    if let Some(Tls::Enabled(tls)) = &mut options.tls {
        if tls.ca_file_path.is_none() && tls.allow_invalid_certificates != Some(true) {
            // Without the file the driver still has Mozilla's roots, which is
            // enough for most servers, so failing to write it is not fatal.
            match write_root_bundle() {
                Ok(file) => {
                    tls.ca_file_path = Some(file.path().to_path_buf());
                    bundle = Some(file);
                }
                Err(e) => eprintln!("[TLS] could not add the system certificate store: {e}"),
            }
        }
    }
    let client = mongodb::Client::with_options(options);
    drop(bundle);
    client
}

fn write_root_bundle() -> std::io::Result<tempfile::NamedTempFile> {
    let native = rustls_native_certs::load_native_certs();
    let mut pem = String::new();
    for cert in native.certs.iter().chain(webpki_root_certs::TLS_SERVER_ROOT_CERTS) {
        let body = base64::engine::general_purpose::STANDARD.encode(cert);
        pem.push_str("-----BEGIN CERTIFICATE-----\n");
        for line in body.as_bytes().chunks(64) {
            pem.push_str(std::str::from_utf8(line).expect("base64 is ASCII"));
            pem.push('\n');
        }
        pem.push_str("-----END CERTIFICATE-----\n");
    }
    let mut file = tempfile::NamedTempFile::new()?;
    file.write_all(pem.as_bytes())?;
    file.flush()?;
    Ok(file)
}

#[cfg(test)]
mod tests {
    use super::*;
    use rustls::pki_types::{pem::PemObject as _, CertificateDer};

    /// Atlas chains to public roots, which Windows only installs once
    /// something asks for them: adding the OS store must not cost Mozilla's.
    #[test]
    fn the_bundle_keeps_every_mozilla_root() {
        let file = write_root_bundle().unwrap();
        let bundled: Vec<CertificateDer<'static>> =
            CertificateDer::pem_file_iter(file.path()).unwrap().collect::<Result<_, _>>().unwrap();
        for root in webpki_root_certs::TLS_SERVER_ROOT_CERTS {
            assert!(bundled.contains(root));
        }
    }

    /// A MongoDB with one user, `app` / `secret`, that ends a SCRAM login as
    /// servers before 4.4 and some compatible services do: its proof comes with
    /// `done: false`, and only an empty `saslContinue` finishes the login.
    /// Everything but hello is refused until then.
    /// `closing` is the conversationId and `done` it answers that one with.
    async fn server_with_the_extra_round_trip(closing: (i32, bool)) -> u16 {
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move {
            while let Ok((socket, _)) = listener.accept().await {
                tokio::spawn(serve(socket, closing));
            }
        });
        port
    }

    async fn serve(mut socket: tokio::net::TcpStream, closing: (i32, bool)) -> std::io::Result<()> {
        use hmac::{Hmac, KeyInit as _, Mac as _};
        use mongodb::bson::{doc, spec::BinarySubtype, Binary, Document};
        use tokio::io::{AsyncReadExt as _, AsyncWriteExt as _};

        const SALT: &[u8] = b"0123456789abcdef";
        const ITERATIONS: u32 = 4096;
        let hmac = |key: &[u8], message: &[u8]| {
            let mut mac = Hmac::<sha2::Sha256>::new_from_slice(key).unwrap();
            mac.update(message);
            mac.finalize().into_bytes().to_vec()
        };
        let sasl = |payload: Vec<u8>, conversation: i32, done: bool| {
            let payload = Binary { subtype: BinarySubtype::Generic, bytes: payload };
            doc! { "ok": 1, "conversationId": conversation, "done": done, "payload": payload }
        };
        // What the two sides have said so far, which the server's proof signs.
        let mut said = String::new();
        let mut logged_in = false;

        loop {
            // Header (length, id, response to, opcode), flags, section kind, body.
            let mut header = [0u8; 16];
            socket.read_exact(&mut header).await?;
            let length = i32::from_le_bytes(header[..4].try_into().unwrap()) as usize;
            let mut message = vec![0u8; length - 16];
            socket.read_exact(&mut message).await?;
            let command = Document::from_reader(&message[5..]).unwrap();
            let payload = command.get_binary_generic("payload").map(|p| String::from_utf8(p.clone()).unwrap());

            let reply = match command.keys().next().unwrap().as_str() {
                "hello" | "isMaster" | "ismaster" => doc! {
                    "ok": 1, "helloOk": true, "isWritablePrimary": true, "ismaster": true,
                    "minWireVersion": 0, "maxWireVersion": 21, "maxBsonObjectSize": 16_777_216,
                    "maxMessageSizeBytes": 48_000_000, "maxWriteBatchSize": 100_000,
                },
                "saslStart" => {
                    let first = payload.unwrap().strip_prefix("n,,").unwrap().to_string();
                    let nonce = first.split_once("r=").unwrap().1;
                    let salt = base64::engine::general_purpose::STANDARD.encode(SALT);
                    let answer = format!("r={nonce}server,s={salt},i={ITERATIONS}");
                    said = format!("{first},{answer}");
                    sasl(answer.into_bytes(), 1, false)
                }
                "saslContinue" if payload.as_deref() == Ok("") => {
                    logged_in = true;
                    sasl(Vec::new(), closing.0, closing.1)
                }
                "saslContinue" => {
                    let last = payload.unwrap();
                    said = format!("{said},{}", last.split_once(",p=").unwrap().0);
                    let salted = pbkdf2::pbkdf2_hmac_array::<sha2::Sha256, 32>(b"secret", SALT, ITERATIONS);
                    let proof = hmac(&hmac(&salted, b"Server Key"), said.as_bytes());
                    let proof = base64::engine::general_purpose::STANDARD.encode(proof);
                    sasl(format!("v={proof}").into_bytes(), 1, false)
                }
                _ if logged_in => doc! { "ok": 1 },
                _ => doc! { "ok": 0, "code": 13, "codeName": "Unauthorized", "errmsg": "requires authentication" },
            };

            let mut body = Vec::new();
            reply.to_writer(&mut body).unwrap();
            let mut out = ((16 + 5 + body.len()) as i32).to_le_bytes().to_vec();
            out.extend([0; 4]);
            out.extend(&header[4..8]);
            out.extend(2013i32.to_le_bytes());
            out.extend([0; 5]);
            out.extend(body);
            socket.write_all(&out).await?;
        }
    }

    async fn log_in(closing: (i32, bool)) -> mongodb::error::Result<()> {
        let port = server_with_the_extra_round_trip(closing).await;
        let uri = format!("mongodb://app:secret@127.0.0.1:{port}/?directConnection=true&authMechanism=SCRAM-SHA-256");
        let client = new_client(ClientOptions::parse(uri).await?)?;
        client.database("admin").run_command(mongodb::bson::doc! { "ping": 1 }).await.map(|_| ())
    }

    /// Driver 3.9.0 dropped the empty exchange and refused such a server with
    /// "expected SCRAM authentication to have completed" (#327). The patched
    /// driver in `vendor/mongodb` has it back; if this fails after an upgrade,
    /// the patch is no longer applied.
    #[tokio::test]
    async fn logs_in_to_a_server_that_ends_scram_with_an_empty_exchange() {
        log_in((1, true)).await.unwrap();
    }

    #[tokio::test]
    async fn refuses_a_closing_reply_from_another_conversation() {
        let error = log_in((2, true)).await.unwrap_err().to_string();
        assert!(error.contains("mismatched conversationId"), "{error}");
    }

    #[tokio::test]
    async fn refuses_a_closing_reply_that_does_not_finish_the_login() {
        let error = log_in((1, false)).await.unwrap_err().to_string();
        assert!(error.contains("authentication did not complete successfully"), "{error}");
    }
}
