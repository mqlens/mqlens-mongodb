//! Reading a connection URI the way the MongoDB driver does.

pub fn normalize_mongodb_uri_options(uri: &str) -> String {
    let Some(query_start) = uri.find('?') else {
        return uri.to_string();
    };

    let (prefix, query_with_marker) = uri.split_at(query_start + 1);
    let (query, fragment) = match query_with_marker.find('#') {
        Some(fragment_start) => query_with_marker.split_at(fragment_start),
        None => (query_with_marker, ""),
    };

    let mut normalized_parts = Vec::new();

    for part in query.split(['&', ';']) {
        let (key, value) = match part.split_once('=') {
            Some((key, value)) => (key, Some(value)),
            None => (part, None),
        };
        let key_lower = key.to_ascii_lowercase();

        // Map legacy/case-variant option names to spellings this Rust driver accepts.
        // The rustls-backed driver does not parse tlsAllowInvalidHostnames directly;
        // tlsInsecure is the compatible URI-level way to accept hostname mismatches.
        let (normalized_key, normalized_value) = match (key_lower.as_str(), value) {
            ("ssl", _) => ("tls", value.map(str::to_string)),
            (
                "sslinvalidhostnameallowed"
                | "sslallowinvalidhostname"
                | "sslallowinvalidhostnames"
                | "tlsallowinvalidhostname"
                | "tlsallowinvalidhostnames",
                _,
            ) => ("tlsInsecure", value.map(str::to_string)),
            (
                "sslinvalidcertificateallowed"
                | "sslallowinvalidcertificate"
                | "sslallowinvalidcertificates"
                | "tlsallowinvalidcertificate"
                | "tlsallowinvalidcertificates",
                _,
            ) => {
                ("tlsAllowInvalidCertificates", value.map(str::to_string))
            }
            ("sslcafile" | "tlscafile", _) => ("tlsCAFile", value.map(str::to_string)),
            ("sslcertificatekeyfile" | "sslpemkeyfile" | "tlscertificatekeyfile", _) => {
                ("tlsCertificateKeyFile", value.map(str::to_string))
            }
            (
                "sslcertificatekeyfilepassword"
                | "sslpemkeypassword"
                | "tlscertificatekeyfilepassword",
                _,
            ) => ("tlsCertificateKeyFilePassword", value.map(str::to_string)),
            ("tlsinsecure", _) => ("tlsInsecure", value.map(str::to_string)),
            ("localthreshold", _) => ("localThresholdMS", value.map(str::to_string)),
            ("gssapiservicename", Some(value)) => {
                ("authMechanismProperties", Some(format!("SERVICE_NAME:{value}")))
            }
            ("gssapiservicename", None) => ("authMechanismProperties", None),
            _ => (key, value.map(str::to_string)),
        };

        let normalized_part = match normalized_value {
            Some(value) => format!("{}={}", normalized_key, value),
            None => normalized_key.to_string(),
        };
        normalized_parts.push(normalized_part);
    }

    // The driver refuses tlsInsecure beside tlsAllowInvalidCertificates, and
    // tlsInsecure=true already covers it. Asking for invalid hostnames with
    // strict certificates is left for the driver to refuse: it cannot do that.
    let has = |option: &str| normalized_parts.iter().any(|part| part.eq_ignore_ascii_case(option));
    let redundant = if has("tlsInsecure=true") && has("tlsAllowInvalidCertificates=true") {
        Some("tlsAllowInvalidCertificates=")
    } else if has("tlsInsecure=false") {
        Some("tlsInsecure=").filter(|_| has("tlsAllowInvalidCertificates=true") || has("tlsAllowInvalidCertificates=false"))
    } else {
        None
    };
    if let Some(option) = redundant {
        normalized_parts.retain(|part| !part.starts_with(option));
    }

    let normalized_query = normalized_parts.join("&");

    format!("{}{}{}", prefix, normalized_query, fragment)
}

/// Whether a connection string asks for `MONGODB-OIDC`, decided from the
/// string alone — no `ClientOptions::parse`, which can perform SRV and TXT
/// lookups.
///
/// It reads the exact string the driver is given — the URI after
/// `normalize_mongodb_uri_options`, which turns `;` into `&` and puts any
/// `#…` back after the query — and tokenises it the way driver 3.9.0's
/// `ConnectionString::parse` does: the query starts at the first `?`, options
/// split on `&` only, with no fragment handling (so `#&authMechanism=…` is
/// still an option), keys compared lowercased, values percent-decoded. Two
/// deliberate supersets, since a guard should err towards refusing: the key
/// is trimmed, and the value is trimmed and compared case-insensitively where
/// the driver wants an exact `MONGODB-OIDC`.
///
/// The URI is the only place the mechanism can come from: an SRV TXT record
/// may carry only `authSource`, `replicaSet` and `loadBalanced`.
pub fn uri_requests_oidc(uri: &str) -> bool {
    let normalized = normalize_mongodb_uri_options(uri);
    let Some((_, query)) = normalized.split_once('?') else {
        return false;
    };
    query.split('&').any(|pair| {
        let Some((key, value)) = pair.split_once('=') else {
            return false;
        };
        let value = percent_encoding::percent_decode_str(value).decode_utf8_lossy();
        key.trim().to_lowercase() == "authmechanism" && value.trim().eq_ignore_ascii_case("MONGODB-OIDC")
    })
}

pub fn is_loopback_host(host: &str) -> bool {
    let host = host.trim_start_matches('[').trim_end_matches(']');
    host.eq_ignore_ascii_case("localhost")
        || host
            .parse::<std::net::IpAddr>()
            .map(|ip| ip.is_loopback())
            .unwrap_or(false)
}
