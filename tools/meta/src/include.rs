use crate::overlay::Index;
use crate::target::Target;
use anyhow::{Context, Result};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Component, Path};

pub fn includes(contents: &str) -> impl Iterator<Item = &str> {
    contents.lines().filter_map(|line| {
        let value = line
            .trim_start()
            .strip_prefix('#')?
            .trim_start()
            .strip_prefix("include")?
            .trim_start();

        if let Some(value) = value.strip_prefix('<') {
            return value.split_once('>').map(|(header, _)| header);
        }

        value
            .strip_prefix('"')?
            .split_once('"')
            .map(|(header, _)| header)
    })
}

pub fn dependencies(
    directory: &Path,
    target: &Target,
    headers: &[String],
    index: &Index,
) -> Result<BTreeSet<String>> {
    let mut dependencies = BTreeSet::new();

    let files = target.srcs.iter().chain(&target.headers).chain(headers);

    for file in files {
        if file.starts_with([':', '/', '@']) {
            continue;
        }

        let path = directory.join(file);

        let contents = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;

        for header in includes(&contents) {
            let Some(labels) = index.headers.get(header) else {
                continue;
            };

            anyhow::ensure!(
                labels.len() == 1,
                "Ambiguous header {header} in {}: {labels:?}",
                path.display()
            );

            dependencies.extend(labels.iter().cloned());
        }
    }

    Ok(dependencies)
}

pub fn test_headers(source: &Path, directory: &Path, target: &Target) -> Result<Vec<String>> {
    let mut headers = BTreeSet::new();

    for file in &target.srcs {
        let path = source.join(directory).join(file);

        let contents = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;

        for header in includes(&contents) {
            let path = Path::new(header);

            if !path
                .components()
                .all(|component| matches!(component, Component::Normal(_)))
            {
                continue;
            }

            let Ok(relative) = path.strip_prefix(directory) else {
                continue;
            };

            if !relative
                .components()
                .any(|component| matches!(component.as_os_str().to_str(), Some("test" | "tests")))
            {
                continue;
            }

            if source.join(path).is_file() {
                headers.insert(
                    relative
                        .to_str()
                        .context("Invalid test header path")?
                        .to_owned(),
                );
            }
        }
    }

    Ok(headers.into_iter().collect())
}

pub fn resource_dirs(contents: &str) -> impl Iterator<Item = (&str, &str)> {
    let lines = contents.lines().map(str::trim);

    lines
        .clone()
        .zip(lines.skip(1))
        .filter_map(|(guard, line)| {
            let name = guard
                .strip_prefix("#if !defined(")
                .and_then(|value| value.strip_suffix(')'))
                .or_else(|| guard.strip_prefix("#ifndef "))?
                .trim();

            if !name.ends_with("_DIR")
                || !name
                    .bytes()
                    .all(|ch| ch.is_ascii_alphanumeric() || ch == b'_')
            {
                return None;
            }

            let mut definition = line.split_whitespace();

            if definition.next()? != "#define" || definition.next()? != name {
                return None;
            }

            let path = definition.next()?.strip_prefix('"')?.strip_suffix('"')?;

            Some((name, path))
        })
}

pub fn resources(directory: &Path, target: &mut Target, index: &Index) -> Result<()> {
    for file in target.srcs.iter().chain(&target.headers) {
        if file.starts_with([':', '/', '@']) {
            continue;
        }

        let path = directory.join(file);

        let contents = fs::read_to_string(&path)
            .with_context(|| format!("Failed to read {}", path.display()))?;

        for (name, resource) in resource_dirs(&contents) {
            let Some(labels) = index.filegroups.get(resource) else {
                continue;
            };

            anyhow::ensure!(
                labels.len() == 1,
                "Ambiguous resource directory {resource} in {}: {labels:?}",
                path.display()
            );

            let label = labels.first().unwrap();

            if let Some(existing) = target.resource_dirs.get(name) {
                anyhow::ensure!(
                    existing == label,
                    "Conflicting resource directory for {name}"
                );

                continue;
            }

            target.resource_dirs.insert(name.to_owned(), label.clone());

            if !target.data.contains(label) {
                target.data.push(label.clone());
            }
        }
    }

    Ok(())
}
