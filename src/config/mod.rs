//! Named database connections, stored per project.
//!
//! Precedence: `<project>/.plenum/config.json` over the per-user `connections.json`.

mod credentials;
mod resolve;
mod store;
mod types;

pub use credentials::{lookup_keychain_password, read_env, run_password_command};
pub use resolve::{
    find_connection_in_project, list_connections_raw, resolve_connection_in_project,
    RawConnectionListing,
};
pub use store::{get_current_project_path, save_connection_in_project};
pub use types::{
    ConfigLocation, ConnectionRegistry, KeychainEntry, ProjectConfig, StoredConnection,
};
