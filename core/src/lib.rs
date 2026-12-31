//! The MQLens engine that both desktop apps share: today's Tauri app
//! (`src-tauri/`) and the 1.5 GPUI app (`desktop/`). It knows nothing about
//! either one's UI toolkit, so code moves here once it takes plain paths and
//! values instead of an app handle.

// `test-support` accepts a plain-HTTP identity provider on this computer.
#[cfg(all(feature = "test-support", not(debug_assertions)))]
compile_error!("the test-support feature must never be in a release build");

pub mod ai;
pub mod ai_providers;
pub mod assistant;
pub mod browse;
pub mod collections;
pub mod compare;
pub mod complete;
pub mod connect;
pub mod copy;
pub mod connection_test;
pub mod driver_client;
pub mod dump;
pub mod durable;
pub mod edit;
pub mod export;
pub mod files;
pub mod generate;
pub mod import;
pub mod indexes;
pub mod monitor;
pub mod mcp;
pub mod mcp_tools;
pub mod mongotools;
pub mod oidc;
pub mod oidc_cache;
pub mod oidc_login;
pub mod pipeline;
mod place;
pub mod profiles;
pub mod query_text;
pub mod schema;
pub mod server;
pub mod share;
pub mod settings;
pub mod shell;
pub mod ssh_tunnel;
pub mod store;
pub mod summary;
pub mod sync;
pub mod tree;
pub mod uri;
pub mod users;
pub mod vault;
pub mod watch;
