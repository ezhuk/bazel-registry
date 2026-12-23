use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use walkdir::WalkDir;

pub fn find_files(
    root: &Path,
    exclude: &BTreeSet<PathBuf>,
    predicate: impl Fn(&Path) -> bool,
) -> Result<Vec<PathBuf>> {
    let mut files = Vec::new();

    let entries = WalkDir::new(root)
        .min_depth(1)
        .into_iter()
        .filter_entry(|entry| {
            !entry.file_type().is_dir()
                || !entry
                    .path()
                    .strip_prefix(root)
                    .is_ok_and(|path| exclude.contains(path))
        });

    for entry in entries {
        let entry = entry?;

        if entry.file_type().is_file() && predicate(entry.path()) {
            files.push(entry.into_path());
        }
    }

    files.sort_unstable();

    Ok(files)
}

pub fn write(path: &Path, contents: &str) -> Result<()> {
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent)
            .with_context(|| format!("Failed to create {}", parent.display()))?;
    }

    std::fs::write(path, contents).with_context(|| format!("Failed to write {}", path.display()))
}
