//! The MQLens engine that both desktop apps share: today's Tauri app
//! (`src-tauri/`) and the 1.5 GPUI app (`desktop/`). It knows nothing about
//! either one's UI toolkit, so code moves here once it takes plain paths and
//! values instead of an app handle.

pub mod browse;
pub mod connect;
pub mod driver_client;
pub mod durable;
pub mod profiles;
pub mod ssh_tunnel;
pub mod store;
pub mod summary;
pub mod uri;
pub mod vault;
