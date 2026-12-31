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

pub struct Project<'a> {
    pub(crate) source: &'a Path,
    exclude: &'a BTreeSet<PathBuf>,
    pub(crate) lists: Vec<CommandList>,
    pub aliases: Vec<Target>,
    test_mains: BTreeSet<PathBuf>,
}

pub(crate) struct CommandList {
    pub directory: PathBuf,
    pub commands: Vec<Command>,
    pub generated: bool,
}

pub fn discover<'a>(
    source: &'a Path,
    exclude: &'a BTreeSet<PathBuf>,
    buck: &Packages,
) -> Result<Project<'a>> {
    let find_main = !buck.is_empty()
        && !buck
            .values()
            .flatten()
            .any(|target| target.rule == Rule::Library && target.name == "test_main");
    let files = find_files(source, exclude, |path| {
        path.file_name()
            .is_some_and(|name| name == "CMakeLists.txt")
            || is_alias_file(path)
            || (find_main && path.extension().is_some_and(|ext| ext == "cmake"))
    })?;

    let mut project = Project {
        source,
        exclude,
        lists: Vec::new(),
        aliases: Vec::new(),
        test_mains: BTreeSet::new(),
    };

    for file in files {
        let contents = fs::read_to_string(&file)
            .with_context(|| format!("Failed to read {}", file.display()))?;
        let parse =
            || commands(&contents).with_context(|| format!("Failed to parse {}", file.display()));

        if file.ends_with("CMakeLists.txt") {
            let generated = contents.contains("_GENERATED_ROOT}");
            let commands = if buck.is_empty() || generated {
                parse()?
            } else {
                buck_configuration_commands(&contents).collect()
            };
            if !commands.is_empty() {
                let directory = file
                    .strip_prefix(source)?
                    .parent()
                    .context("Invalid CMakeLists.txt path")?;
                project.lists.push(CommandList {
                    directory: directory.to_owned(),
                    commands,
                    generated,
                });
            }
            continue;
        }

        let aliases = is_alias_file(&file);
        let main = find_main && contents.contains("TestMain.cpp");
        if aliases || main {
            let parsed = parse()?;
            if aliases {
                project.aliases.extend(compatibility_aliases(&parsed)?);
            }
            if main {
                project.test_mains.extend(
                    test_main_source(&parsed)
                        .into_iter()
                        .filter(|path| source.join(path).is_file()),
                );
            }
        }
    }

    Ok(project)
}

fn is_alias_file(path: &Path) -> bool {
    path.file_name()
        .and_then(|name| name.to_str())
        .is_some_and(|name| name.ends_with("CompatAliases.cmake"))
}

