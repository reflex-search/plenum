//! Whether this process could write to the file of an embedded database.

use std::collections::BTreeSet;
use std::fs::{metadata, OpenOptions};
use std::io::{Error, ErrorKind, Result};

use crate::engine::{Right, WriteAccess};

/// `:memory:` holds nothing to protect. Call this only while no connection to `path` is open:
/// closing the file would release the locks `SQLite` holds on it.
pub(super) fn write_access(path: &str) -> WriteAccess {
    let right = match path {
        ":memory:" => None,
        _ => match opens_for_writing(path) {
            Ok(true) => Some(Right::Object("file is writable".to_string())),
            Ok(false) => None,
            Err(e) => Some(Right::Unclear(format!("could not check the file: {e}"))),
        },
    };
    WriteAccess::from_rights(BTreeSet::from_iter(right))
}

/// Asks the operating system by opening the file, which neither changes nor creates anything.
#[expect(clippy::disallowed_methods, reason = "opens for writing to learn whether it may")]
fn opens_for_writing(path: &str) -> Result<bool> {
    if !metadata(path)?.is_file() {
        return Err(Error::other("not a regular file"));
    }
    match OpenOptions::new().write(true).open(path) {
        Ok(_) => Ok(true),
        Err(e)
            if matches!(e.kind(), ErrorKind::PermissionDenied | ErrorKind::ReadOnlyFilesystem) =>
        {
            Ok(false)
        }
        Err(e) => Err(e),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_writable_file_is_reported_and_left_alone() {
        let path = std::env::temp_dir().join(format!("plenum_writable_{}", std::process::id()));
        std::fs::write(&path, "content").unwrap();
        let modified = metadata(&path).unwrap().modified().unwrap();

        let access = write_access(path.to_str().unwrap());

        assert_eq!(access.can_write, Some(true));
        assert_eq!(access.reasons, ["file is writable"]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "content");
        assert_eq!(metadata(&path).unwrap().modified().unwrap(), modified);
        std::fs::remove_file(path).unwrap();
    }

    /// The kernel refuses to open this file for writing, even for root.
    #[cfg(target_os = "linux")]
    #[test]
    fn a_file_the_system_protects_is_not_writable() {
        let access = write_access("/sys/kernel/uevent_seqnum");
        assert_eq!((access.can_write, access.reasons), (Some(false), vec![]));
    }

    #[test]
    fn what_cannot_be_checked_is_unknown_and_not_created() {
        let missing = std::env::temp_dir().join(format!("plenum_missing_{}", std::process::id()));
        for path in [missing.as_path(), &std::env::temp_dir()] {
            let access = write_access(path.to_str().unwrap());
            assert_eq!(access.can_write, None, "{path:?}");
            assert!(access.reasons[0].starts_with("could not check the file: "), "{access:?}");
        }
        assert!(!missing.exists());
    }

    #[test]
    fn a_memory_database_has_nothing_to_write_to() {
        let access = write_access(":memory:");
        assert_eq!((access.can_write, access.reasons), (Some(false), vec![]));
    }
}
