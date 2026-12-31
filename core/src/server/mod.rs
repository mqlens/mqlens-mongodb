//! Reaching databases through an MQLens Server instead of a direct MongoDB
//! connection: the protocol, the accounts and the signed-in session.

pub mod accounts;
pub mod channel;
pub mod console;
pub mod errors;
#[cfg(feature = "test-support")]
pub mod fake;
#[cfg(feature = "test-support")]
mod fake_console;
pub(crate) mod jobs;
pub mod pb;
pub mod session;
pub mod shared;
pub(crate) mod shell;
pub mod signed_in;
