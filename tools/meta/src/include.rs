use crate::config::Config;
use crate::generate::{self, Generators};
use crate::overlay;
use crate::overlay::{Index, Labels};
use crate::target::{Packages, Rule, Target};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

fn external_header(
    header: &str,
    config: &Config,
    registry: &Path,
    indexes: &mut BTreeMap<String, Option<Index>>,
) -> Result<Option<String>> {
    if let Some(label) = config.dependencies.iter().find_map(|(module, dependency)| {
        dependency
            .target(header)
            .map(|target| crate::translate::bazel_label(module, target))
    }) {
        return Ok(Some(label));
    }

    let Some((module, _)) = header.split_once('/') else {
        return Ok(None);
    };

    let Some(dependency) = config.dependencies.get(module) else {
        return Ok(None);
    };

    if !indexes.contains_key(module) {
        let path = registry
            .join(module)
            .join(dependency.version())
            .join("overlay");

        let index = if path.is_dir() {
            Some(overlay::index(&path, module)?)
        } else {
            None
        };

        indexes.insert(module.to_owned(), index);
    }

    if let Some(index) = &indexes[module]
        && let Some(labels) = index.headers.get(header)
    {
        anyhow::ensure!(
            labels.len() == 1,
            "Ambiguous external header {header}: {labels:?}"
        );

        return Ok(labels.first().cloned());
    }

    Ok(None)
}

pub fn generator_dependencies(
    source: &Path,
    packages: &mut Packages,
    generators: &Generators,
    config: &Config,
    registry: &Path,
) -> Result<()> {
    let templates = generators.template_includes(source)?;

    if templates.is_empty() {
        return Ok(());
    }

    let headers = local_headers(packages);
    let graph = dependency_graph(packages);
    let mut indexes = BTreeMap::new();

    for (package, targets) in packages {
        for target in targets {
            if target.rule != Rule::Library {
                continue;
            }

            let mut found = BTreeSet::new();

            for src in &target.srcs {
                let Some(path) = generate::resolve(Path::new(package), src) else {
                    continue;
                };

                if let Some(includes) = templates.get(&path) {
                    found.extend(includes.iter().cloned());
                }
            }

            if found.is_empty() {
                continue;
            }

            let label = format!("//{package}:{}", target.name);
            let reachable = reachable_dependencies(&graph, &label);
            let mut dependencies = BTreeSet::new();

            for header in found {
                if let Some(labels) = headers.get(&header) {
                    anyhow::ensure!(
                        labels.len() == 1,
                        "Ambiguous local header {header}: {labels:?}"
                    );

                    for label in labels {
                        if !reachable.contains(label.as_str()) {
                            dependencies.insert(label.clone());
                        }
                    }

                    continue;
                }

                if let Some(label) = external_header(&header, config, registry, &mut indexes)?
                    && !target.deps.contains(&label)
                {
                    dependencies.insert(label);
                }
            }

            target.deps.extend(dependencies);
        }
    }

    Ok(())
}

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

pub fn local_headers(packages: &Packages) -> Labels {
    let mut headers = Labels::new();

    for (package, targets) in packages {
        let Some(target) = targets
            .iter()
            .find(|target| target.rule == Rule::Library && target.name == "headers")
        else {
            continue;
        };

        let label = format!("//{package}:headers");

        for header in &target.headers {
            if header.starts_with([':', '/', '@', '$']) {
                continue;
            }

            let path = if package.is_empty() {
                header.clone()
            } else {
                format!("{package}/{header}")
            };

            headers.entry(path).or_default().insert(label.clone());
        }
    }

    headers
}

// A dedicated test package can consume shared headers without linking the
// library that normally supplies their transitive dependencies.
fn is_test_package(package: &str, target: &Target) -> bool {
    target.rule == Rule::Test && matches!(package.rsplit('/').next(), Some("test" | "tests"))
}

