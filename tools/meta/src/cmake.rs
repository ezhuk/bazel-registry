use crate::config::Config;
use crate::fs::find_files;
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub struct Header {
    pub template: PathBuf,
    pub output: PathBuf,
    pub defines: BTreeSet<String>,
    pub undefines: BTreeSet<String>,
}

pub fn discover(source: &Path, config: &Config) -> Result<Vec<Header>> {
    let files = find_files(source, &config.exclude, |path| {
        path.file_name()
            .is_some_and(|name| name == "CMakeLists.txt")
    })?;

    let mut headers = Vec::new();
    let mut known = BTreeSet::new();

    for file in files {
        let directory = file
            .strip_prefix(source)?
            .parent()
            .context("Invalid CMakeLists.txt path")?;

        let contents = fs::read_to_string(&file)
            .with_context(|| format!("Failed to read {}", file.display()))?;

        for (template, output) in configure_files(&contents) {
            let Some(output) = resolve(output, directory) else {
                eprintln!("Unsupported CMake output: {output}");
                continue;
            };

            if !matches!(
                output.extension().and_then(|ext| ext.to_str()),
                Some("h" | "hh" | "hpp" | "hxx")
            ) {
                continue;
            }

            let Some(template) = resolve(template, directory) else {
                eprintln!("Unsupported CMake template: {template}");
                continue;
            };

            let path = source.join(&template);

            let contents = fs::read_to_string(&path)
                .with_context(|| format!("Failed to read {}", path.display()))?;

            let variables = variables(&contents);

            if variables.is_empty() {
                continue;
            }

            known.extend(variables.iter().cloned());

            let (defines, undefines) = variables
                .into_iter()
                .partition(|name| config.defines.contains(name));

            headers.push(Header {
                template,
                output,
                defines,
                undefines,
            });
        }
    }

    for name in config.defines.difference(&known) {
        eprintln!("Unknown configuration define: {name}");
    }

    Ok(headers)
}

fn configure_files(contents: &str) -> impl Iterator<Item = (&str, &str)> {
    contents.split("configure_file").skip(1).filter_map(|call| {
        let call = call.trim_start().strip_prefix('(')?;
        let (args, _) = call.split_once(')')?;

        let mut args = args.split_whitespace();

        let template = args.next()?.trim_matches('"');
        let output = args.next()?.trim_matches('"');

        Some((template, output))
    })
}

fn resolve(value: &str, directory: &Path) -> Option<PathBuf> {
    let path = if let Some(path) = value
        .strip_prefix("${CMAKE_CURRENT_SOURCE_DIR}/")
        .or_else(|| value.strip_prefix("${CMAKE_CURRENT_BINARY_DIR}/"))
    {
        directory.join(path)
    } else if let Some(path) = value
        .strip_prefix("${CMAKE_SOURCE_DIR}/")
        .or_else(|| value.strip_prefix("${CMAKE_BINARY_DIR}/"))
    {
        PathBuf::from(path)
    } else {
        directory.join(value)
    };

    if path.to_str()?.contains('$')
        || path
            .components()
            .any(|component| !matches!(component, Component::Normal(_) | Component::CurDir))
    {
        return None;
    }

    Some(path)
}

fn variables(template: &str) -> BTreeSet<String> {
    template
        .lines()
        .filter_map(|line| {
            let mut tokens = line.split_whitespace();

            match tokens.next()? {
                "#cmakedefine" | "#cmakedefine01" => Some(tokens.next()?.to_owned()),
                _ => None,
            }
        })
        .collect()
}
