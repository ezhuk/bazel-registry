use crate::generate::{self, Generators};
use crate::overlay::{Index, Indexes, Labels};
use crate::target::{Packages, Rule, Target};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

pub struct Sources<'a> {
    pub(crate) root: &'a Path,
    files: BTreeMap<PathBuf, Source>,
}

#[derive(Default)]
pub(crate) struct Source {
    headers: Vec<String>,
    directories: Vec<(String, String)>,
    sample_main: bool,
    pub(crate) env: Vec<(String, String)>,
    pub(crate) resources: Vec<String>,
}

impl<'a> Sources<'a> {
    pub fn new(root: &'a Path) -> Self {
        Self {
            root,
            files: BTreeMap::new(),
        }
    }

    pub(crate) fn get(&mut self, path: PathBuf) -> Result<&Source> {
        use std::collections::btree_map::Entry;

        match self.files.entry(path) {
            Entry::Occupied(entry) => Ok(entry.into_mut()),
            Entry::Vacant(entry) => {
                let file = self.root.join(entry.key());
                let text = fs::read_to_string(&file)
                    .with_context(|| format!("Failed to read {}", file.display()))?;
                let source = Source::parse(entry.key(), &text);
                Ok(entry.insert(source))
            }
        }
    }
}

impl Source {
    fn parse(path: &Path, text: &str) -> Self {
        let mut source = Self {
            headers: includes(text).map(str::to_owned).collect(),
            ..Self::default()
        };
        if text.contains("_DIR") {
            source.directories = resource_dirs(text)
                .map(|(name, path)| (name.to_owned(), path.to_owned()))
                .collect();
        }
        if path.extension().is_none_or(|ext| ext != "cpp") {
            return source;
        }
        if text.contains("int main") {
            source.sample_main = sample_main(text);
        }
        if text.contains("setenv(") {
            source.env = text.lines().filter_map(test_env).collect();
        }
        if text.contains("folly::test::find_resource(") {
            source.resources = text
                .lines()
                .flat_map(|line| line.split('"').skip(1).step_by(2))
                .map(str::to_owned)
                .collect();
        }
        source
    }
}

fn test_env(line: &str) -> Option<(String, String)> {
    let tail = line.trim().strip_prefix("setenv(\"")?;
    let (var, tail) = tail.split_once("\", (kTestDir + \"")?;
    let (file, _) = tail.split_once("\").c_str()")?;
    Some((var.to_owned(), file.to_owned()))
}

fn sample_main(text: &str) -> bool {
    text.lines().any(|line| {
        line.trim_start()
            .strip_prefix("int main")
            .is_some_and(|tail| {
                tail.trim_start().starts_with('(') && !tail.trim_end().ends_with(';')
            })
    }) && !text.contains("RUN_ALL_TESTS")
        && !text.contains("InitGoogleTest")
}

pub(crate) fn remove_sample_mains(
    sources: &mut Sources<'_>,
    packages: &mut Packages,
) -> Result<()> {
    for (package, targets) in packages {
        for test in targets.iter_mut().filter(|t| t.rule == Rule::Test) {
            if !test.deps.iter().any(|d| {
                matches!(
                    d.rsplit(':').next(),
                    Some("testmain" | "test_main" | "gtest_main" | "gmock_main")
                )
            }) {
                continue;
            }
            let mut keep = Vec::new();
            for file in &test.srcs {
                if file.starts_with("../")
                    && file.ends_with(".cpp")
                    && sources.get(Path::new(package).join(file))?.sample_main
                {
                    eprintln!(
                        "Skipping standalone main {file} in //{package}:{}",
                        test.name
                    );
                    continue;
                }
                keep.push(file.clone());
            }
            anyhow::ensure!(
                !keep.is_empty() || test.srcs.is_empty(),
                "Removed all sources from {}",
                test.name
            );
            test.srcs = keep;
        }
    }
    Ok(())
}

