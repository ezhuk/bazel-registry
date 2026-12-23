use anyhow::{Context, Result};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    pub source: Source,
    pub license: License,

    #[serde(default)]
    pub dependencies: BTreeMap<String, Dependency>,

    #[serde(default)]
    pub defines: BTreeSet<String>,

    #[serde(default)]
    pub exclude: BTreeSet<PathBuf>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Source {
    pub url: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct License {
    pub kinds: Vec<String>,
    pub text: PathBuf,
}

#[derive(Debug, Deserialize)]
#[serde(untagged, deny_unknown_fields)]
pub enum Dependency {
    Version(String),
    Detailed {
        version: String,
        targets: BTreeMap<String, String>,
    },
}

impl Config {
    pub fn load(module: &str, path: Option<&Path>) -> Result<Self> {
        let default = PathBuf::from(format!("config/{module}.json"));
        let path = path.unwrap_or(&default);

        let contents = fs::read_to_string(path)
            .with_context(|| format!("Failed to read {}", path.display()))?;

        serde_json::from_str(&contents)
            .with_context(|| format!("Failed to parse {}", path.display()))
    }
}

impl Source {
    pub fn url(&self, release: &str) -> String {
        self.url.replace("{release}", release)
    }
}

impl Dependency {
    pub fn version(&self) -> &str {
        match self {
            Self::Version(version) => version,
            Self::Detailed { version, .. } => version,
        }
    }

    pub fn target(&self, name: &str) -> Option<&str> {
        match self {
            Self::Version(_) => None,
            Self::Detailed { targets, .. } => targets.get(name).map(String::as_str),
        }
    }
}
