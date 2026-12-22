//! Connection lookup: local config over global config, then name or default.

use std::path::Path;

use crate::config::store::{
    get_current_project_path, global_config_path, load_registry, local_config_path_in, project_key,
};
use crate::config::types::{ConnectionRegistry, ProjectConfig, StoredConnection};
use crate::engine::ConnectionConfig;
use crate::error::{PlenumError, Result};

/// Stored connections by name, plus the name of the default one.
pub type RawConnectionListing = (Vec<(String, StoredConnection)>, Option<String>);

fn load_merged(project_dir: &Path) -> Result<ConnectionRegistry> {
    let global = load_registry(&global_config_path()?)?;
    let local = load_registry(&local_config_path_in(project_dir))?;
    Ok(overlay(global, local))
}

fn load_for_current_dir() -> Result<ConnectionRegistry> {
    let current_dir = std::env::current_dir().map_err(|e| {
        PlenumError::config_error(format!("Could not determine current directory: {e}"))
    })?;
    load_merged(&current_dir)
}

fn overlay(global: ConnectionRegistry, local: ConnectionRegistry) -> ConnectionRegistry {
    let mut merged = global;
    for (path, project) in local.projects {
        let entry = merged.projects.entry(path).or_default();
        entry.connections.extend(project.connections);
        entry.default = project.default.or_else(|| entry.default.take());
    }
    merged
}

fn find<'a>(
    registry: &'a ConnectionRegistry,
    path: &str,
    name: Option<&str>,
) -> Result<&'a StoredConnection> {
    let project = registry.projects.get(path).ok_or_else(|| {
        PlenumError::config_error(format!(
            "No connections found for project path '{path}'. Run 'plenum connect' to create one."
        ))
    })?;

    let name = name.or(project.default.as_deref()).ok_or_else(|| {
        PlenumError::config_error(format!(
            "No default connection set for project '{path}'. \
             Available connections: {:?}. \
             Specify one with --name or set a default in the config.",
            available(project)
        ))
    })?;

    project.connections.get(name).ok_or_else(|| {
        let default_info =
            project.default.as_ref().map(|d| format!(" (default: '{d}')")).unwrap_or_default();
        PlenumError::config_error(format!(
            "Connection '{name}' not found for project '{path}'. \
             Available connections: {:?}{default_info}",
            available(project)
        ))
    })
}

fn available(project: &ProjectConfig) -> Vec<&String> {
    project.connections.keys().collect()
}

/// Resolve a connection using the local config of the current directory.
pub fn resolve_connection(
    project_path: Option<&str>,
    name: Option<&str>,
) -> Result<(ConnectionConfig, bool)> {
    let path = match project_path {
        Some(path) => path.to_string(),
        None => get_current_project_path()?,
    };
    find(&load_for_current_dir()?, &path, name)?.resolve()
}

/// Resolve a connection using the local config of `project_path`, whatever the current directory.
pub fn resolve_connection_in_project(
    project_path: &str,
    name: Option<&str>,
) -> Result<(ConnectionConfig, bool)> {
    let registry = load_merged(Path::new(project_path))?;
    find(&registry, &project_key(project_path), name)?.resolve()
}

/// List the connections of all projects, skipping those whose password cannot be resolved.
pub fn list_connections() -> Result<Vec<(String, String, ConnectionConfig)>> {
    let mut connections = Vec::new();
    for (path, project) in load_for_current_dir()?.projects {
        for (name, config) in resolvable(&path, &project) {
            connections.push((path.clone(), name, config));
        }
    }
    Ok(connections)
}

/// List the connections of one project, skipping those whose password cannot be resolved.
pub fn list_connections_for_project(project_path: &str) -> Result<Vec<(String, ConnectionConfig)>> {
    let registry = load_for_current_dir()?;
    Ok(registry
        .projects
        .get(project_path)
        .map(|project| resolvable(project_path, project))
        .unwrap_or_default())
}