pub fn reachable_includes(
    source: &Path,
    package: &str,
    target: &Target,
    headers: &Labels,
    cache: &mut BTreeMap<PathBuf, BTreeSet<String>>,
) -> Result<BTreeSet<String>> {
    let mut pending = Vec::new();
    let mut visited = BTreeSet::new();
    let mut result = BTreeSet::new();

    let local = format!("//{package}:headers");
    let cross_package = is_test_package(package, target);

    for file in target.srcs.iter().chain(&target.headers) {
        if file.starts_with([':', '/', '@', '$']) {
            continue;
        }

        let path = Path::new(package).join(file);

        if source.join(&path).is_file() {
            pending.push(path);
        }
    }

    while let Some(path) = pending.pop() {
        if !visited.insert(path.clone()) {
            continue;
        }

        if !cache.contains_key(&path) {
            let file = source.join(&path);

            let contents = fs::read_to_string(&file)
                .with_context(|| format!("Failed to read {}", file.display()))?;

            let found = includes(&contents)
                .map(str::to_owned)
                .collect::<BTreeSet<_>>();

            cache.insert(path.clone(), found);
        }

        for header in &cache[&path] {
            result.insert(header.clone());

            let Some(labels) = headers.get(header) else {
                continue;
            };

            if cross_package || labels.contains(&local) {
                let path = PathBuf::from(header);

                if source.join(&path).is_file() {
                    pending.push(path);
                }
            }
        }
    }

    Ok(result)
}

fn dependency_graph(packages: &Packages) -> Labels {
    let mut graph = Labels::new();

    for (package, targets) in packages {
        for target in targets {
            let label = format!("//{package}:{}", target.name);

            let dependencies = target
                .deps
                .iter()
                .filter(|dep| dep.starts_with("//") || dep.starts_with([':', '@']))
                .map(|dep| {
                    if dep.starts_with(':') {
                        format!("//{package}{dep}")
                    } else {
                        dep.clone()
                    }
                })
                .collect();

            graph.insert(label, dependencies);
        }
    }

    graph
}

fn reachable_dependencies<'a>(graph: &'a Labels, label: &'a str) -> BTreeSet<&'a str> {
    let mut pending = vec![label];
    let mut visited = BTreeSet::new();

    while let Some(current) = pending.pop() {
        if !visited.insert(current) {
            continue;
        }

        if let Some(dependencies) = graph.get(current) {
            pending.extend(dependencies.iter().map(String::as_str));
        }
    }

    visited
}