fn test_library_aliases(packages: &Packages) -> overlay::Labels {
    let mut aliases = overlay::Labels::new();

    for (package, targets) in packages {
        let Some(module) = package.split('/').next() else {
            continue;
        };

        if module.is_empty() {
            continue;
        }

        for target in targets {
            if target.rule != Rule::Library {
                continue;
            }

            let label = format!("//{package}:{}", target.name);

            for src in &target.srcs {
                let Some(stem) = Path::new(src).file_stem().and_then(|stem| stem.to_str()) else {
                    continue;
                };

                let alias = format!("{module}{stem}").to_ascii_lowercase();

                aliases
                    .entry(format!("//{package}:{alias}"))
                    .or_default()
                    .insert(label.clone());
            }
        }
    }

    aliases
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

    let aliases = test_library_aliases(packages);

    for (package, targets) in packages {
        let directory = Path::new(package);

        let parent = directory
            .file_name()
            .and_then(|name| name.to_str())
            .filter(|name| matches!(*name, "test" | "tests"))
            .and_then(|_| directory.parent())
            .and_then(Path::to_str);

        for target in targets {
            for dep in &mut target.deps {
                if let Some(label) = labels.get(dep) {
                    dep.clone_from(label);
                    continue;
                }

                if target.rule != Rule::Test {
                    continue;
                }

                let Some(parent) = parent else {
                    continue;
                };

                let key = format!("//{parent}:{dep}");

                if let Some(candidates) = aliases.get(&key)
                    && candidates.len() == 1
                {
                    dep.clone_from(candidates.first().unwrap());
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

pub(crate) fn repository_source(value: &str) -> Option<&Path> {
    let (variable, relative) = value.strip_prefix("${")?.split_once("}/")?;

    if !variable.ends_with("_FBCODE_ROOT") || relative.contains('$') {
        return None;
    }

    let path = Path::new(relative);

    if path.as_os_str().is_empty()
        || !path
            .components()
            .all(|part| matches!(part, Component::Normal(_)))
    {
        return None;
    }

    Some(path)
}

fn source_packages(
    source: &Path,
    exclude: &BTreeSet<PathBuf>,
    packages: &mut Packages,
) -> Result<()> {
    let mut directories = BTreeSet::new();

    for target in packages.values().flatten() {
        for src in &target.srcs {
            let Some(path) = repository_source(src) else {
                continue;
            };

            anyhow::ensure!(
                source.join(path).is_file(),
                "Missing repository source: {}",
                path.display()
            );

            anyhow::ensure!(
                !exclude.iter().any(|excluded| path.starts_with(excluded)),
                "Repository source is excluded: {}",
                path.display()
            );

            let directory = path
                .parent()
                .and_then(Path::to_str)
                .context("Invalid repository source directory")?;

            directories.insert(directory.to_owned());
        }
    }

    for directory in directories {
        packages.entry(directory).or_default();
    }

    Ok(())
}

fn source_dependencies(packages: &mut Packages) {
    let headers = packages
        .iter()
        .filter(|(_, targets)| {
            targets
                .iter()
                .any(|target| target.rule == Rule::Library && target.name == "headers")
        })
        .map(|(package, _)| package.clone())
        .collect::<BTreeSet<_>>();

    for (package, targets) in packages {
        for target in targets {
            for src in &target.srcs {
                let Some(directory) = repository_source(src)
                    .and_then(Path::parent)
                    .and_then(Path::to_str)
                else {
                    continue;
                };

                if directory == package || !headers.contains(directory) {
                    continue;
                }

                let dependency = format!("//{directory}:headers");

                if !target.deps.contains(&dependency) {
                    target.deps.push(dependency);
                }
            }
        }
    }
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

pub fn headers(project: &Project<'_>, config: &Config) -> Result<Vec<Header>> {
    let mut headers = Vec::new();
    let mut known = BTreeSet::new();

    for list in &project.lists {
        let directory = list.directory.as_path();
        for command in &list.commands {
            if command.name != "configure_file" {
                continue;
            }
            let [template, output, ..] = command.args.as_slice() else {
                continue;
            };
            if !matches!(
                Path::new(output).extension().and_then(|ext| ext.to_str()),
                Some("h" | "hh" | "hpp" | "hxx")
            ) {
                continue;
            }

            let Some(output) = crate::generate::resolve(directory, output) else {
                eprintln!("Unsupported CMake output: {output}");
                continue;
            };

            let output = output
                .strip_prefix(directory.join("generated"))
                .ok()
                .filter(|path| path.starts_with(directory))
                .map(Path::to_owned)
                .unwrap_or(output);

            let Some(template) = resolve(template, directory) else {
                eprintln!("Unsupported CMake template: {template}");
                continue;
            };

            let path = project.source.join(&template);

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

fn buck_configuration_commands(contents: &str) -> impl Iterator<Item = Command> + '_ {
    contents.split("configure_file").skip(1).filter_map(|call| {
        let call = call.trim_start().strip_prefix('(')?;
        let (args, _) = call.split_once(')')?;

        let mut args = args.split_whitespace();

        let template = args.next()?.trim_matches('"');
        let output = args.next()?.trim_matches('"');

        Some(Command {
            name: "configure_file".to_owned(),
            args: vec![template.to_owned(), output.to_owned()],
        })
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
    commands.iter().find_map(|command| {
        command
            .name
            .strip_suffix("_create_monolithic_library")
            .filter(|name| !name.is_empty())
            .map(str::to_owned)
    })
}

fn link_dependencies(commands: &[Command], name: &str) -> Vec<String> {
    commands
        .iter()
        .filter(|command| command.name == "target_link_libraries")
        .filter(|command| command.args.first().is_some_and(|target| target == name))
        .flat_map(|command| command.args.iter().skip(1))
        .filter(|arg| !matches!(arg.as_str(), "PUBLIC" | "PRIVATE" | "INTERFACE"))
        .cloned()
        .collect()
}

fn ordinary_libraries(commands: &[Command]) -> Vec<Target> {
    let mut targets = Vec::new();

    for command in commands {
        if command.name != "add_library" {
            continue;
        }

        let Some((name, args)) = command.args.split_first() else {
            continue;
        };

        if name.contains('$') || name.contains("::") {
            continue;
        }

        if args.iter().any(|arg| {
            matches!(
                arg.as_str(),
                "INTERFACE" | "ALIAS" | "IMPORTED" | "MODULE" | "UNKNOWN"
            )
        }) {
            continue;
        }

        let mut target = Target::new(Rule::Library, name);

        for arg in args {
            if matches!(
                arg.as_str(),
                "STATIC" | "SHARED" | "OBJECT" | "EXCLUDE_FROM_ALL"
            ) {
                continue;
            }

            if arg.contains('$') {
                continue;
            }

            match Path::new(arg).extension().and_then(|ext| ext.to_str()) {
                Some("c" | "cc" | "cpp" | "cxx") => {
                    target.srcs.push(arg.clone());
                }

                Some("h" | "hh" | "hpp" | "hxx") => {
                    target.headers.push(arg.clone());
                }

                _ => {}
            }
        }

        if target.srcs.is_empty() {
            continue;
        }

        target.deps = link_dependencies(commands, name);

        targets.push(target);
    }

    targets
}

fn interface_libraries(commands: &[Command]) -> Vec<Target> {
    let mut targets = Vec::new();

    for command in commands {
        if command.name != "add_library" {
            continue;
        }

        let [name, kind] = command.args.as_slice() else {
            continue;
        };

        if kind != "INTERFACE" || name.contains('$') {
            continue;
        }

        let deps = link_dependencies(commands, name);

        if deps.is_empty() {
            continue;
        }

        let mut target = Target::new(Rule::Library, name);

        target.deps = deps;

        targets.push(target);
    }

    targets
}

fn monolithic_exclusions(commands: &[Command]) -> BTreeSet<String> {
    commands
        .iter()
        .filter(|command| command.name.ends_with("_add_library"))
        .filter(|command| {
            command
                .args
                .iter()
                .skip(1)
                .any(|arg| arg == "EXCLUDE_FROM_MONOLITH")
        })
        .filter_map(|command| command.args.first().cloned())
        .collect()
}

fn aggregate(
    packages: &mut Packages,
    package: &str,
    name: &str,
    excluded: &BTreeSet<String>,
    dependencies: Vec<String>,
) -> Result<()> {
    let mut target = Target::new(Rule::Library, name);

    for (directory, targets) in packages.iter() {
        if !Path::new(directory).starts_with(package) {
            continue;
        }

        for component in targets {
            if component.rule != Rule::Library || excluded.contains(&component.name) {
                continue;
            }

            anyhow::ensure!(component.name != name, "Duplicate CMake target: {name}");

            target
                .deps
                .push(format!("//{directory}:{}", component.name));
        }
    }

    target.deps.extend(dependencies);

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

fn compile_definitions(commands: &[Command], targets: &mut [Target]) {
    for command in commands {
        if command.name != "target_compile_definitions" {
            continue;
        }

        let Some((name, args)) = command.args.split_first() else {
            continue;
        };

        let Some(target) = targets.iter_mut().find(|target| {
            target.name == *name || name.strip_suffix("_obj") == Some(target.name.as_str())
        }) else {
            continue;
        };

        let mut private = false;

        for arg in args {
            match arg.as_str() {
                "PRIVATE" => private = true,
                "PUBLIC" | "INTERFACE" => private = false,
                _ if private && !arg.contains('$') => {
                    let definition = arg.strip_prefix("-D").unwrap_or(arg);

                    if definition.is_empty() {
                        continue;
                    }

                    let flag = format!("-D{definition}");

                    if !target.compiler_flags.contains(&flag) {
                        target.compiler_flags.push(flag);
                    }
                }
                _ => {}
            }
        }
    }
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
                "EXCLUDE_FROM_MONOLITH" => continue,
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

    compile_definitions(commands, &mut targets);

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

fn compatibility_aliases(commands: &[Command]) -> Result<Vec<Target>> {
    let mut targets = Vec::new();

    for command in commands {
        if !command.name.ends_with("_compat_alias") {
            continue;
        }

        let (name, deps) = command
            .args
            .split_first()
            .context("Missing CMake compatibility alias name")?;

        anyhow::ensure!(
            !deps.is_empty(),
            "Missing dependencies for CMake compatibility alias: {name}"
        );

        let mut target = Target::new(Rule::Library, name);

        target.deps.extend_from_slice(deps);

        targets.push(target);
    }

    Ok(targets)
}

pub fn apply_compatibility_aliases(
    aliases: Vec<Target>,
    module: &str,
    packages: &mut Packages,
) -> Result<()> {
    if aliases.is_empty() {
        return Ok(());
    }

    let mut labels = overlay::Labels::new();

    for (package, targets) in packages.iter() {
        for target in targets {
            if target.rule != Rule::Library {
                continue;
            }

            let label = format!("//{package}:{}", target.name);

            overlay::index_library(&mut labels, module, package, &target.name, &label);

            labels.entry(target.name.clone()).or_default().insert(label);
        }
    }

    let mut resolved = BTreeMap::new();

    for mut alias in aliases {
        let mut deps = Vec::new();
        let mut missing = Vec::new();

        for dep in &alias.deps {
            let Some(candidates) = labels.get(dep) else {
                missing.push(dep.as_str());
                continue;
            };

            anyhow::ensure!(
                candidates.len() == 1,
                "Ambiguous compatibility dependency {dep}: {candidates:?}"
            );

            deps.extend(candidates.iter().cloned());
        }

        if !missing.is_empty() {
            eprintln!(
                "Skipping compatibility alias {}: missing {}",
                alias.name,
                missing.join(", ")
            );

            continue;
        }

        anyhow::ensure!(
            !labels.contains_key(&alias.name),
            "Conflicting compatibility alias: {}",
            alias.name
        );

        alias.deps = deps;

        let name = alias.name.clone();
        let label = format!("//:{name}");

        anyhow::ensure!(
            resolved.insert(name.clone(), label).is_none(),
            "Duplicate compatibility alias: {name}"
        );

        packages.entry(String::new()).or_default().push(alias);
    }

    for target in packages.values_mut().flatten() {
        for dep in &mut target.deps {
            if let Some(label) = resolved.get(dep) {
                dep.clone_from(label);
            }
        }
    }

    Ok(())
}

pub fn discover_test_main(
    project: &Project<'_>,
    sources: &mut include::Sources<'_>,
    packages: &mut Packages,
    indexes: &overlay::Indexes<'_>,
) -> Result<()> {
    let mut candidates = project.test_mains.iter();
    let (Some(path), None) = (candidates.next(), candidates.next()) else {
        return Ok(());
    };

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

    for index in indexes.all()?.into_values() {
        deps.extend(include::dependencies(
            sources,
            directory,
            &target,
            &[],
            index,
        )?);
    }

    target.deps.extend(deps);
    targets.push(target);

    Ok(())
}

fn deferred_dependencies(
    commands: &[Command],
    prefixes: &mut BTreeSet<String>,
    dependencies: &mut BTreeMap<String, BTreeSet<String>>,
) {
    for command in commands {
        if let Some(prefix) = command.name.strip_suffix("_resolve_deferred_dependencies") {
            prefixes.insert(format!("{prefix}_"));
            continue;
        }

        let Some(prefix) = command.name.strip_suffix("_add_library") else {
            continue;
        };

        let Some((name, args)) = command.args.split_first() else {
            continue;
        };

        let prefix = format!("{prefix}_");
        let mut collecting = false;

        for arg in args {
            match arg.as_str() {
                "DEPS" | "EXPORTED_DEPS" => collecting = true,
                "SRCS" => collecting = false,
                "EXCLUDE_FROM_MONOLITH" => {}
                _ if collecting && arg.starts_with(&prefix) => {
                    dependencies
                        .entry(name.clone())
                        .or_default()
                        .insert(arg.clone());
                }
                _ => {}
            }
        }
    }
}

fn resolve_deferred_dependencies(
    packages: &mut Packages,
    prefixes: &BTreeSet<String>,
    dependencies: &BTreeMap<String, BTreeSet<String>>,
    aliases: &BTreeSet<&str>,
) {
    if prefixes.is_empty() {
        return;
    }

    let mut skipped = BTreeSet::new();

    for target in packages.values_mut().flatten() {
        let Some(deferred) = dependencies.get(&target.name) else {
            continue;
        };

        target.deps.retain(|dep| {
            if deferred.contains(dep)
                && prefixes.iter().any(|prefix| dep.starts_with(prefix))
                && !aliases.contains(dep.as_str())
            {
                skipped.insert(dep.clone());
                return false;
            }

            true
        });
    }

    for name in skipped {
        eprintln!("Skipping unavailable deferred dependency: {name}");
    }
}

pub fn packages(
    sources: &mut include::Sources<'_>,
    project: &Project<'_>,
    headers: &[Header],
) -> Result<Packages> {
    let source = project.source;
    let exclude = project.exclude;
    let mut packages = Packages::new();
    let mut exclusions = BTreeSet::new();
    let mut excluded_libraries = BTreeSet::new();
    let mut aggregates = Vec::new();
    let mut deferred_prefixes = BTreeSet::new();
    let mut deferred = BTreeMap::new();

    for list in &project.lists {
        let directory = list.directory.as_path();
        let package = directory.to_str().context("Invalid package name")?;
        let commands = list.commands.as_slice();

        exclusions.extend(header_exclusions(commands));
        excluded_libraries.extend(monolithic_exclusions(commands));

        deferred_dependencies(commands, &mut deferred_prefixes, &mut deferred);

        if let Some(name) = monolithic_library(commands) {
            let dependencies = link_dependencies(commands, &name);

            aggregates.push((package.to_owned(), name, dependencies));
        }

        let mut targets = targets(commands).with_context(|| {
            let file = source.join(directory).join("CMakeLists.txt");
            format!("Failed to extract targets from {}", file.display())
        })?;

        targets.extend(configuration_libraries(commands, directory, headers));

        for target in ordinary_libraries(commands)
            .into_iter()
            .chain(interface_libraries(commands))
        {
            if targets.iter().any(|existing| existing.name == target.name) {
                continue;
            }

            excluded_libraries.insert(target.name.clone());
            targets.push(target);
        }

        for mut test in tests(commands)? {
            if test.srcs.iter().any(|file| {
                let path = directory.join(file);
                exclude.iter().any(|excluded| path.starts_with(excluded))
            }) {
                continue;
            }

            test.headers = include::test_headers(sources, directory, &test)?;
            targets.push(test);
        }

        if !targets.is_empty() {
            packages.insert(package.to_owned(), targets);
        }
    }

    for (package, name, dependencies) in aggregates {
        aggregate(
            &mut packages,
            &package,
            &name,
            &excluded_libraries,
            dependencies,
        )?;
    }

    resolve_dependencies(&mut packages)?;
    if !deferred_prefixes.is_empty() {
        let aliases = project
            .aliases
            .iter()
            .map(|target| target.name.as_str())
            .collect::<BTreeSet<_>>();

        resolve_deferred_dependencies(&mut packages, &deferred_prefixes, &deferred, &aliases);
    }
    source_packages(source, exclude, &mut packages)?;
    shared_headers(source, exclude, &exclusions, &mut packages)?;
    source_dependencies(&mut packages);

    include::local_dependencies(sources, &mut packages)?;

    Ok(packages)
}

pub fn external_dependencies(
    packages: &mut Packages,
    indexes: &overlay::Indexes<'_>,
    sources: &mut include::Sources<'_>,
) -> Result<()> {
    let config = indexes.config;

    for (package, targets) in packages {
        let directory = Path::new(package);

        let headers = targets
            .iter()
            .find(|target| target.name == "headers")
            .map(|target| target.headers.clone())
            .unwrap_or_default();

        for target in targets {
            let mut deps = Vec::new();
            let mut scanned = BTreeSet::new();

            for dep in std::mem::take(&mut target.deps) {
                if !dep.contains("::")
                    && !dep.starts_with(['/', '@', ':'])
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

                match indexes.get(&module)? {
                    Some(index) => {
                        if target.rule == Rule::Test && scanned.insert(module.clone()) {
                            deps.extend(include::dependencies(
                                sources,
                                directory,
                                target,
                                &[],
                                index,
                            )?);

                            if !index.filegroups.is_empty() {
                                include::resources(sources, directory, target, index)?;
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
                                include::dependencies(sources, directory, target, &headers, index)?;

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

pub fn named_tests(commands: &[Command]) -> Result<Vec<Target>> {
    let mut targets = Vec::new();

    for command in commands {
        if !command.name.ends_with("_add_test")
            || command.args.first().map(String::as_str) != Some("TARGET")
        {
            continue;
        }

        let name = command
            .args
            .get(1)
            .context("Missing CMake test target name")?;

        let mut target = Target::new(Rule::Test, name);
        let mut section = "";

        for arg in &command.args[2..] {
            match arg.as_str() {
                "SOURCES" | "DEPENDS" | "INCLUDES" | "EXTRA_ARGS" | "WORKING_DIRECTORY"
                | "PREFIX" => {
                    section = arg;
                }

                "TARGET" => {
                    anyhow::bail!("Duplicate TARGET in CMake test {name}");
                }

                _ => match section {
                    "SOURCES" => target.srcs.push(arg.clone()),
                    "DEPENDS" => target.deps.push(arg.clone()),

                    "INCLUDES" | "EXTRA_ARGS" | "WORKING_DIRECTORY" | "PREFIX" => {
                        eprintln!(
                            "Unsupported CMake test argument: \
                             {name}: {section} = {arg}"
                        );
                    }

                    _ => {
                        anyhow::bail!("Unexpected argument {arg} in CMake test {name}");
                    }
                },
            }
        }

        if target.srcs.is_empty() {
            target.srcs.push(format!("{name}.cpp"));
        }

        if target.deps.iter().any(|dependency| {
            matches!(
                dependency.as_str(),
                "testmain" | "test_main" | "gtest_main" | "gmock_main"
            )
        }) {
            target.test_main = Some(String::new());
        }

        for dependency in ["${LIBGMOCK_LIBRARIES}", "${GLOG_LIBRARY}"] {
            if !target.deps.iter().any(|dep| dep == dependency) {
                target.deps.push(dependency.to_owned());
            }
        }

        targets.push(target);
    }

    Ok(targets)
}

pub fn tests(commands: &[Command]) -> Result<Vec<Target>> {
    let mut targets = named_tests(commands)?;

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
