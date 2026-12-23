//! Config files on disk. The only place that writes them.
//!
//! A save locks `<config>.lock`, reads the config again, writes `<config>.tmp` and renames it over
//! the config. Readers take no lock: the rename shows them the old file or the new one.
//! The protocol is model-checked in `tests/config_store_model.rs`; change both together.

use std::fs::{self, File, OpenOptions, TryLockError};
use std::io::{self, ErrorKind, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::config::types::{ConfigLocation, ConnectionRegistry, ProjectConfig, StoredConnection};
use crate::error::{PlenumError, Result};

const LOCK_WAIT: Duration = Duration::from_secs(10);
const LOCK_POLL: Duration = Duration::from_millis(5);

pub(super) fn local_config_path_in(project_dir: &Path) -> PathBuf {
    project_dir.join(".plenum").join("config.json")
}

pub(super) fn global_config_path() -> Result<PathBuf> {
    let config_dir = dirs::config_dir()
        .ok_or_else(|| PlenumError::config_error("Could not determine user config directory"))?;
    Ok(config_dir.join("plenum").join("connections.json"))
}

/// The canonical current directory, which is the key of the current project.
pub fn get_current_project_path() -> Result<String> {
    let current_dir = std::env::current_dir().map_err(|e| {
        PlenumError::config_error(format!("Could not determine current directory: {e}"))
    })?;

    let canonical = current_dir.canonicalize().map_err(|e| {
        PlenumError::config_error(format!("Could not canonicalize current directory: {e}"))
    })?;

    canonical
        .to_str()
        .ok_or_else(|| PlenumError::config_error("Current directory path contains invalid UTF-8"))
        .map(str::to_string)
}

/// The key of a project: its canonical path, or the path as given if it does not exist.
pub(super) fn project_key(project_path: &str) -> String {
    fs::canonicalize(project_path)
        .ok()
        .and_then(|p| p.to_str().map(str::to_string))
        .unwrap_or_else(|| project_path.to_string())
}

fn is_local(config_path: &Path) -> bool {
    config_path.ends_with(".plenum/config.json")
}

fn key_of_local_config(config_path: &Path) -> Result<String> {
    config_path
        .parent()
        .and_then(Path::parent)
        .and_then(|root| root.canonicalize().ok())
        .and_then(|root| root.to_str().map(str::to_string))
        .ok_or_else(|| {
            PlenumError::config_error("Could not determine project path from config file location")
        })
}

/// Load a local or global config file. A missing file is an empty registry.
pub(super) fn load_registry(path: &Path) -> Result<ConnectionRegistry> {
    if !path.exists() {
        return Ok(ConnectionRegistry::default());
    }

    let contents = fs::read_to_string(path)
        .map_err(|e| PlenumError::config_error(format!("Could not read config file: {e}")))?;

    if is_local(path) {
        let project = serde_json::from_str::<ProjectConfig>(&contents).map_err(|e| {
            PlenumError::config_error(format!("Invalid local config file format: {e}"))
        })?;
        Ok(ConnectionRegistry { projects: [(key_of_local_config(path)?, project)].into() })
    } else {
        serde_json::from_str(&contents).map_err(|e| {
            PlenumError::config_error(format!("Invalid global config file format: {e}"))
        })
    }
}

fn render(path: &Path, registry: &ConnectionRegistry) -> Result<String> {
    let json = if is_local(path) {
        let key = key_of_local_config(path)?;
        let project = registry.projects.get(&key).ok_or_else(|| {
            PlenumError::config_error(format!(
                "No configuration found for project '{key}' in registry"
            ))
        })?;
        serde_json::to_string_pretty(project)
    } else {
        serde_json::to_string_pretty(registry)
    };
    json.map_err(|e| PlenumError::config_error(format!("Could not serialize config: {e}")))
}

/// Save a connection. A local save goes to the config of `project_path`, whatever the current directory.
pub fn save_connection_in_project(
    project_path: &str,
    name: Option<String>,
    connection: StoredConnection,
    location: ConfigLocation,
) -> Result<()> {
    let config_path = match location {
        ConfigLocation::Local => local_config_path_in(Path::new(project_path)),
        ConfigLocation::Global => global_config_path()?,
    };
    add_connection(&config_path, project_key(project_path), name, connection, LOCK_WAIT)
}

/// The first connection of a project becomes its default.
fn add_connection(
    config_path: &Path,
    project_key: String,
    name: Option<String>,
    connection: StoredConnection,
    lock_wait: Duration,
) -> Result<()> {
    if let Some(parent) = config_path.parent() {
        fs::create_dir_all(parent).map_err(|e| {
            PlenumError::config_error(format!("Could not create config directory: {e}"))
        })?;
    }
    let target = follow_symlink(config_path)?;

    let _lock = ConfigLock::acquire(&target, lock_wait)?;
    let mut registry = load_registry(config_path)?;

    let name = name.unwrap_or_else(|| "default".to_string());
    let project = registry.projects.entry(project_key).or_default();
    if project.connections.is_empty() {
        project.default = Some(name.clone());
    }
    project.connections.insert(name, connection);

    replace_file(&target, &render(config_path, &registry)?, !is_local(config_path))
        .map_err(|e| PlenumError::config_error(format!("Could not write config file: {e}")))
}

/// The real file behind a symlinked config, so that a save keeps the link.
fn follow_symlink(config_path: &Path) -> Result<PathBuf> {
    match config_path.canonicalize() {
        Ok(real) => Ok(real),
        Err(e) if e.kind() == ErrorKind::NotFound && !config_path.is_symlink() => {
            Ok(config_path.to_path_buf())
        }
        Err(e) => Err(PlenumError::config_error(format!(
            "Could not follow config file '{}': {e}",
            config_path.display()
        ))),
    }
}

fn with_suffix(path: &Path, suffix: &str) -> PathBuf {
    let mut name = path.as_os_str().to_owned();
    name.push(suffix);
    PathBuf::from(name)
}

/// Exclusive across processes until dropped. The OS releases it if the process dies.
#[derive(Debug)]
struct ConfigLock {
    path: PathBuf,
    _file: File,
}

impl ConfigLock {
    #[expect(clippy::disallowed_methods, reason = "opens the config's lock file")]
    fn acquire(target: &Path, wait: Duration) -> Result<Self> {
        let path = with_suffix(target, ".lock");
        let failed = |reason: String| {
            PlenumError::config_error(format!(
                "Could not lock config file with '{}': {reason}",
                path.display()
            ))
        };
        let deadline = Instant::now() + wait;
        loop {
            let file = OpenOptions::new()
                .create(true)
                .write(true)
                .truncate(false)
                .open(&path)
                .map_err(|e| failed(e.to_string()))?;
            match file.try_lock() {
                Ok(()) if platform::is_file_at(&file, &path) => {
                    return Ok(Self { path, _file: file });
                }
                Ok(()) | Err(TryLockError::WouldBlock) => {}
                Err(TryLockError::Error(e)) => return Err(failed(e.to_string())),
            }
            if Instant::now() >= deadline {
                return Err(failed(format!(
                    "another process still held it after {} ms",
                    wait.as_millis()
                )));
            }
            std::thread::sleep(LOCK_POLL);
        }
    }
}

impl Drop for ConfigLock {
    fn drop(&mut self) {
        platform::discard_lock_file(&self.path);
    }
}

/// Call only while holding the lock: every writer uses the same temporary name.
fn replace_file(target: &Path, contents: &str, private: bool) -> io::Result<()> {
    let temp = with_suffix(target, ".tmp");
    let _ = fs::remove_file(&temp);
    let written =
        write_temp(&temp, target, contents, private).and_then(|()| fs::rename(&temp, target));
    if written.is_err() {
        let _ = fs::remove_file(&temp);
    }
    written
}

/// Opening the old file for writing refuses the save if the user made that file read-only.
#[expect(clippy::disallowed_methods, reason = "the one place that writes a config file")]
fn write_temp(temp: &Path, target: &Path, contents: &str, private: bool) -> io::Result<()> {
    let replaced = match OpenOptions::new().write(true).open(target) {
        Ok(file) => Some(file.metadata()?),
        Err(e) if e.kind() == ErrorKind::NotFound => None,
        Err(e) => return Err(e),
    };

    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    if private || replaced.is_some() {
        platform::make_private(&mut options);
    }
    let mut file = options.open(temp)?;
    if let Some(replaced) = &replaced {
        platform::keep_owner(&file, replaced)?;
        file.set_permissions(replaced.permissions())?;
    }
    file.write_all(contents.as_bytes())?;
    file.sync_all()
}

#[cfg(unix)]
mod platform {
    use std::fs::{self, File, Metadata, OpenOptions};
    use std::io;
    use std::os::unix::fs::{fchown, MetadataExt, OpenOptionsExt};
    use std::path::Path;

    /// False once another process has discarded the lock file that `file` opened.
    pub fn is_file_at(file: &File, path: &Path) -> bool {
        match (file.metadata(), fs::metadata(path)) {
            (Ok(held), Ok(named)) => (held.dev(), held.ino()) == (named.dev(), named.ino()),
            _ => false,
        }
    }

    /// Keeps the lock file out of version control. A failure leaves an empty, reusable file.
    pub fn discard_lock_file(path: &Path) {
        let _ = fs::remove_file(path);
    }

    pub fn make_private(options: &mut OpenOptions) {
        options.mode(0o600);
    }

    /// Only root may keep a foreign owner. The group must survive, because the mode grants it access.
    pub fn keep_owner(file: &File, replaced: &Metadata) -> io::Result<()> {
        let created = file.metadata()?;
        if (created.uid(), created.gid()) == (replaced.uid(), replaced.gid()) {
            return Ok(());
        }
        fchown(file, Some(replaced.uid()), Some(replaced.gid()))
            .or_else(|_| fchown(file, None, Some(replaced.gid())))
    }
}

#[cfg(not(unix))]
use not_unix as platform;

/// The standard library cannot identify an open file here, so the lock file stays in place.
#[cfg(not(unix))]
mod not_unix {
    use std::fs::{File, Metadata, OpenOptions};
    use std::io;
    use std::path::Path;

    pub fn is_file_at(_file: &File, _path: &Path) -> bool {
        true
    }

    pub fn discard_lock_file(_path: &Path) {}

    pub fn make_private(_options: &mut OpenOptions) {}

    pub fn keep_owner(_file: &File, _replaced: &Metadata) -> io::Result<()> {
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::engine::{ConnectionConfig, DatabaseType};

    struct Scratch(PathBuf);

    impl Scratch {
        fn new(tag: &str) -> Self {
            let dir =
                std::env::temp_dir().join(format!("plenum-store-{tag}-{}", std::process::id()));
            let _ = fs::remove_dir_all(&dir);
            fs::create_dir_all(dir.join(".plenum")).unwrap();
            Self(dir.canonicalize().unwrap())
        }

        fn local(&self) -> PathBuf {
            local_config_path_in(&self.0)
        }

        fn save(&self, path: &Path, name: &str) -> Result<()> {
            self.save_waiting(path, name, LOCK_WAIT)
        }

        fn save_waiting(&self, path: &Path, name: &str, wait: Duration) -> Result<()> {
            let key = self.0.to_str().unwrap().to_string();
            add_connection(path, key, Some(name.to_string()), connection(), wait)
        }

        fn names(&self, path: &Path) -> Vec<String> {
            let mut registry = load_registry(path).unwrap();
            let project = registry.projects.remove(self.0.to_str().unwrap()).unwrap();
            project.connections.into_keys().collect()
        }
    }

    impl Drop for Scratch {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn connection() -> StoredConnection {
        StoredConnection {
            config: ConnectionConfig {
                engine: DatabaseType::Postgres,
                host: Some("db.example.com".to_string()),
                port: Some(5432),
                user: Some("agent".to_string()),
                password: None,
                database: Some("app".to_string()),
                file: None,
                tls: None,
                isolated: false,
            },
            password_env: None,
            password_command: None,
            keychain_entry: None,
        }
    }

    #[test]
    fn test_save_connection_in_project_local_writes_by_reference() {
        let scratch = Scratch::new("reference");
        save_connection_in_project(
            scratch.0.to_str().unwrap(),
            Some("prod".to_string()),
            StoredConnection { password_env: Some("DB_PASSWORD".to_string()), ..connection() },
            ConfigLocation::Local,
        )
        .unwrap();

        let written = fs::read_to_string(scratch.local()).unwrap();
        assert!(!written.contains("\"password\":"), "no plaintext password: {written}");

        let registry = load_registry(&scratch.local()).unwrap();
        let project = &registry.projects[scratch.0.to_str().unwrap()];
        assert_eq!(project.default.as_deref(), Some("prod"));
        assert_eq!(project.connections["prod"].password_env.as_deref(), Some("DB_PASSWORD"));
        assert!(project.connections["prod"].config.password.is_none());
    }

    #[test]
    fn only_the_first_connection_becomes_the_default() {
        let scratch = Scratch::new("default");
        scratch.save(&scratch.local(), "zulu").unwrap();
        scratch.save(&scratch.local(), "alpha").unwrap();
        let registry = load_registry(&scratch.local()).unwrap();
        let project = &registry.projects[scratch.0.to_str().unwrap()];
        assert_eq!(project.default.as_deref(), Some("zulu"));
    }

    #[test]
    fn saved_bytes_do_not_depend_on_the_save_order() {
        let scratch = Scratch::new("order");
        let names = ["mike", "zulu", "alpha", "yankee", "bravo", "charlie"];
        scratch.save(&scratch.local(), "first").unwrap();
        let start = fs::read(scratch.local()).unwrap();
        for name in names {
            scratch.save(&scratch.local(), name).unwrap();
        }
        let forward = fs::read_to_string(scratch.local()).unwrap();

        fs::write(scratch.local(), start).unwrap();
        for name in names.iter().rev() {
            scratch.save(&scratch.local(), name).unwrap();
        }
        assert_eq!(fs::read_to_string(scratch.local()).unwrap(), forward);
    }

    #[test]
    fn a_config_that_does_not_parse_is_reported_and_left_alone() {
        let scratch = Scratch::new("invalid");
        fs::write(scratch.local(), "{ not json").unwrap();
        let error = scratch.save(&scratch.local(), "new").unwrap_err();
        assert_eq!(error.error_code(), "CONFIG_ERROR");
        assert_eq!(fs::read_to_string(scratch.local()).unwrap(), "{ not json");
    }

    #[test]
    fn unknown_fields_and_the_old_readonly_flag_are_ignored() {
        let scratch = Scratch::new("unknown");
        let json = r#"{"future": 1, "connections": {"a": {"engine": "sqlite", "file": "a.db",
            "readonly": true, "future": true}}}"#;
        fs::write(scratch.local(), json).unwrap();
        assert_eq!(scratch.names(&scratch.local()), ["a"]);
    }

    #[test]
    fn a_held_lock_becomes_a_config_error_after_the_wait() {
        let scratch = Scratch::new("held");
        let held = ConfigLock::acquire(&scratch.local(), LOCK_WAIT).unwrap();
        let error =
            scratch.save_waiting(&scratch.local(), "new", Duration::from_millis(30)).unwrap_err();
        assert_eq!(error.error_code(), "CONFIG_ERROR");
        assert!(error.message().contains("another process still held it"), "{}", error.message());
        assert!(!scratch.local().exists());

        drop(held);
        scratch.save(&scratch.local(), "new").unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_lock_on_a_discarded_lock_file_does_not_count() {
        let scratch = Scratch::new("discarded");
        let path = with_suffix(&scratch.local(), ".lock");
        let stale = File::create(&path).unwrap();
        fs::remove_file(&path).unwrap();
        assert!(!platform::is_file_at(&stale, &path));
        let _lock = ConfigLock::acquire(&scratch.local(), LOCK_WAIT).unwrap();
        assert!(!platform::is_file_at(&stale, &path));
    }

    #[cfg(unix)]
    fn mode(path: &Path) -> u32 {
        use std::os::unix::fs::PermissionsExt;
        fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    #[cfg(unix)]
    fn set_mode(path: &Path, mode: u32) {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(path, fs::Permissions::from_mode(mode)).unwrap();
    }

    #[cfg(unix)]
    #[test]
    fn a_new_global_config_is_readable_only_by_its_owner() {
        let scratch = Scratch::new("private");
        let global = scratch.0.join("connections.json");
        scratch.save(&global, "a").unwrap();
        assert_eq!(mode(&global), 0o600);
        assert_eq!(scratch.names(&global), ["a"]);
    }

    #[cfg(unix)]
    #[test]
    fn a_save_keeps_the_permissions_of_the_existing_file() {
        let scratch = Scratch::new("mode");
        for (path, wanted) in [(scratch.local(), 0o640), (scratch.0.join("global.json"), 0o664)] {
            scratch.save(&path, "a").unwrap();
            set_mode(&path, wanted);
            scratch.save(&path, "b").unwrap();
            assert_eq!(mode(&path), wanted);
        }
    }

    #[cfg(unix)]
    #[test]
    fn a_save_through_a_symlink_updates_the_real_file_and_keeps_the_link() {
        let scratch = Scratch::new("symlink");
        let shared = scratch.0.join("dotfiles");
        fs::create_dir(&shared).unwrap();
        let real = shared.join("plenum.json");
        fs::write(&real, r#"{"connections": {}}"#).unwrap();
        std::os::unix::fs::symlink("../dotfiles/plenum.json", scratch.local()).unwrap();

        scratch.save(&scratch.local(), "a").unwrap();

        assert!(scratch.local().is_symlink());
        assert!(!real.is_symlink());
        assert_eq!(scratch.names(&scratch.local()), ["a"]);
        assert_eq!(fs::read_dir(&shared).unwrap().count(), 1);
    }

    #[cfg(unix)]
    #[test]
    fn a_dangling_symlink_is_an_error_and_is_not_replaced() {
        let scratch = Scratch::new("dangling");
        std::os::unix::fs::symlink("nowhere.json", scratch.local()).unwrap();
        let error = scratch.save(&scratch.local(), "a").unwrap_err();
        assert_eq!(error.error_code(), "CONFIG_ERROR");
        assert!(scratch.local().is_symlink());
    }

    /// Root may use any group, everyone else only the groups they are in.
    #[cfg(unix)]
    #[test]
    fn a_save_keeps_the_group_of_the_config() {
        use std::os::unix::fs::{chown, MetadataExt};
        let scratch = Scratch::new("group");
        scratch.save(&scratch.local(), "first").unwrap();
        let created = fs::metadata(scratch.local()).unwrap();
        let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
        let mine = status.lines().find_map(|line| line.strip_prefix("Groups:")).unwrap_or("");
        let mine = mine.split_whitespace().filter_map(|gid| gid.parse().ok());
        let other = if created.uid() == 0 {
            Some(4321)
        } else {
            mine.into_iter().find(|gid| *gid != created.gid())
        };
        let Some(other) = other else { return };
        chown(scratch.local(), None, Some(other)).unwrap();
        scratch.save(&scratch.local(), "second").unwrap();
        assert_eq!(fs::metadata(scratch.local()).unwrap().gid(), other);
    }

    /// Root may write to any file, so this proves something only for other users.
    #[cfg(unix)]
    #[test]
    fn a_config_made_read_only_is_not_replaced() {
        use std::os::unix::fs::{MetadataExt, PermissionsExt};
        let scratch = Scratch::new("read-only");
        scratch.save(&scratch.local(), "first").unwrap();
        if fs::metadata(scratch.local()).unwrap().uid() == 0 {
            return;
        }
        fs::set_permissions(scratch.local(), fs::Permissions::from_mode(0o444)).unwrap();
        assert!(scratch.save(&scratch.local(), "second").is_err());
        assert_eq!(scratch.names(&scratch.local()), ["first"]);
    }
}
