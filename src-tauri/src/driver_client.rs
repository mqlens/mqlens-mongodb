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
    for error in &native.errors {
        eprintln!("[TLS] system certificate store: {error}");
    }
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
}
