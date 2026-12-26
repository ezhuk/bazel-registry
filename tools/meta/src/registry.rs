use crate::archive::Archive;
use crate::fs;
use anyhow::Result;
use base64::{Engine, engine::general_purpose::STANDARD};
use serde::Serialize;
use sha2::{Digest, Sha256};
use std::collections::BTreeMap;
use std::path::PathBuf;

#[derive(Serialize)]
struct Source<'a> {
    url: &'a str,
    integrity: &'a str,

    #[serde(skip_serializing_if = "Option::is_none")]
    strip_prefix: Option<&'a str>,

    overlay: &'a BTreeMap<String, String>,
}

pub struct Registry {
    root: PathBuf,
    overlay: BTreeMap<String, String>,
}

impl Registry {
    pub fn new(root: PathBuf) -> Self {
        Self {
            root,
            overlay: BTreeMap::new(),
        }
    }

    pub fn module(&self, contents: &str) -> Result<()> {
        fs::write(&self.root.join("MODULE.bazel"), contents)
    }

    pub fn overlay(&mut self, path: &str, contents: &str) -> Result<()> {
        let file = self.root.join("overlay").join(path);

        fs::write(&file, contents)?;

        let hash = Sha256::digest(contents.as_bytes());
        let integrity = format!("sha256-{}", STANDARD.encode(hash));

        self.overlay.insert(path.to_owned(), integrity);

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

        fs::write(&self.root.join("source.json"), &contents)
    }
}
