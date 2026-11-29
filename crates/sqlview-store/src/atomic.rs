//! Writing a file so a crash never leaves it half-written.

use std::fs::{self, File};
use std::io::{self, Write};
use std::path::Path;
use std::sync::atomic::{AtomicU64, Ordering};

/// Writes `contents` to `path` so that `path` always holds either the old
/// contents or the new, whole: written to a temporary file beside it,
/// flushed to disk, then renamed over it. Each write has a temporary file of
/// its own, so two writes of one path never mix.
pub fn write_atomically(path: &Path, contents: &[u8]) -> io::Result<()> {
    static WRITES: AtomicU64 = AtomicU64::new(0);
    let mut temporary_name = std::ffi::OsString::from(".");
    temporary_name.push(path.file_name().unwrap_or_default());
    temporary_name.push(format!(
        ".{}.{}.tmp",
        std::process::id(),
        WRITES.fetch_add(1, Ordering::Relaxed)
    ));
    let temporary = path.with_file_name(temporary_name);
    let written = write_and_flush(&temporary, contents).and_then(|()| fs::rename(&temporary, path));
    if written.is_err() {
        let _ = fs::remove_file(&temporary);
    }
    written
}

fn write_and_flush(path: &Path, contents: &[u8]) -> io::Result<()> {
    let mut file = File::create(path)?;
    file.write_all(contents)?;
    file.sync_all()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replaces_the_file_and_leaves_nothing_behind() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("notes.txt");
        write_atomically(&path, b"first").unwrap();
        write_atomically(&path, b"second").unwrap();
        assert_eq!(fs::read(&path).unwrap(), b"second");
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }

    #[test]
    fn writes_of_one_file_from_two_threads_never_mix() {
        let folder = tempfile::tempdir().unwrap();
        let path = folder.path().join("notes.txt");
        let (short, long) = (vec![b'a'; 10], vec![b'b'; 100_000]);
        std::thread::scope(|scope| {
            for contents in [&short, &long] {
                let path = &path;
                scope.spawn(move || {
                    for _ in 0..50 {
                        write_atomically(path, contents).unwrap();
                    }
                });
            }
        });
        let read = fs::read(&path).unwrap();
        assert!(
            read == short || read == long,
            "the file is one whole version"
        );
        assert_eq!(fs::read_dir(folder.path()).unwrap().count(), 1);
    }
}
