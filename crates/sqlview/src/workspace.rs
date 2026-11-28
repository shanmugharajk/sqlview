//! A workspace: a folder of `.sql` files, listed in the sidebar.

use std::path::{Path, PathBuf};

/// How many files a workspace lists, and how deep it looks: a folder picked
/// by mistake (a home folder) must never stall anything.
const MOST_FILES: usize = 1_000;
const DEEPEST: usize = 4;

/// The `.sql` files in `folder` and its subfolders, by path. Hidden folders
/// and the build folders tools leave around are skipped.
pub fn sql_files(folder: &Path) -> Vec<PathBuf> {
    let mut found = Vec::new();
    collect(folder, 0, &mut found);
    found.sort();
    found
}

fn collect(folder: &Path, depth: usize, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        if found.len() >= MOST_FILES {
            return;
        }
        let path = entry.path();
        let name = entry.file_name();
        let name = name.to_string_lossy();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            let skipped =
                name.starts_with('.') || matches!(name.as_ref(), "node_modules" | "target");
            if !skipped && depth < DEEPEST {
                collect(&path, depth + 1, found);
            }
        } else if path.extension().is_some_and(|extension| extension == "sql") {
            found.push(path);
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
            ".git/x.sql",
            "target/y.sql",
        ] {
            let path = root.join(path);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, "").unwrap();
        }
        let listed: Vec<PathBuf> = sql_files(root)
            .into_iter()
            .map(|path| path.strip_prefix(root).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            listed,
            [PathBuf::from("b.sql"), PathBuf::from("reports/a.sql")]
        );
    }
}
