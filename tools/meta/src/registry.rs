use crate::archive::Archive;
use crate::fs;
use anyhow::{Context, Result, ensure};
use base64::{Engine, engine::general_purpose::STANDARD};
use rustix::fs::{CWD, RenameFlags, renameat_with};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::io::ErrorKind;
use std::path::{Component, Path, PathBuf};
use tempfile::TempDir;
use walkdir::WalkDir;

#[derive(Serialize)]
struct Source<'a> {
    url: &'a str,
    integrity: &'a str,

    #[serde(skip_serializing_if = "Option::is_none")]
    strip_prefix: Option<&'a str>,

    overlay: &'a BTreeMap<String, String>,
}

#[derive(Deserialize)]
struct Previous {
    overlay: BTreeMap<String, String>,
}

fn integrity(contents: &[u8]) -> String {
    format!("sha256-{}", STANDARD.encode(Sha256::digest(contents)))
}

pub struct Registry {
    staging: TempDir,
    root: PathBuf,
    overlay: BTreeMap<String, String>,
}

impl Registry {
    pub fn new(root: PathBuf) -> Result<Self> {
        let parent = root.parent().context("Missing release parent")?;
        std::fs::create_dir_all(parent)?;
        let staging = tempfile::tempdir_in(parent)?;
        std::fs::create_dir(staging.path().join("release"))?;

        Ok(Self {
            staging,
            root,
            overlay: BTreeMap::new(),
        })
    }

    fn staged(&self) -> PathBuf {
        self.staging.path().join("release")
    }

    pub fn module(&self, contents: &str) -> Result<()> {
        fs::write(&self.staged().join("MODULE.bazel"), contents)
    }

    pub fn overlay(&mut self, path: &str, contents: &str) -> Result<()> {
        ensure!(
            !path.is_empty()
                && Path::new(path)
                    .components()
                    .all(|part| matches!(part, Component::Normal(_))),
            "Invalid overlay path: {path}"
        );

        let file = self.staged().join("overlay").join(path);
        ensure!(!file.try_exists()?, "Duplicate overlay path: {path}");
        fs::write(&file, contents)?;
        self.overlay
            .insert(path.to_owned(), integrity(contents.as_bytes()));

        Ok(())
    }

    pub fn finish(self, archive: &Archive) -> Result<()> {
        let source = Source {
            url: &archive.url,
            integrity: &archive.integrity,
            strip_prefix: archive.strip_prefix.as_deref(),
            overlay: &self.overlay,
        };

        let contents = serde_json::to_string_pretty(&source)? + "\n";

        fs::write(&self.staged().join("source.json"), &contents)?;
        self.publish()
    }

    fn publish(self) -> Result<()> {
        let staged = self.staged();
        let flags = match self.root.symlink_metadata() {
            Ok(metadata) => {
                ensure!(
                    metadata.is_dir(),
                    "Invalid release: {}",
                    self.root.display()
                );
                self.preserve_files(&staged)?;
                std::fs::set_permissions(&staged, metadata.permissions())?;
                RenameFlags::EXCHANGE
            }
            Err(err) if err.kind() == ErrorKind::NotFound => RenameFlags::NOREPLACE,
            Err(err) => return Err(err.into()),
        };

        // On exchange the old release moves into staging for TempDir to clean up.
        renameat_with(CWD, &staged, CWD, &self.root, flags)
            .with_context(|| format!("Failed to publish {}", self.root.display()))
    }

    fn preserve_files(&self, staged: &Path) -> Result<()> {
        let manifest = self.root.join("source.json");
        ensure!(!manifest.is_symlink(), "Refusing symlinked source.json");
        let previous = match std::fs::read(&manifest) {
            Ok(bytes) => {
                serde_json::from_slice::<Previous>(&bytes)
                    .with_context(|| format!("Invalid {}", manifest.display()))?
                    .overlay
            }
            Err(err) if err.kind() == ErrorKind::NotFound => BTreeMap::new(),
            Err(err) => return Err(err.into()),
        };

        for entry in WalkDir::new(&self.root).min_depth(1) {
            let entry = entry?;
            let relative = entry.path().strip_prefix(&self.root)?;
            let dest = staged.join(relative);
            if entry.file_type().is_dir() {
                if !relative.starts_with("overlay") {
                    std::fs::create_dir_all(&dest)?;
                }
                continue;
            }
            ensure!(
                entry.file_type().is_file(),
                "Unsupported release entry: {}",
                relative.display()
            );

            if let Ok(path) = relative.strip_prefix("overlay")
                && let Some(key) = path.to_str()
                && let Some(hash) = previous.get(key)
            {
                if !self.overlay.contains_key(key) {
                    ensure!(
                        integrity(&std::fs::read(entry.path())?) == *hash,
                        "Refusing to remove modified overlay file: {key}"
                    );
                }
                continue;
            }

            if dest.try_exists()? {
                ensure!(
                    relative == Path::new("MODULE.bazel") || relative == Path::new("source.json"),
                    "Would overwrite unmanaged file: {}",
                    relative.display()
                );
                continue;
            }

            // No further writes to staged files after linking existing content.
            std::fs::create_dir_all(dest.parent().context("Missing file parent")?)?;
            std::fs::hard_link(entry.path(), &dest)?;
        }
        Ok(())
    }
}