fn resolvable(path: &str, project: &ProjectConfig) -> Vec<(String, ConnectionConfig)> {
    let mut connections = Vec::new();
    for (name, stored) in &project.connections {
        if let Ok((config, _)) = stored.resolve() {
            connections.push((name.clone(), config));
        } else {
            eprintln!("Warning: Could not resolve connection '{name}' for project '{path}'");
        }
    }
    connections
}

/// List stored connections by name without resolving secrets. Callers must not output `password`.
pub fn list_connections_raw(project_path: &str) -> Result<RawConnectionListing> {
    let mut registry = load_for_current_dir()?;
    let project = registry.projects.remove(project_path).unwrap_or_default();
    Ok((project.connections.into_iter().collect(), project.default))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::DatabaseType;
    use std::path::PathBuf;

    fn stored(config: ConnectionConfig) -> StoredConnection {
        StoredConnection {
            config,
            password_env: None,
            password_command: None,
            keychain_entry: None,
            readonly: None,
        }
    }

    fn sqlite(file: &str) -> StoredConnection {
        stored(ConnectionConfig::sqlite(PathBuf::from(file)))
    }

    fn registry(path: &str, names: &[&str], default: Option<&str>) -> ConnectionRegistry {
        let project = ProjectConfig {
            connections: names.iter().map(|n| ((*n).to_string(), sqlite("x.db"))).collect(),
            default: default.map(str::to_string),
        };
        ConnectionRegistry { projects: [(path.to_string(), project)].into() }
    }

    #[test]
    fn test_config_merging_both_connections_visible() {
        let merged = overlay(
            registry("/project1", &["global-conn"], Some("global-conn")),
            registry("/project2", &["local-conn"], Some("local-conn")),
        );
        assert!(find(&merged, "/project1", None).is_ok());
        assert!(find(&merged, "/project2", None).is_ok());
    }

    #[test]
    fn test_config_merging_local_overrides_global() {
        let global = registry("/same/project", &["shared", "global-only"], Some("global-only"));
        let mut local = registry("/same/project", &[], Some("shared"));
        let mysql = ConnectionConfig::mysql(
            "local-host".to_string(),
            3306,
            "user".to_string(),
            "pass".to_string(),
            "db".to_string(),
        );
        let project = local.projects.get_mut("/same/project").unwrap();
        project.connections.insert("shared".to_string(), stored(mysql));

        let merged = overlay(global, local);

        let default = find(&merged, "/same/project", None).unwrap();
        assert_eq!(default.config.engine, DatabaseType::MySQL);
        assert_eq!(default.config.host.as_deref(), Some("local-host"));
        assert!(find(&merged, "/same/project", Some("global-only")).is_ok());
    }

    #[test]
    fn a_local_config_without_a_default_keeps_the_global_default() {
        let merged = overlay(
            registry("/project", &["global-conn"], Some("global-conn")),
            registry("/project", &["local-conn"], None),
        );
        assert_eq!(merged.projects["/project"].default.as_deref(), Some("global-conn"));
    }

    #[test]
    fn available_connections_are_listed_in_name_order() {
        let names = ["zulu", "alpha", "mike", "bravo", "yankee", "charlie"];
        let sorted = r#"["alpha", "bravo", "charlie", "mike", "yankee", "zulu"]"#;

        let unknown =
            find(&registry("/p", &names, Some("alpha")), "/p", Some("nope")).unwrap_err().message();
        assert!(unknown.contains(sorted), "{unknown}");
        assert!(unknown.ends_with("(default: 'alpha')"), "{unknown}");

        let no_default = find(&registry("/p", &names, None), "/p", None).unwrap_err().message();
        assert!(no_default.contains(sorted), "{no_default}");
    }

    #[test]
    fn an_unknown_project_is_an_error() {
        let message = find(&ConnectionRegistry::default(), "/nonexistent", None).unwrap_err();
        assert!(message.message().contains("No connections found for project path '/nonexistent'"));
    }
}
