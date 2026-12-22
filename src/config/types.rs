//! What the config files contain.

use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

use crate::engine::ConnectionConfig;

/// The connections of one project. This is the whole content of a local config file.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ProjectConfig {
    pub connections: BTreeMap<String, StoredConnection>,

    /// Name of the connection used when none is given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub default: Option<String>,
}

/// Projects by canonical path. This is the whole content of the global config file.
#[derive(Debug, Clone, Serialize, Deserialize, Default)]
pub struct ConnectionRegistry {
    pub projects: BTreeMap<String, ProjectConfig>,
}

/// Names a credential in the OS keychain.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct KeychainEntry {
    pub service: String,
    pub account: String,
}

/// A connection plus at most one indirect password source.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct StoredConnection {
    #[serde(flatten)]
    pub config: ConnectionConfig,

    /// Environment variable that holds the password.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_env: Option<String>,

    /// Shell command whose trimmed stdout is the password, run on every resolution.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub password_command: Option<String>,

    /// Keychain entry that holds the password.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub keychain_entry: Option<KeychainEntry>,

    /// Kept for old config files. Plenum is read-only whatever this says.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub readonly: Option<bool>,
}

/// Which config file to write.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfigLocation {
    /// `<project>/.plenum/config.json`, meant to be shared by a team.
    Local,
    /// `connections.json` in the user's config directory.
    Global,
}

#[cfg(test)]
mod tests {
    use super::*;

    fn stored() -> StoredConnection {
        StoredConnection {
            config: ConnectionConfig::postgres(
                "localhost".to_string(),
                5432,
                "user".to_string(),
                "pass".to_string(),
                "db".to_string(),
            ),
            password_env: None,
            password_command: None,
            keychain_entry: None,
            readonly: None,
        }
    }

    fn without_password() -> StoredConnection {
        let mut stored = stored();
        stored.config.password = None;
        stored
    }

    fn round_trip(stored: &StoredConnection) -> (String, StoredConnection) {
        let json = serde_json::to_string(stored).unwrap();
        let parsed = serde_json::from_str(&json).unwrap();
        (json, parsed)
    }

    #[test]
    fn test_empty_registry() {
        assert!(ConnectionRegistry::default().projects.is_empty());
    }

    #[test]
    fn test_connection_registry_serialization() {
        let project = ProjectConfig {
            connections: [("test".to_string(), stored())].into(),
            default: Some("test".to_string()),
        };
        let registry =
            ConnectionRegistry { projects: [("/test/project".to_string(), project)].into() };
        assert_eq!(
            serde_json::to_value(&registry).unwrap(),
            serde_json::json!({"projects": {"/test/project": {
                "connections": {"test": {
                    "engine": "postgres", "host": "localhost", "port": 5432,
                    "user": "user", "password": "pass", "database": "db"
                }},
                "default": "test"
            }}})
        );
    }

    #[test]
    fn test_readonly_serialization() {
        let (json, parsed) = round_trip(&StoredConnection { readonly: Some(true), ..stored() });
        assert!(json.contains("\"readonly\":true"), "{json}");
        assert_eq!(parsed.readonly, Some(true));
    }

    #[test]
    fn test_readonly_not_serialized_when_none() {
        assert!(!round_trip(&stored()).0.contains("readonly"));
    }

    #[test]
    fn test_password_env_serialization_roundtrip() {
        let password_env = Some("MY_DB_PASS".to_string());
        let (json, parsed) = round_trip(&StoredConnection { password_env, ..without_password() });
        assert!(json.contains("\"password_env\":\"MY_DB_PASS\""), "{json}");
        assert!(!json.contains("\"password\":"), "{json}");
        assert_eq!(parsed.password_env.as_deref(), Some("MY_DB_PASS"));
        assert!(parsed.config.password.is_none());
    }

    #[test]
    fn test_password_env_not_serialized_when_none() {
        assert!(!round_trip(&stored()).0.contains("password_env"));
    }

    #[test]
    fn test_password_command_serialization_roundtrip() {
        let password_command = Some("op read op://vault/item/password".to_string());
        let (json, parsed) =
            round_trip(&StoredConnection { password_command, ..without_password() });
        assert!(json.contains("\"password_command\""), "{json}");
        assert!(!json.contains("\"password\":"), "{json}");
        assert_eq!(parsed.password_command.as_deref(), Some("op read op://vault/item/password"));
        assert!(parsed.config.password.is_none());
    }

    #[test]
    fn test_keychain_entry_serialization_roundtrip() {
        let entry = KeychainEntry { service: "myapp".to_string(), account: "db-prod".to_string() };
        let (json, parsed) =
            round_trip(&StoredConnection { keychain_entry: Some(entry), ..without_password() });
        assert!(json.contains("\"keychain_entry\""), "{json}");
        assert!(!json.contains("\"password\":"), "{json}");
        let entry = parsed.keychain_entry.unwrap();
        assert_eq!((entry.service.as_str(), entry.account.as_str()), ("myapp", "db-prod"));
    }
}
