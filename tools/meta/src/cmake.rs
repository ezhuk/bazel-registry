use crate::config::Config;
use crate::fs::find_files;
use crate::include;
use crate::overlay;
use crate::target::{Packages, Rule, Target};
use crate::translate::bazel_label;
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug)]
pub struct Header {
    pub template: PathBuf,
    pub output: PathBuf,
    pub defines: BTreeSet<String>,
    pub undefines: BTreeSet<String>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct Command {
    pub name: String,
    pub args: Vec<String>,
}

fn files(source: &Path, exclude: &BTreeSet<PathBuf>) -> Result<Vec<PathBuf>> {
    find_files(source, exclude, |path| {
        path.file_name()
            .is_some_and(|name| name == "CMakeLists.txt")
    })
}

fn resolve_dependencies(packages: &mut Packages) -> Result<()> {
    let mut labels = BTreeMap::new();

    for (package, targets) in packages.iter() {
        for target in targets {
            let label = format!("//{package}:{}", target.name);

            anyhow::ensure!(
                labels.insert(target.name.clone(), label).is_none(),
                "Duplicate CMake target: {}",
                target.name
            );
        }
    }

    for targets in packages.values_mut() {
        for target in targets {
            for dep in &mut target.deps {
                if let Some(label) = labels.get(dep) {
                    dep.clone_from(label);
                }
            }
        }
    }

    Ok(())
}

fn configuration_libraries(
    commands: &[Command],
    directory: &Path,
    headers: &[Header],
) -> Vec<Target> {
    let outputs = commands
        .iter()
        .filter(|command| command.name == "configure_file")
        .filter_map(|command| resolve(command.args.get(1)?, directory))
        .collect::<Vec<_>>();

    if outputs.is_empty() {
        return Vec::new();
    }

    let mut targets = Vec::new();

    for command in commands {
        if command.name != "add_library" {
            continue;
        }

        let [name, kind] = command.args.as_slice() else {
            continue;
        };

        if kind != "INTERFACE" {
            continue;
        }

        let includes = commands
            .iter()
            .filter(|command| {
                command.name == "target_include_directories" && command.args.first() == Some(name)
            })
            .flat_map(|command| &command.args)
            .filter_map(|arg| {
                let path = arg.strip_prefix("$<BUILD_INTERFACE:")?.strip_suffix('>')?;
                resolve(path, directory)
            });

        let mut target = Target::new(Rule::Library, name);

        for include in includes {
            for header in headers {
                if header.output.parent() != Some(directory)
                    || !outputs.contains(&include.join(&header.output))
                {
                    continue;
                }

                if let Some(file) = header.output.file_name().and_then(|file| file.to_str()) {
                    target.headers.push(file.to_owned());
                }
            }
        }

        if !target.headers.is_empty() {
            target.headers.sort();
            target.headers.dedup();
            targets.push(target);
        }
    }

    targets
}

fn header_exclusions(commands: &[Command]) -> BTreeSet<String> {
    let variables = commands
        .iter()
        .filter(|command| command.name.ends_with("_install_headers"))
        .flat_map(|command| &command.args)
        .filter_map(|arg| arg.strip_prefix("${")?.strip_suffix('}'))
        .collect::<BTreeSet<_>>();

    commands
        .iter()
        .filter(|command| command.name == "list")
        .filter_map(|command| {
            let [action, variable, mode, kind, pattern] = command.args.as_slice() else {
                return None;
            };

            if action != "FILTER"
                || mode != "EXCLUDE"
                || kind != "REGEX"
                || !variables.contains(variable.as_str())
            {
                return None;
            }

            let directory = pattern.strip_prefix("(^|/)")?.strip_suffix('/')?;

            Some(directory.to_owned())
        })
        .collect()
}

fn shared_headers(
    source: &Path,
    exclude: &BTreeSet<PathBuf>,
    exclusions: &BTreeSet<String>,
    packages: &mut Packages,
) -> Result<()> {
    let files = find_files(source, exclude, |path| {
        path.extension().is_some_and(|ext| ext == "h")
    })?;

    let mut headers = BTreeMap::<String, Vec<String>>::new();

    for file in files {
        let path = file.strip_prefix(source)?;

        if path.components().any(|component| {
            component
                .as_os_str()
                .to_str()
                .is_some_and(|name| exclusions.contains(name))
        }) {
            continue;
        }

        let Some(directory) = path.parent() else {
            continue;
        };

        let Some(package) = directory
            .ancestors()
            .filter_map(Path::to_str)
            .find(|name| packages.contains_key(*name))
        else {
            continue;
        };

        let header = path
            .strip_prefix(package)?
            .to_str()
            .context("Invalid header path")?;

        headers
            .entry(package.to_owned())
            .or_default()
            .push(header.to_owned());
    }

    for (package, files) in headers {
        let targets = packages.get_mut(&package).unwrap();

        anyhow::ensure!(
            !targets.iter().any(|target| target.name == "headers"),
            "Conflicting header target in //{package}"
        );

        let mut headers = Target::new(Rule::Library, "headers");
        headers.headers = files;

        for target in targets.iter_mut() {
            if target.rule == Rule::Library && target.headers.is_empty() {
                target.deps.push(format!("//{package}:headers"));
            }
        }

        targets.push(headers);
    }

    Ok(())
}

pub fn headers(source: &Path, config: &Config) -> Result<Vec<Header>> {
    let files = files(source, &config.exclude)?;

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

            let output = output
                .strip_prefix(directory.join("generated"))
                .ok()
                .filter(|path| path.starts_with(directory))
                .map(Path::to_owned)
                .unwrap_or(output);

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

            let mut undefines = variables(&contents);
            let mut defines = BTreeSet::new();

            for define in &config.defines {
                let name = define
                    .split_once('=')
                    .map_or(define.as_str(), |(name, _)| name);

                if undefines.remove(name)
                    || contents.contains(&format!("@{name}@"))
                    || contents.contains(&format!("${{{name}}}"))
                {
                    defines.insert(define.clone());
                }
            }

            if defines.is_empty() && undefines.is_empty() {
                continue;
            }

            known.extend(defines.iter().cloned());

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

fn monolithic_library(commands: &[Command]) -> Option<String> {
    let project = commands
        .iter()
        .find(|command| command.name == "project")?
        .args
        .first()?;

    let name = format!("{}_create_monolithic_library", project.to_ascii_lowercase());

    commands
        .iter()
        .any(|command| command.name == name)
        .then(|| project.clone())
}

fn aggregate(packages: &mut Packages, package: &str, name: &str) -> Result<()> {
    let mut target = Target::new(Rule::Library, name);

    for (directory, targets) in packages.iter() {
        if !Path::new(directory).starts_with(package) {
            continue;
        }

        for component in targets {
            if component.rule != Rule::Library {
                continue;
            }

            anyhow::ensure!(component.name != name, "Duplicate CMake target: {name}");

            target
                .deps
                .push(format!("//{directory}:{}", component.name));
        }
    }

    if !target.deps.is_empty() {
        packages.entry(package.to_owned()).or_default().push(target);
    }

    Ok(())
}

pub fn commands(contents: &str) -> Result<Vec<Command>> {
    let mut commands = Vec::new();
    let mut chars = contents.chars().peekable();
    let mut name = String::new();
    let mut args = Vec::new();
    let mut token = String::new();
    let mut depth = 0;
    let mut quoted = false;
    let mut started = false;

    while let Some(ch) = chars.next() {
        match ch {
            '\\' if quoted => {
                let next = chars.next().context("Incomplete CMake escape")?;
                token.push(next);
            }
            '"' => {
                quoted = !quoted;
                started = true;
            }
            _ if quoted => token.push(ch),
            '#' => {
                for ch in chars.by_ref() {
                    if ch == '\n' {
                        break;
                    }
                }

                if depth > 0 && started {
                    args.push(std::mem::take(&mut token));
                    started = false;
                }
            }
            '(' if depth == 0 => {
                anyhow::ensure!(!token.is_empty(), "Missing CMake command name");

                name = token.to_ascii_lowercase();
                token.clear();
                started = false;
                depth = 1;
            }
            '(' => {
                depth += 1;
                token.push(ch);
                started = true;
            }
            ')' if depth > 1 => {
                depth -= 1;
                token.push(ch);
            }
            ')' => {
                anyhow::ensure!(depth == 1, "Unexpected closing parenthesis");

                if started {
                    args.push(std::mem::take(&mut token));
                    started = false;
                }

                commands.push(Command {
                    name: std::mem::take(&mut name),
                    args: std::mem::take(&mut args),
                });

                depth = 0;
            }
            _ if ch.is_whitespace() => {
                if depth > 0 && started {
                    args.push(std::mem::take(&mut token));
                    started = false;
                }
            }
            _ => {
                token.push(ch);
                started = true;
            }
        }
    }

    anyhow::ensure!(!quoted, "Unterminated CMake string");
    anyhow::ensure!(depth == 0, "Unterminated CMake command");
    anyhow::ensure!(token.is_empty(), "Incomplete CMake command");

    Ok(commands)
}

pub fn targets(commands: &[Command]) -> Result<Vec<Target>> {
    let mut targets = Vec::new();

    for command in commands {
        if !command.name.ends_with("_add_library") {
            continue;
        }

        let (name, args) = command
            .args
            .split_first()
            .context("Missing CMake library name")?;

        let mut target = Target::new(Rule::Library, name);
        let mut section = "";

        for arg in args {
            match arg.as_str() {
                "SRCS" | "DEPS" | "EXPORTED_DEPS" => section = arg,
                _ => match section {
                    "SRCS" => target.srcs.push(arg.clone()),
                    "DEPS" | "EXPORTED_DEPS" => target.deps.push(arg.clone()),
                    _ => anyhow::bail!("Unexpected argument {arg} in {name}"),
                },
            }
        }

        targets.push(target);
    }

    Ok(targets)
}

fn test_main_source(commands: &[Command]) -> BTreeSet<PathBuf> {
    let mut sources = BTreeSet::new();
    let mut test_function = false;

    for command in commands {
        match command.name.as_str() {
            "function" | "macro" => {
                test_function = command
                    .args
                    .first()
                    .is_some_and(|name| name.ends_with("_add_test"));
            }

            "endfunction" | "endmacro" => {
                test_function = false;
            }

            "add_executable" if test_function => {
                for arg in command.args.iter().skip(1) {
                    let path = arg
                        .strip_prefix("${")
                        .and_then(|value| value.split_once("}/"))
                        .map_or(arg.as_str(), |(_, path)| path);

                    let path = Path::new(path);

                    if path.file_name().is_some_and(|name| name == "TestMain.cpp")
                        && path
                            .components()
                            .all(|component| matches!(component, Component::Normal(_)))
                    {
                        sources.insert(path.to_owned());
                    }
                }
            }

            _ => {}
        }
    }

    sources
}

pub fn discover_test_main(
    source: &Path,
    packages: &mut Packages,
    config: &Config,
    registry: &Path,
) -> Result<()> {
    if packages
        .values()
        .flatten()
        .any(|target| target.rule == Rule::Library && target.name == "test_main")
    {
        return Ok(());
    }

    let files = find_files(source, &config.exclude, |path| {
        path.extension().is_some_and(|ext| ext == "cmake")
    })?;

    let mut candidates = BTreeSet::new();

    for file in files {
        let contents = fs::read_to_string(&file)?;

        if !contents.contains("TestMain.cpp") {
            continue;
        }

        for path in test_main_source(&commands(&contents)?) {
            if source.join(&path).is_file() {
                candidates.insert(path);
            }
        }
    }

    if candidates.len() != 1 {
        return Ok(());
    }

    let path = candidates.first().context("Missing test main source")?;

    let directory = path.parent().context("Invalid test main path")?;

    let package = directory.to_str().context("Invalid test main package")?;

    let Some(targets) = packages.get_mut(package) else {
        return Ok(());
    };

    if targets.iter().any(|target| target.name == "test_main") {
        return Ok(());
    }

    let filename = path
        .file_name()
        .and_then(|name| name.to_str())
        .context("Invalid test main filename")?;

    let mut target = Target::new(Rule::Library, "test_main");

    target.srcs.push(filename.to_owned());

    let mut deps = BTreeSet::new();

    for (module, dependency) in &config.dependencies {
        let path = registry
            .join(module)
            .join(dependency.version())
            .join("overlay");

        if !path.is_dir() {
            continue;
        }

        let index = overlay::index(&path, module)?;

        deps.extend(include::dependencies(
            &source.join(directory),
            &target,
            &[],
            &index,
        )?);
    }

    target.deps.extend(deps);
    targets.push(target);

    Ok(())
}

pub fn packages(
    source: &Path,
    exclude: &BTreeSet<PathBuf>,
    headers: &[Header],
) -> Result<Packages> {
    let mut packages = Packages::new();
    let mut exclusions = BTreeSet::new();
    let mut aggregates = Vec::new();

    for file in files(source, exclude)? {
        let directory = file
            .strip_prefix(source)?
            .parent()
            .context("Invalid CMakeLists.txt path")?;

        let package = directory.to_str().context("Invalid package name")?;

        let contents = fs::read_to_string(&file)
            .with_context(|| format!("Failed to read {}", file.display()))?;

        let commands =
            commands(&contents).with_context(|| format!("Failed to parse {}", file.display()))?;

        exclusions.extend(header_exclusions(&commands));

        if let Some(name) = monolithic_library(&commands) {
            aggregates.push((package.to_owned(), name));
        }

        let mut targets = targets(&commands)
            .with_context(|| format!("Failed to extract targets from {}", file.display()))?;

        targets.extend(configuration_libraries(&commands, directory, headers));

        for mut test in tests(&commands)? {
            if test.srcs.iter().any(|file| {
                let path = directory.join(file);
                exclude.iter().any(|excluded| path.starts_with(excluded))
            }) {
                continue;
            }

            test.headers = include::test_headers(source, directory, &test)?;
            targets.push(test);
        }

        if !targets.is_empty() {
            packages.insert(package.to_owned(), targets);
        }
    }

    for (package, name) in aggregates {
        aggregate(&mut packages, &package, &name)?;
    }

    resolve_dependencies(&mut packages)?;
    shared_headers(source, exclude, &exclusions, &mut packages)?;

    Ok(packages)
}

pub fn external_dependencies(
    packages: &mut Packages,
    config: &Config,
    registry: &Path,
    source: &Path,
) -> Result<()> {
    let mut indexes = BTreeMap::new();

    for (package, targets) in packages {
        let directory = source.join(package);

        let headers = targets
            .iter()
            .find(|target| target.name == "headers")
            .map(|target| target.headers.clone())
            .unwrap_or_default();

        for target in targets {
            let mut deps = Vec::new();
            let mut scanned = BTreeSet::new();

            for dep in std::mem::take(&mut target.deps) {
                if dep.starts_with("${")
                    && let Some(label) =
                        config.dependencies.iter().find_map(|(module, dependency)| {
                            dependency
                                .target(&dep)
                                .map(|target| bazel_label(module, target))
                        })
                {
                    deps.push(label);
                    continue;
                }

                if dep == "${OPENSSL_LIBRARIES}" && config.dependencies.contains_key("openssl") {
                    deps.push(bazel_label("openssl", "ssl"));
                    deps.push(bazel_label("openssl", "crypto"));
                    continue;
                }

                let Some((namespace, name)) = dep.split_once("::") else {
                    deps.push(dep);
                    continue;
                };

                let module = namespace.to_ascii_lowercase();

                let Some(dependency) = config.dependencies.get(&module) else {
                    deps.push(dep);
                    continue;
                };

                if let Some(mapped) = dependency.target(name) {
                    deps.push(bazel_label(&module, mapped));
                    continue;
                }

                if !indexes.contains_key(&module) {
                    let path = registry
                        .join(&module)
                        .join(dependency.version())
                        .join("overlay");

                    let index = if path.is_dir() {
                        Some(overlay::index(&path, &module)?)
                    } else {
                        None
                    };

                    indexes.insert(module.clone(), index);
                }

                match &indexes[&module] {
                    Some(index) => {
                        if target.rule == Rule::Test && scanned.insert(module.clone()) {
                            deps.extend(include::dependencies(&directory, target, &[], index)?);

                            if !index.filegroups.is_empty() {
                                include::resources(&directory, target, index)?;
                            }
                        }

                        if let Some(labels) = index.targets.get(name) {
                            anyhow::ensure!(
                                labels.len() == 1,
                                "Ambiguous CMake dependency {dep}: {labels:?}"
                            );

                            deps.extend(labels.iter().cloned());
                            continue;
                        }

                        if module == name {
                            let resolved =
                                include::dependencies(&directory, target, &headers, index)?;

                            if !resolved.is_empty() {
                                deps.extend(resolved);
                                continue;
                            }
                        }

                        deps.push(dep);
                    }
                    None if module == name => {
                        deps.push(bazel_label(&module, name));
                    }
                    None => deps.push(dep),
                }
            }

            let mut seen = BTreeSet::new();
            deps.retain(|dep| seen.insert(dep.clone()));

            target.deps = deps;
        }
    }

    Ok(())
}

pub fn tests(commands: &[Command]) -> Result<Vec<Target>> {
    let mut targets = Vec::new();

    for (position, command) in commands.iter().enumerate() {
        if command.name != "macro" {
            continue;
        }

        let Some((name, parameters)) = command.args.split_first() else {
            continue;
        };

        let remaining = &commands[position + 1..];

        let Some(end) = remaining
            .iter()
            .position(|command| command.name == "endmacro")
        else {
            anyhow::bail!("Unterminated CMake macro: {name}");
        };

        let body = &remaining[..end];

        if !body.iter().any(|command| command.name == "add_test") {
            continue;
        }

        let Some(executable) = body.iter().find(|command| command.name == "add_executable") else {
            continue;
        };

        let Some((executable_name, sources)) = executable.args.split_first() else {
            continue;
        };

        for call in commands
            .iter()
            .filter(|command| command.name.eq_ignore_ascii_case(name))
        {
            anyhow::ensure!(
                call.args.len() == parameters.len(),
                "Unexpected arguments for CMake test macro: {name}"
            );

            let expand = |value: &str| {
                parameters.iter().zip(&call.args).fold(
                    value.to_owned(),
                    |value, (parameter, argument)| {
                        value.replace(&format!("${{{parameter}}}"), argument)
                    },
                )
            };

            let name = expand(executable_name);
            let mut target = Target::new(Rule::Test, name);

            for source in sources {
                let expanded = expand(source);

                if Path::new(&expanded)
                    .file_stem()
                    .and_then(|name| name.to_str())
                    .is_some_and(|name| {
                        matches!(
                            name.to_ascii_lowercase().as_str(),
                            "main" | "testmain" | "test_main"
                        )
                    })
                {
                    target.test_main = Some(String::new());
                }

                target.srcs.push(expanded);
            }

            for command in body {
                if command.name != "target_link_libraries" {
                    continue;
                }

                let Some((library, dependencies)) = command.args.split_first() else {
                    continue;
                };

                if expand(library) != target.name {
                    continue;
                }

                for dependency in dependencies {
                    if matches!(dependency.as_str(), "PUBLIC" | "PRIVATE" | "INTERFACE") {
                        continue;
                    }

                    target.deps.push(expand(dependency));
                }
            }

            targets.push(target);
        }
    }

    Ok(targets)
}
