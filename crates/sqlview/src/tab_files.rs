//! Reading and writing the `.sql` files tabs are saved to, without ever
//! losing someone's work: a file changed by another program since sqlview
//! last read it is never written over, a symlink is written through to the
//! file it points at, and the file keeps its permissions.

use std::fs::{self, File};
use std::io::Write;
use std::path::{Path, PathBuf};

/// A fingerprint of a text, the same in every build and every run, so it can
/// be saved with the tab and compared after a restart. (FNV-1a, 64 bits.)
pub fn fingerprint(text: &str) -> u64 {
    let mut hash: u64 = 0xcbf2_9ce4_8422_2325;
    for byte in text.bytes() {
        hash ^= u64::from(byte);
        hash = hash.wrapping_mul(0x0000_0100_0000_01b3);
    }
    hash
}

/// The one name a file goes by: symlinks resolved, relative parts gone. A
/// file that doesn't exist yet keeps the path it was given.
pub fn canonical(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Whether `path` names a `.sql` file, in any case.
pub fn is_sql_file(path: &Path) -> bool {
    path.extension()
        .is_some_and(|extension| extension.eq_ignore_ascii_case("sql"))
}

/// A file's text.
pub fn read(path: &Path) -> Result<String, String> {
    fs::read_to_string(path).map_err(|error| match error.kind() {
        std::io::ErrorKind::InvalidData => {
            format!("{} isn't UTF-8 text, so it can't be opened.", display(path))
        }
        _ => format!("Couldn't read {}: {error}", display(path)),
    })
}

/// Writes `text` to the file at `path`. `last_seen` is the fingerprint of
/// what sqlview last read from or wrote to it; if the file now holds
/// something else, another program changed it and nothing is written. The
/// write is whole or not at all, and the file keeps its permissions.
pub fn write(path: &Path, text: &str, last_seen: Option<u64>) -> Result<(), String> {
    let path = canonical(path);
    if let Ok(metadata) = fs::metadata(&path) {
        if metadata.permissions().readonly() {
            return Err(format!(
                "{} is read-only, so it wasn't saved.",
                display(&path)
            ));
        }
        if let Some(last_seen) = last_seen {
            let now = fs::read_to_string(&path)
                .map(|text| fingerprint(&text))
                .ok();
            if now != Some(last_seen) {
                return Err(format!(
                    "{} changed on disk since sqlview read it, so it wasn't saved. \
                     Save As to keep both.",
                    display(&path)
                ));
            }
        }
    }
    let temporary = path.with_file_name(format!(
        ".{}.sqlview-saving",
        path.file_name().unwrap_or_default().to_string_lossy()
    ));
    let written =
        write_beside(&path, &temporary, text).and_then(|()| fs::rename(&temporary, &path));
    written.map_err(|error| {
        let _ = fs::remove_file(&temporary);
        format!("Couldn't save {}: {error}", display(&path))
    })
}

/// Writes the new text to a temporary file beside the real one, with the
/// real one's permissions, flushed to disk.
fn write_beside(path: &Path, temporary: &Path, text: &str) -> std::io::Result<()> {
    let mut file = File::create(temporary)?;
    file.write_all(text.as_bytes())?;
    if let Ok(metadata) = fs::metadata(path) {
        fs::set_permissions(temporary, metadata.permissions())?;
    }
    file.sync_all()
}

fn display(path: &Path) -> String {
    path.file_name()
        .map(|name| name.to_string_lossy().into_owned())
        .unwrap_or_else(|| path.display().to_string())
}

#[cfg(test)]
mod tests {
    use std::os::unix::fs::PermissionsExt;

    use super::*;

    #[test]
    fn never_writes_over_a_file_changed_elsewhere() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("report.sql");
        fs::write(&path, "SELECT 1;").unwrap();
        let seen = fingerprint("SELECT 1;");
        fs::write(&path, "SELECT 2; -- from git").unwrap();
        let error = write(&path, "SELECT 3;", Some(seen)).unwrap_err();
        assert!(error.contains("changed on disk"), "{error}");
        assert_eq!(fs::read_to_string(&path).unwrap(), "SELECT 2; -- from git");
        write(
            &path,
            "SELECT 3;",
            Some(fingerprint("SELECT 2; -- from git")),
        )
        .unwrap();
        assert_eq!(fs::read_to_string(&path).unwrap(), "SELECT 3;");
    }

    #[test]
    fn writes_through_a_symlink_and_keeps_permissions() {
        let folder = tempfile::tempdir().unwrap();
        let real = folder.path().join("real.sql");
        let link = folder.path().join("link.sql");
        fs::write(&real, "old").unwrap();
        fs::set_permissions(&real, fs::Permissions::from_mode(0o640)).unwrap();
        std::os::unix::fs::symlink(&real, &link).unwrap();
        write(&link, "new", Some(fingerprint("old"))).unwrap();
        assert_eq!(fs::read_to_string(&real).unwrap(), "new");
        assert!(
            fs::symlink_metadata(&link)
                .unwrap()
                .file_type()
                .is_symlink()
        );
        assert_eq!(
            fs::metadata(&real).unwrap().permissions().mode() & 0o777,
            0o640
        );
    }

    #[test]
    fn refuses_a_read_only_file() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("locked.sql");
        fs::write(&path, "keep").unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o400)).unwrap();
        assert!(
            write(&path, "lost", None)
                .unwrap_err()
                .contains("read-only")
        );
        assert_eq!(fs::read_to_string(&path).unwrap(), "keep");
    }

    #[test]
    fn fingerprints_are_stable() {
        assert_eq!(fingerprint(""), 0xcbf2_9ce4_8422_2325);
        assert_ne!(fingerprint("a"), fingerprint("b"));
    }
}
