//! MONGODB-OIDC support (#430). The flow is shared with the 1.5 app and lives in
//! `core/`; what stays here needs the whole app.

pub use mqlens_core::oidc::*;

#[cfg(test)]
mod handshake_tests;
