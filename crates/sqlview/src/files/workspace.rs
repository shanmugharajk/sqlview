//! A workspace: a folder of `.sql` files, listed in the sidebar.

use std::path::{Path, PathBuf};

use crate::files::tab_files::is_sql_file;

/// How many files a workspace lists, and how many folders it looks in: a
/// folder picked by mistake (a home folder) must never stall anything.
const MOST_FILES: usize = 1_000;
const MOST_FOLDERS: usize = 2_000;
const DEEPEST: usize = 4;

/// The `.sql` files found in a workspace.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct Files {
    /// Sorted by path.
    pub paths: Vec<PathBuf>,
    /// Whether the search stopped early, so some files aren't listed.
    pub cut_short: bool,
}

/// The `.sql` files in `folder` and its subfolders. Hidden folders and the
/// build folders tools leave around are skipped.
pub fn sql_files(folder: &Path) -> Files {
    let mut search = Search::default();
    search.look_in(folder, 0);
    search.files.paths.sort();
    search.files
}

#[derive(Default)]
struct Search {
    files: Files,
    folders_seen: usize,
}

impl Search {
    fn look_in(&mut self, folder: &Path, depth: usize) {
        self.folders_seen += 1;
        if self.folders_seen > MOST_FOLDERS {
            self.files.cut_short = true;
            return;
        }
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            if self.files.paths.len() >= MOST_FILES {
                self.files.cut_short = true;
                return;
            }
            let path = entry.path();
            let Ok(kind) = entry.file_type() else {
                continue;
            };
            if kind.is_dir() {
                let name = entry.file_name();
                let name = name.to_string_lossy();
                let skipped =
                    name.starts_with('.') || matches!(name.as_ref(), "node_modules" | "target");
                if !skipped && depth < DEEPEST {
                    self.look_in(&path, depth + 1);
                }
            } else if is_sql_file(&path) {
                self.files.paths.push(path);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lists_sql_files_but_not_hidden_or_build_folders() {
        let folder = tempfile::tempdir().unwrap();
        let root = folder.path();
        for path in [
            "b.sql",
            "notes.txt",
            "reports/a.sql",
            "reports/C.SQL",
            ".git/x.sql",
            "target/y.sql",
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let files = sql_files(root);
        let listed: Vec<PathBuf> = files
            .paths
            .into_iter()
            .map(|path| path.strip_prefix(root).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            listed,
            [
                PathBuf::from("b.sql"),
                PathBuf::from("reports/C.SQL"),
                PathBuf::from("reports/a.sql")
            ]
        );
        assert!(!files.cut_short);
    }
}