pub fn local_dependencies(source: &Path, packages: &mut Packages) -> Result<()> {
    let headers = local_headers(packages);
    let graph = dependency_graph(packages);
    let mut cache = BTreeMap::new();

    for (package, targets) in packages {
        let local = format!("//{package}:headers");

        for target in targets {
            if !matches!(target.rule, Rule::Library | Rule::Test)
                || target.name == "headers"
                || target.srcs.is_empty()
            {
                continue;
            }

            let label = format!("//{package}:{}", target.name);
            let reachable = reachable_dependencies(&graph, &label);

            let found = reachable_includes(source, package, target, &headers, &mut cache)?;

            let mut dependencies = BTreeSet::new();

            for header in found {
                let Some(labels) = headers.get(&header) else {
                    continue;
                };

                anyhow::ensure!(
                    labels.len() == 1,
                    "Ambiguous local header {header}: {labels:?}"
                );

                for label in labels {
                    if (target.rule == Rule::Test || label != &local)
                        && !reachable.contains(label.as_str())
                    {
                        dependencies.insert(label.clone());
                    }
                }
            }

            target.deps.extend(dependencies);
        }
    }

    Ok(())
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

// Include prefixes need not match repository names. Search the preloaded
// overlays only after explicit mappings and module-based lookup miss.
fn indexed_header(
    header: &str,
    indexes: &BTreeMap<String, Option<Index>>,
) -> Result<Option<String>> {
    let labels = indexes
        .values()
        .flatten()
        .filter_map(|index| index.headers.get(header))
        .flatten()
        .collect::<BTreeSet<_>>();

    anyhow::ensure!(
        labels.len() <= 1,
        "Ambiguous external header {header}: {labels:?}"
    );

    Ok(labels.into_iter().next().cloned())
}

pub fn external_dependencies(
    source: &Path,
    packages: &mut Packages,
    config: &Config,
    registry: &Path,
) -> Result<()> {
    let headers = local_headers(packages);
    let mut graph = dependency_graph(packages);
    let mut indexes = BTreeMap::new();
    let mut cache = BTreeMap::new();

    for (module, dependency) in &config.dependencies {
        let path = registry
            .join(module)
            .join(dependency.version())
            .join("overlay");

        let index = if path.is_dir() {
            let index = overlay::index(&path, module)?;

            graph.extend(index.dependencies.clone());

            Some(index)
        } else {
            None
        };

        indexes.insert(module.clone(), index);
    }

    for (package, targets) in packages {
        for target in targets {
            if !matches!(target.rule, Rule::Library | Rule::Test)
                || target.name == "headers"
                || target.srcs.is_empty()
            {
                continue;
            }

            let label = format!("//{package}:{}", target.name);
            let reachable = reachable_dependencies(&graph, &label);

            let found = reachable_includes(source, package, target, &headers, &mut cache)?;

            let mut dependencies = BTreeSet::new();

            for header in found {
                if headers.contains_key(&header) {
                    continue;
                }

                let mut provider = external_header(&header, config, registry, &mut indexes)?;

                if provider.is_none() && is_test_package(package, target) {
                    provider = indexed_header(&header, &indexes)?;
                }

                if is_test_package(package, target)
                    && let Some(owner) = provider.as_deref()
                    && owner.ends_with(":headers")
                    && let Some(module) = owner
                        .strip_prefix('@')
                        .and_then(|s| s.split_once("//"))
                        .map(|p| p.0)
                    && let Some(Some(index)) = indexes.get(module)
                    && let Some(stem) = header.strip_suffix(".h")
                    && let Some(candidates) = index.implementations.get(stem)
                    && candidates.len() == 1
                    && let Some(implementation) = candidates.first()
                    && graph
                        .get(implementation)
                        .is_some_and(|deps| deps.contains(owner))
                {
                    // The implementation re-exports the same headers.
                    provider = Some(implementation.clone());
                }

                if let Some(label) = provider
                    && !reachable.contains(label.as_str())
                {
                    dependencies.insert(label);
                }
            }

            target.deps.extend(dependencies);
        }
    }

    Ok(())
}

// Pair a generated header with the library compiling its sibling source.
// The shared :headers target alone only provides declarations.
pub(crate) fn generated_implementations(
    source: &Path,
    packages: &mut Packages,
    outputs: &BTreeSet<PathBuf>,
) -> Result<()> {
    let mut providers = Labels::new();
    for (package, targets) in packages.iter() {
        for target in targets.iter().filter(|t| t.rule == Rule::Library) {
            for src in &target.srcs {
                let Some(path) = generate::resolve(Path::new(package), src) else {
                    continue;
                };
                if !outputs.contains(&path)
                    || !matches!(
                        path.extension().and_then(|s| s.to_str()),
                        Some("cpp" | "cc" | "cxx")
                    )
                {
                    continue;
                }
                let header = path.with_extension("h");
                if outputs.contains(&header) {
                    providers
                        .entry(
                            header
                                .to_str()
                                .context("Invalid generated header")?
                                .to_owned(),
                        )
                        .or_default()
                        .insert(format!("//{package}:{}", target.name));
                }
            }
        }
    }
    if providers.is_empty() {
        return Ok(());
    }

    let headers = local_headers(packages);
    let mut graph = dependency_graph(packages);
    let mut cache = BTreeMap::new();
    for (package, targets) in packages {
        for target in targets {
            if target.rule != Rule::Library || target.srcs.is_empty() {
                continue;
            }
            let label = format!("//{package}:{}", target.name);
            for header in reachable_includes(source, package, target, &headers, &mut cache)? {
                let Some(candidates) = providers.get(&header) else {
                    continue;
                };
                if candidates.len() != 1 {
                    continue;
                }
                let provider = candidates.first().unwrap();
                if reachable_dependencies(&graph, &label).contains(provider.as_str())
                    || reachable_dependencies(&graph, provider).contains(label.as_str())
                {
                    continue;
                }
                graph
                    .entry(label.clone())
                    .or_default()
                    .insert(provider.clone());
                target.deps.push(provider.clone());
            }
        }
    }
    Ok(())
}
