use anyhow::{Result, ensure};
use serde::Deserialize;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Configure {
    pub src: PathBuf,
    pub out: String,
    #[serde(default)]
    pub defines: BTreeSet<String>,
}

pub fn variables(template: &str) -> BTreeSet<&str> {
    template
        .lines()
        .filter_map(|line| {
            let mut tokens = line.split_whitespace();

            match tokens.next()? {
                "#cmakedefine" | "#cmakedefine01" => tokens.next(),
                _ => None,
            }
        })
        .collect()
}

pub fn undefines(source: &Path, config: &Configure) -> Result<Vec<String>> {
    let template = fs::read_to_string(source.join(&config.src))?;
    let variables = variables(&template);

    for define in &config.defines {
        ensure!(
            variables.contains(define.as_str()),
            "Unknown configuration variable {define} in {}",
            config.src.display()
        );
    }

    Ok(variables
        .into_iter()
        .filter(|name| !config.defines.contains(*name))
        .map(str::to_owned)
        .collect())
}
