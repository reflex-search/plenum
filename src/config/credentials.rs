//! Secret lookup. The only place that reads environment variables, runs commands or opens the keychain.

use crate::config::types::StoredConnection;
use crate::engine::ConnectionConfig;
use crate::error::{PlenumError, Result};

impl StoredConnection {
    /// Fill in the password from the configured source. Returns the config and the stored `readonly` flag.
    pub fn resolve(&self) -> Result<(ConnectionConfig, bool)> {
        let mut config = self.config.clone();

        match (&self.password_env, &self.password_command, &self.keychain_entry) {
            (None, None, None) => {}
            (Some(var), None, None) => {
                let password = std::env::var(var).map_err(|_| {
                    PlenumError::config_error(format!(
                        "Environment variable {var} not found for password"
                    ))
                })?;
                config.password = Some(password);
            }
            (None, Some(command), None) => {
                config.password = Some(run_password_command_pub(command)?);
            }
            (None, None, Some(entry)) => {
                config.password =
                    Some(lookup_keychain_password_pub(&entry.service, &entry.account)?);
            }
            _ => {
                return Err(PlenumError::config_error(
                    "Only one password source is allowed per connection: \
                     password_env, password_command, or keychain_entry",
                ));
            }
        }

        Ok((config, self.readonly.unwrap_or(false)))
    }
}

/// Run a command with `sh -c` and return its trimmed stdout. Failure or empty output is an error.
pub fn run_password_command_pub(command: &str) -> Result<String> {
    let output = std::process::Command::new("sh").arg("-c").arg(command).output().map_err(|e| {
        PlenumError::config_error(format!("Failed to execute password_command: {e}"))
    })?;

    if !output.status.success() {
        let code = output.status.code().map_or_else(|| "signal".to_string(), |c| c.to_string());
        return Err(PlenumError::config_error(format!(
            "password_command exited with non-zero status ({code})"
        )));
    }

    let stdout = String::from_utf8(output.stdout)
        .map_err(|_| PlenumError::config_error("password_command output is not valid UTF-8"))?;

    let password = stdout.trim().to_string();
    if password.is_empty() {
        return Err(PlenumError::config_error("password_command produced empty output"));
    }

    Ok(password)
}

/// Read a non-empty value from exactly the named environment variable.
pub fn read_env(var: &str) -> Result<String> {
    match std::env::var(var) {
        Ok(value) if !value.is_empty() => Ok(value),
        Ok(_) => {
            Err(PlenumError::invalid_input(format!("Environment variable {var} is set but empty")))
        }
        Err(_) => Err(PlenumError::invalid_input(format!("Environment variable {var} is not set"))),
    }
}

/// Read a password from the OS keychain.
#[cfg(not(test))]
pub fn lookup_keychain_password_pub(service: &str, account: &str) -> Result<String> {
    let entry = keyring::Entry::new(service, account).map_err(|_| {
        PlenumError::config_error(format!(
            "Could not access keychain for service '{service}', account '{account}'"
        ))
    })?;

    entry.get_password().map_err(|_| missing_keychain_password(service, account))
}

/// Read a password from the in-memory keychain of the current test thread.
#[cfg(test)]
pub fn lookup_keychain_password_pub(service: &str, account: &str) -> Result<String> {
    tests::MOCK_KEYCHAIN
        .with_borrow(|k| k.get(&(service.to_string(), account.to_string())).cloned())
        .ok_or_else(|| missing_keychain_password(service, account))
}