fn external_header(header: &str, indexes: &Indexes<'_>) -> Result<Option<String>> {
    let config = indexes.config;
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

    if let Some(index) = indexes.get(module)?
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
    indexes: &Indexes<'_>,
) -> Result<()> {
    let templates = generators.template_includes(source)?;

    if templates.is_empty() {
        return Ok(());
    }

    let headers = local_headers(packages);
    let graph = dependency_graph(packages);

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

                if let Some(label) = external_header(&header, indexes)?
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

fn is_test_package(package: &str, target: &Target) -> bool {
    target.rule == Rule::Test && matches!(package.rsplit('/').next(), Some("test" | "tests"))
}

pub fn reachable_includes(
    sources: &mut Sources<'_>,
    package: &str,
    target: &Target,
    headers: &Labels,
) -> Result<BTreeSet<String>> {
    let root = sources.root;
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

        if root.join(&path).is_file() {
            pending.push(path);
        }
    }

    while let Some(path) = pending.pop() {
        if !visited.insert(path.clone()) {
            continue;
        }

        for header in &sources.get(path)?.headers {
            result.insert(header.clone());

            let Some(labels) = headers.get(header) else {
                continue;
            };

            if cross_package || labels.contains(&local) {
                let path = PathBuf::from(header);

                if root.join(&path).is_file() {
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
    reachable_with(label, |key| graph.get(key))
}

fn reachable_with<'a>(
    label: &'a str,
    lookup: impl Fn(&str) -> Option<&'a BTreeSet<String>>,
) -> BTreeSet<&'a str> {
    let mut pending = vec![label];
    let mut visited = BTreeSet::new();

    while let Some(current) = pending.pop() {
        if !visited.insert(current) {
            continue;
        }

        if let Some(dependencies) = lookup(current) {
            pending.extend(dependencies.iter().map(String::as_str));
        }
    }

    visited
}

pub fn local_dependencies(sources: &mut Sources<'_>, packages: &mut Packages) -> Result<()> {
    let headers = local_headers(packages);
    let graph = dependency_graph(packages);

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

            let found = reachable_includes(sources, package, target, &headers)?;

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
    sources: &mut Sources<'_>,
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

        for header in &sources.get(path.clone())?.headers {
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

pub fn test_headers(
    sources: &mut Sources<'_>,
    directory: &Path,
    target: &Target,
) -> Result<Vec<String>> {
    let root = sources.root;
    let mut headers = BTreeSet::new();

    for file in &target.srcs {
        for header in &sources.get(directory.join(file))?.headers {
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

            if root.join(path).is_file() {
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

pub fn resources(
    sources: &mut Sources<'_>,
    directory: &Path,
    target: &mut Target,
    index: &Index,
) -> Result<()> {
    for file in target.srcs.iter().chain(&target.headers) {
        if file.starts_with([':', '/', '@']) {
            continue;
        }

        let path = directory.join(file);

        for (name, resource) in &sources.get(path.clone())?.directories {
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

fn indexed_header(header: &str, indexes: &BTreeMap<&str, &Index>) -> Result<Option<String>> {
    let labels = indexes
        .values()
        .filter_map(|index| index.headers.get(header))
        .flatten()
        .collect::<BTreeSet<_>>();

    anyhow::ensure!(
        labels.len() <= 1,
        "Ambiguous external header {header}: {labels:?}"
    );

    Ok(labels.into_iter().next().cloned())
}

pub(crate) fn configured_headers(
    sources: &mut Sources<'_>,
    packages: &mut Packages,
    headers: &[crate::cmake::Header],
    indexes: &Indexes<'_>,
) -> Result<()> {
    let mut providers = BTreeMap::<&Path, String>::new();

    for header in headers {
        let output = &header.output;
        let directory = output
            .parent()
            .and_then(Path::to_str)
            .context("Invalid header package")?;
        let file = output
            .file_name()
            .and_then(|name| name.to_str())
            .context("Invalid header name")?;
        let targets = packages.entry(directory.to_owned()).or_default();
        if targets.iter().any(|target| {
            target.rule == Rule::Library && target.headers.iter().any(|name| name == file)
        }) {
            continue;
        }

        let stem = output
            .file_stem()
            .and_then(|name| name.to_str())
            .context("Invalid header stem")?;
        let name = format!("{stem}_headers");
        anyhow::ensure!(
            !targets.iter().any(|target| target.name == name),
            "Conflicting configured header target //{directory}:{name}"
        );
        let mut target = Target::new(Rule::Library, &name);
        target.headers.push(file.to_owned());
        targets.push(target);
        providers.insert(output.as_path(), format!("//{directory}:{name}"));
    }

    if providers.is_empty() {
        return Ok(());
    }

    for (package, targets) in packages {
        for target in targets {
            let mut deps = BTreeSet::new();
            for file in target.headers.iter().chain(&target.srcs) {
                if file.starts_with([':', '/', '@', '$']) {
                    continue;
                }
                let path = Path::new(package).join(file);
                if !sources.root.join(&path).is_file() {
                    continue;
                }
                let includes = &sources.get(path)?.headers;
                let mut labels = includes
                    .iter()
                    .filter_map(|include| providers.get(Path::new(include)))
                    .peekable();
                if labels.peek().is_none() {
                    continue;
                }
                deps.extend(labels.cloned());
                if target.name == "headers" {
                    for include in includes {
                        if let Some(label) = external_header(include, indexes)? {
                            deps.insert(label);
                        }
                    }
                }
            }
            deps.retain(|dep| !target.deps.contains(dep));
            target.deps.extend(deps);
        }
    }

    Ok(())
}

pub fn external_dependencies(
    sources: &mut Sources<'_>,
    packages: &mut Packages,
    indexes: &Indexes<'_>,
) -> Result<()> {
    let headers = local_headers(packages);
    let graph = dependency_graph(packages);
    let overlays = indexes.all()?;

    for (package, targets) in packages {
        for target in targets {
            if !matches!(target.rule, Rule::Library | Rule::Test)
                || target.name == "headers"
                || target.srcs.is_empty()
            {
                continue;
            }

            let label = format!("//{package}:{}", target.name);
            let reachable = reachable_with(&label, |key| {
                if let Some((module, _)) = key.strip_prefix('@').and_then(|s| s.split_once("//")) {
                    return overlays.get(module)?.dependencies.get(key);
                }
                graph.get(key)
            });

            let found = reachable_includes(sources, package, target, &headers)?;

            let mut dependencies = BTreeSet::new();

            for header in found {
                if headers.contains_key(&header) {
                    continue;
                }

                let mut provider = external_header(&header, indexes)?;

                if provider.is_none() && is_test_package(package, target) {
                    provider = indexed_header(&header, &overlays)?;
                }

                if is_test_package(package, target)
                    && let Some(owner) = provider.as_deref()
                    && owner.ends_with(":headers")
                    && let Some(module) = owner
                        .strip_prefix('@')
                        .and_then(|s| s.split_once("//"))
                        .map(|p| p.0)
                    && let Some(index) = overlays.get(module)
                    && let Some(stem) = header.strip_suffix(".h")
                    && let Some(candidates) = index.implementations.get(stem)
                    && candidates.len() == 1
                    && let Some(implementation) = candidates.first()
                    && index
                        .dependencies
                        .get(implementation)
                        .is_some_and(|deps| deps.contains(owner))
                {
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

pub(crate) fn generated_implementations(
    sources: &mut Sources<'_>,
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
    for (package, targets) in packages {
        for target in targets {
            if target.rule != Rule::Library || target.srcs.is_empty() {
                continue;
            }
            let label = format!("//{package}:{}", target.name);
            for header in reachable_includes(sources, package, target, &headers)? {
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

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keeps_test_runners() {
        assert!(sample_main("int main(int argc, char** argv) {"));
        assert!(!sample_main("int main() { return RUN_ALL_TESTS(); }"));
        assert!(!sample_main("int main();"));
    }

    #[test]
    fn preserves_existing_configuration_library() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let config: crate::config::Config = serde_json::from_str(
            r#"{"source":{"url":"example"},"license":{"kinds":[],"text":"LICENSE"}}"#,
        )?;
        let mut library = Target::new(Rule::Library, "example_config");
        library.headers.push("config.h".to_owned());
        let mut packages = Packages::from([("example".to_owned(), vec![library])]);
        let header = crate::cmake::Header {
            template: "example/config.h.in".into(),
            output: "example/config.h".into(),
            defines: BTreeSet::new(),
            undefines: BTreeSet::new(),
        };
        configured_headers(
            &mut Sources::new(root),
            &mut packages,
            &[header],
            &Indexes::new(root, &config),
        )?;
        assert_eq!(packages["example"].len(), 1);
        assert_eq!(packages["example"][0].name, "example_config");
        Ok(())
    }

    #[test]
    fn provides_generated_configuration_to_shared_headers() -> Result<()> {
        let temp = tempfile::tempdir()?;
        let root = temp.path();
        let config: crate::config::Config = serde_json::from_str(
            r#"{
                "source": {"url":"example"},
                "license": {"kinds":[], "text":"LICENSE"},
                "defines": ["EXAMPLE_BACKEND=GLOG"]
            }"#,
        )?;
        let utils = root.join("example/lib/utils");
        fs::create_dir_all(&utils)?;
        fs::write(
            root.join("CMakeLists.txt"),
            "configure_file(example/lib/utils/config.h.in ${EXAMPLE_GENERATED_ROOT}/example/config.h)",
        )?;
        fs::write(
            utils.join("CMakeLists.txt"),
            "example_add_library(example_utils_config)",
        )?;
        fs::write(utils.join("config.h.in"), "#define LOG_@EXAMPLE_BACKEND@ 1")?;
        fs::write(utils.join("Log.h"), "#include <example/config.h>")?;

        let project = crate::cmake::discover(root, &config.exclude, &Packages::new())?;
        let headers = crate::cmake::headers(&project, &config)?;
        assert_eq!(headers.len(), 1);
        assert_eq!(headers[0].output, Path::new("example/config.h"));
        assert!(headers[0].defines.contains("EXAMPLE_BACKEND=GLOG"));

        let mut sources = Sources::new(root);
        let mut packages = crate::cmake::packages(&mut sources, &project, &headers)?;
        let indexes = Indexes::new(root, &config);
        configured_headers(&mut sources, &mut packages, &headers, &indexes)?;
        assert_eq!(packages["example"].len(), 1);

        let builds = crate::bazel::render(
            &mut packages,
            &config.license,
            &headers,
            &Generators::default(),
            None,
        )?;
        let output = builds[Path::new("example")].render();
        assert!(output.contains(r#"hdrs = [":config"]"#));
        assert!(output.contains(r#"include_prefix = "example""#));
        let consumer = builds[Path::new("example/lib/utils")].render();
        assert!(consumer.contains(r#""//example:config_headers""#));
        Ok(())
    }
}