fn missing_keychain_password(service: &str, account: &str) -> PlenumError {
    PlenumError::config_error(format!(
        "No password found in keychain for service '{service}', account '{account}'"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::config::types::KeychainEntry;
    use std::cell::RefCell;
    use std::collections::BTreeMap;

    thread_local! {
        pub static MOCK_KEYCHAIN: RefCell<BTreeMap<(String, String), String>> =
            const { RefCell::new(BTreeMap::new()) };
    }

    fn stored(password: &str) -> StoredConnection {
        StoredConnection {
            config: ConnectionConfig::postgres(
                "localhost".to_string(),
                5432,
                "user".to_string(),
                password.to_string(),
                "db".to_string(),
            ),
            password_env: None,
            password_command: None,
            keychain_entry: None,
            readonly: None,
        }
    }

    fn with_command(command: &str) -> StoredConnection {
        StoredConnection { password_command: Some(command.to_string()), ..stored("inline") }
    }

    fn with_keychain(service: &str, account: &str) -> StoredConnection {
        let entry = KeychainEntry { service: service.to_string(), account: account.to_string() };
        StoredConnection { keychain_entry: Some(entry), ..stored("inline") }
    }

    fn password(stored: &StoredConnection) -> Option<String> {
        stored.resolve().unwrap().0.password
    }

    #[test]
    fn test_stored_connection_resolve_direct_password() {
        assert_eq!(password(&stored("pass")).as_deref(), Some("pass"));
    }

    #[test]
    fn test_stored_connection_resolve_env_var() {
        std::env::set_var("PLENUM_TEST_RESOLVE_ENV", "secret");
        let mut connection = stored("unused");
        connection.config.password = None;
        connection.password_env = Some("PLENUM_TEST_RESOLVE_ENV".to_string());
        assert_eq!(password(&connection).as_deref(), Some("secret"));
        std::env::remove_var("PLENUM_TEST_RESOLVE_ENV");
    }

    #[test]
    fn test_password_env_overrides_inline_password_on_resolve() {
        std::env::set_var("PLENUM_TEST_PWD_OVERRIDE", "from-env");
        let connection = StoredConnection {
            password_env: Some("PLENUM_TEST_PWD_OVERRIDE".to_string()),
            ..stored("inline")
        };
        assert_eq!(password(&connection).as_deref(), Some("from-env"));
        std::env::remove_var("PLENUM_TEST_PWD_OVERRIDE");
    }

    #[test]
    fn test_stored_connection_resolve_missing_env_var() {
        let connection = StoredConnection {
            password_env: Some("NONEXISTENT_VAR".to_string()),
            ..stored("inline")
        };
        let message = connection.resolve().unwrap_err().message();
        assert!(message.contains("Environment variable NONEXISTENT_VAR not found"), "{message}");
    }

    #[test]
    fn test_stored_connection_readonly_true() {
        let connection = StoredConnection { readonly: Some(true), ..stored("pass") };
        assert!(connection.resolve().unwrap().1);
    }

    #[test]
    fn test_stored_connection_readonly_false() {
        let connection = StoredConnection { readonly: Some(false), ..stored("pass") };
        assert!(!connection.resolve().unwrap().1);
    }

    #[test]
    fn test_stored_connection_readonly_defaults_to_false() {
        assert!(!stored("pass").resolve().unwrap().1);
    }

    #[test]
    fn test_password_command_echo_resolves() {
        let connection = with_command("echo 'secretpassword'");
        assert_eq!(password(&connection).as_deref(), Some("secretpassword"));
    }

    #[test]
    fn test_password_command_output_is_trimmed() {
        assert_eq!(password(&with_command("printf '  trimmed  '")).as_deref(), Some("trimmed"));
    }

    #[test]
    fn test_password_command_nonzero_exit_is_error() {
        let message = with_command("exit 1").resolve().unwrap_err().message();
        assert!(message.contains("non-zero"), "{message}");
    }

    #[test]
    fn test_password_command_empty_output_is_error() {
        let message = with_command("echo ''").resolve().unwrap_err().message();
        assert!(message.contains("empty output"), "{message}");
    }

    #[test]
    fn test_keychain_entry_resolves_via_mock() {
        let key = ("plenum-test-svc".to_string(), "plenum-test-user".to_string());
        MOCK_KEYCHAIN.with_borrow_mut(|k| k.insert(key, "mock-keychain-password".to_string()));
        let connection = with_keychain("plenum-test-svc", "plenum-test-user");
        assert_eq!(password(&connection).as_deref(), Some("mock-keychain-password"));
    }

    #[test]
    fn test_keychain_entry_missing_key_is_error() {
        let connection = with_keychain("nonexistent-service", "nonexistent-account");
        let message = connection.resolve().unwrap_err().message();
        assert!(message.contains("keychain"), "{message}");
    }

    #[test]
    fn test_multiple_credential_sources_is_error() {
        let connection = StoredConnection {
            password_env: Some("SOME_VAR".to_string()),
            ..with_command("echo secret")
        };
        let message = connection.resolve().unwrap_err().message();
        assert!(message.contains("Only one password source"), "{message}");
    }

    #[test]
    fn read_env_tells_an_empty_variable_from_a_missing_one() {
        std::env::set_var("PLENUM_TEST_READ_ENV_EMPTY", "");
        let empty = read_env("PLENUM_TEST_READ_ENV_EMPTY").unwrap_err().message();
        std::env::remove_var("PLENUM_TEST_READ_ENV_EMPTY");
        assert!(empty.contains("is set but empty"), "{empty}");
        let missing = read_env("PLENUM_TEST_READ_ENV_MISSING").unwrap_err().message();
        assert!(missing.contains("is not set"), "{missing}");
    }
}
