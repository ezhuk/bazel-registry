use crate::cmake::{self, Command};
use crate::target::{Packages, Rule};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::{Component, Path, PathBuf};

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CustomCommand {
    pub outputs: Vec<String>,
    pub command: Vec<String>,
    pub dependencies: Vec<String>,
    pub working_directory: Option<String>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct CustomTarget {
    pub name: String,
    pub dependencies: Vec<String>,
}

#[derive(Debug, Default)]
pub struct Generators {
    pub commands: Vec<Generator>,
    pub targets: Vec<CustomTarget>,
    pub outputs: BTreeSet<PathBuf>,
    pub configured: Vec<ConfiguredSource>,
}

#[derive(Debug)]
pub struct Generator {
    pub directory: PathBuf,
    pub outputs: Vec<PathBuf>,
    pub dependencies: Vec<PathBuf>,
    pub command: Vec<String>,
    pub working_directory: Option<PathBuf>,
}

#[derive(Debug, PartialEq, Eq)]
pub struct TraceConstants {
    pub directory: PathBuf,
    pub script: String,
    pub inputs: Vec<String>,
    pub scope: String,
    pub header_path: String,
}

#[derive(Debug, PartialEq, Eq)]
pub struct ConfiguredSource {
    pub template: PathBuf,
    pub output: PathBuf,
    pub substitutions: BTreeMap<String, PathBuf>,
    pub target: String,
}

impl Generator {
    pub fn header_script(&self) -> Option<PathBuf> {
        let [output] = self.outputs.as_slice() else {
            return None;
        };

        let [script, root] = self.command.as_slice() else {
            return None;
        };

        if output.extension()?.to_str()? != "h"
            || !root.starts_with("${")
            || !root.ends_with("_FBCODE_ROOT}")
            || self.working_directory.is_some()
        {
            return None;
        }

        let script = resolve(&self.directory, script)?;
        let stem = output.file_stem()?.to_str()?;

        if script.parent() != output.parent()
            || script.file_name()?.to_str()? != format!("gen_{stem}.sh")
        {
            return None;
        }

        Some(script)
    }

    pub fn perfect_hash_script(&self) -> Option<PathBuf> {
        let [header, source] = self.outputs.as_slice() else {
            return None;
        };

        let [script, input, root, output] = self.command.as_slice() else {
            return None;
        };

        if header.extension()?.to_str()? != "h"
            || source != &header.with_extension("cpp")
            || !root.starts_with("${")
            || !root.ends_with("_FBCODE_ROOT}")
            || self.working_directory.is_some()
        {
            return None;
        }

        let script = resolve(&self.directory, script)?;
        let input = resolve(&self.directory, input)?;
        let output = resolve(&self.directory, output)?;

        let stem = header.file_stem()?.to_str()?;

        if script.parent() != header.parent()
            || script.file_name()?.to_str()? != format!("gen_{stem}.sh")
            || input != header.with_extension("txt")
            || output != header.parent()?
            || !self.dependencies.contains(&script)
            || !self.dependencies.contains(&input)
            || !self
                .dependencies
                .iter()
                .any(|path| path.ends_with("gen_perfect_hash_table.sh"))
        {
            return None;
        }

        Some(script)
    }

    pub fn trace_constants(&self) -> Option<TraceConstants> {
        let [python, script, args @ ..] = self.command.as_slice() else {
            return None;
        };

        if !python.starts_with("${") || !python.ends_with("_PYTHON}") {
            return None;
        }

        let script = resolve(&self.directory, script)?;

        if !script.ends_with("gen_trace_event_constants.py") {
            return None;
        }

        let directory = self.working_directory.as_ref()?;

        if script.parent()? != directory {
            return None;
        }

        let argument = |prefix: &str| args.iter().find_map(|arg| arg.strip_prefix(prefix));

        if argument("--output_type=")? != "cpp" {
            return None;
        }

        let install_dir = resolve(&self.directory, argument("--install_dir=")?)?;

        if &install_dir != directory {
            return None;
        }

        let inputs = argument("--input_files=")?
            .split(',')
            .map(str::to_owned)
            .collect::<Vec<_>>();

        let mut expected = BTreeSet::new();

        for input in &inputs {
            let path = Path::new(input);

            if path.extension()?.to_str()? != "txt"
                || !path
                    .components()
                    .all(|part| matches!(part, Component::Normal(_)))
                || !input.bytes().all(|byte| {
                    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'.' | b'/')
                })
            {
                return None;
            }

            let stem = path.file_stem()?.to_str()?;

            expected.insert(directory.join(format!("{stem}.h")));
            expected.insert(directory.join(format!("{stem}.cpp")));
        }

        if expected != self.outputs.iter().cloned().collect::<BTreeSet<_>>() {
            return None;
        }

        let scope = argument("--output_scope=")?;
        let header_path = argument("--header_path=")?;

        if !scope
            .bytes()
            .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b':'))
            || !header_path
                .bytes()
                .all(|byte| byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-' | b'/'))
        {
            return None;
        }

        Some(TraceConstants {
            directory: directory.clone(),
            script: script.file_name()?.to_str()?.to_owned(),
            inputs,
            scope: scope.to_owned(),
            header_path: header_path.to_owned(),
        })
    }

    pub fn supported(&self) -> bool {
        self.header_script().is_some()
            || self.perfect_hash_script().is_some()
            || self.trace_constants().is_some()
    }
}

impl Generators {
    pub fn supported_outputs(&self) -> BTreeSet<PathBuf> {
        self.commands
            .iter()
            .filter(|generator| generator.supported())
            .flat_map(|generator| generator.outputs.iter().cloned())
            .collect()
    }

    pub fn resolved_targets(&self) -> BTreeSet<String> {
        let outputs = self.supported_outputs();

        self.targets
            .iter()
            .filter(|target| {
                !target.dependencies.is_empty()
                    && target
                        .dependencies
                        .iter()
                        .all(|dependency| outputs.contains(Path::new(dependency)))
            })
            .map(|target| target.name.clone())
            .collect()
    }

    pub fn template_includes(&self, source: &Path) -> Result<BTreeMap<PathBuf, BTreeSet<String>>> {
        let mut result = BTreeMap::new();

        for generator in &self.commands {
            if !generator.supported() {
                continue;
            }

            let mut headers = BTreeSet::new();

            for dependency in &generator.dependencies {
                if !matches!(
                    dependency.extension().and_then(|ext| ext.to_str()),
                    Some("h" | "hh" | "hpp" | "hxx" | "gperf" | "in")
                ) {
                    continue;
                }

                let path = source.join(dependency);

                let contents = fs::read_to_string(&path)
                    .with_context(|| format!("Failed to read {}", path.display()))?;

                headers.extend(
                    crate::include::includes(&contents)
                        .filter(|header| !header.contains('%'))
                        .map(str::to_owned),
                );
            }

            if headers.is_empty() {
                continue;
            }

            for output in &generator.outputs {
                result.insert(output.clone(), headers.clone());
            }
        }

        Ok(result)
    }
}

pub(crate) fn resolve(directory: &Path, value: &str) -> Option<PathBuf> {
    let path = if let Some(value) = value.strip_prefix("${") {
        let (variable, relative) = value.split_once('}')?;
        let relative = relative.strip_prefix('/').unwrap_or(relative);

        match variable {
            "CMAKE_CURRENT_SOURCE_DIR" | "CMAKE_CURRENT_BINARY_DIR" => directory.join(relative),

            "CMAKE_SOURCE_DIR" | "CMAKE_BINARY_DIR" => PathBuf::from(relative),

            variable
                if variable.ends_with("_GENERATED_ROOT") || variable.ends_with("_FBCODE_ROOT") =>
            {
                PathBuf::from(relative)
            }

            _ => return None,
        }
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

fn paths(directory: &Path, values: &[String]) -> Result<Vec<PathBuf>> {
    values
        .iter()
        .map(|value| {
            resolve(directory, value).with_context(|| format!("Unsupported CMake path: {value}"))
        })
        .collect()
}

pub fn discover(source: &Path, exclude: &BTreeSet<PathBuf>) -> Result<Generators> {
    let mut generators = Generators::default();

    for file in cmake::files(source, exclude)? {
        let contents = fs::read_to_string(&file)
            .with_context(|| format!("Failed to read {}", file.display()))?;

        if !contents.contains("_GENERATED_ROOT}") {
            continue;
        }

        let directory = file
            .strip_prefix(source)?
            .parent()
            .context("Invalid CMakeLists.txt path")?;

        let parsed = cmake::commands(&contents)
            .with_context(|| format!("Failed to parse {}", file.display()))?;

        generators
            .configured
            .extend(configured_sources(source, directory, &parsed)?);

        for command in commands(&parsed)? {
            let outputs = paths(directory, &command.outputs)?;
            let dependencies = paths(directory, &command.dependencies)?;

            let working_directory = command
                .working_directory
                .as_deref()
                .map(|value| {
                    resolve(directory, value)
                        .with_context(|| format!("Unsupported CMake working directory: {value}"))
                })
                .transpose()?;

            for output in &outputs {
                anyhow::ensure!(
                    generators.outputs.insert(output.clone()),
                    "Duplicate generated output: {}",
                    output.display()
                );
            }

            generators.commands.push(Generator {
                directory: directory.to_owned(),
                outputs,
                dependencies,
                command: command.command,
                working_directory,
            });
        }

        for mut target in targets(&parsed)? {
            target.dependencies = paths(directory, &target.dependencies)?
                .into_iter()
                .map(|path| {
                    path.to_str()
                        .map(str::to_owned)
                        .context("Invalid generated dependency path")
                })
                .collect::<Result<_>>()?;

            generators.targets.push(target);
        }
    }

    Ok(generators)
}

pub fn resolve_sources(packages: &mut Packages, outputs: &BTreeSet<PathBuf>) -> Result<()> {
    let mut headers = BTreeSet::new();

    for (package, targets) in packages.iter_mut() {
        for target in targets {
            for src in &mut target.srcs {
                if !src.starts_with("${") || !src.contains("_GENERATED_ROOT}/") {
                    continue;
                }

                let Some(path) = resolve(Path::new(package), src) else {
                    continue;
                };

                if !outputs.contains(&path) {
                    continue;
                }

                let directory = path
                    .parent()
                    .and_then(Path::to_str)
                    .context("Invalid generated source directory")?;

                let filename = path
                    .file_name()
                    .and_then(|name| name.to_str())
                    .context("Invalid generated source filename")?;

                *src = if directory == package {
                    format!(":{filename}")
                } else {
                    format!("//{directory}:{filename}")
                };

                let header = path.with_extension("h");

                if outputs.contains(&header) {
                    let dependency = format!("//{directory}:headers");

                    if !target.deps.contains(&dependency) {
                        target.deps.push(dependency);
                    }

                    headers.insert(header);
                }
            }
        }
    }

    for header in headers {
        let directory = header
            .parent()
            .and_then(Path::to_str)
            .context("Invalid generated header directory")?;

        let filename = header
            .file_name()
            .and_then(|name| name.to_str())
            .context("Invalid generated header filename")?;

        let target = packages
            .get_mut(directory)
            .and_then(|targets| {
                targets
                    .iter_mut()
                    .find(|target| target.rule == Rule::Library && target.name == "headers")
            })
            .with_context(|| format!("Missing //{directory}:headers"))?;

        if !target.headers.iter().any(|value| value == filename) {
            target.headers.push(filename.to_owned());
            target.headers.sort();
        }
    }

    Ok(())
}

pub fn commands(commands: &[Command]) -> Result<Vec<CustomCommand>> {
    let mut generators = Vec::new();

    for command in commands {
        if command.name != "add_custom_command" {
            continue;
        }

        let mut generator = CustomCommand::default();
        let mut section = "";

        for arg in &command.args {
            match arg.as_str() {
                "OUTPUT" | "DEPENDS" | "WORKING_DIRECTORY" | "COMMENT" => {
                    section = arg;
                }

                "COMMAND" => {
                    anyhow::ensure!(
                        generator.command.is_empty(),
                        "Multiple commands in CMake custom command"
                    );

                    section = arg;
                }

                "VERBATIM" => {}

                _ => match section {
                    "OUTPUT" => generator.outputs.push(arg.clone()),
                    "COMMAND" => generator.command.push(arg.clone()),
                    "DEPENDS" => generator.dependencies.push(arg.clone()),

                    "WORKING_DIRECTORY" => {
                        anyhow::ensure!(
                            generator.working_directory.is_none(),
                            "Multiple working directories in CMake custom command"
                        );

                        generator.working_directory = Some(arg.clone());
                    }

                    "COMMENT" => {}

                    _ => anyhow::bail!("Unexpected CMake custom command argument: {arg}"),
                },
            }
        }

        anyhow::ensure!(
            !generator.outputs.is_empty(),
            "Missing CMake custom command outputs"
        );

        anyhow::ensure!(
            !generator.command.is_empty(),
            "Missing CMake custom command"
        );

        generators.push(generator);
    }

    Ok(generators)
}

pub fn targets(commands: &[Command]) -> Result<Vec<CustomTarget>> {
    let mut targets = Vec::new();

    for command in commands {
        if command.name != "add_custom_target" {
            continue;
        }

        let Some((name, args)) = command.args.split_first() else {
            anyhow::bail!("Missing CMake custom target name");
        };

        let Some((first, dependencies)) = args.split_first() else {
            continue;
        };

        if first != "DEPENDS" {
            continue;
        }

        targets.push(CustomTarget {
            name: name.clone(),
            dependencies: dependencies.to_vec(),
        });
    }

    Ok(targets)
}

pub fn configured_sources(
    source: &Path,
    directory: &Path,
    commands: &[Command],
) -> Result<Vec<ConfiguredSource>> {
    let mut variables = BTreeMap::new();
    let mut inputs = BTreeMap::new();
    let mut templates = BTreeMap::new();
    let mut sources = Vec::new();

    for command in commands {
        match command.name.as_str() {
            "set" => {
                let [name, value] = command.args.as_slice() else {
                    continue;
                };

                if let Some(path) = resolve(directory, value) {
                    variables.insert(name.clone(), path);
                } else {
                    variables.remove(name);
                }
            }

            "file" => {
                let [operation, input, variable] = command.args.as_slice() else {
                    continue;
                };

                if operation != "READ" {
                    continue;
                }

                let path = input
                    .strip_prefix("${")
                    .and_then(|value| value.strip_suffix('}'))
                    .and_then(|name| variables.get(name))
                    .cloned()
                    .or_else(|| resolve(directory, input));

                if let Some(path) = path {
                    inputs.insert(variable.clone(), path);
                } else {
                    inputs.remove(variable);
                }
            }

            "configure_file" => {
                let [template, output, mode] = command.args.as_slice() else {
                    continue;
                };

                if mode != "@ONLY"
                    || !matches!(
                        Path::new(output).extension().and_then(|ext| ext.to_str()),
                        Some("c" | "cc" | "cpp" | "cxx")
                    )
                {
                    continue;
                }

                let template = resolve(directory, template)
                    .with_context(|| format!("Unsupported source template: {template}"))?;

                let output = resolve(directory, output)
                    .with_context(|| format!("Unsupported configured source: {output}"))?;

                let contents = fs::read_to_string(source.join(&template))
                    .with_context(|| format!("Failed to read {}", template.display()))?;

                let substitutions = inputs
                    .iter()
                    .filter(|(name, _)| contents.contains(&format!("@{name}@")))
                    .map(|(name, path)| (name.clone(), path.clone()))
                    .collect::<BTreeMap<_, _>>();

                anyhow::ensure!(
                    !substitutions.is_empty(),
                    "No file substitutions for {}",
                    template.display()
                );

                for path in substitutions.values() {
                    anyhow::ensure!(
                        source.join(path).is_file(),
                        "Missing substitution input: {}",
                        path.display()
                    );
                }

                anyhow::ensure!(
                    templates
                        .insert(output.clone(), (template, substitutions))
                        .is_none(),
                    "Duplicate configured source: {}",
                    output.display()
                );
            }

            "target_sources" => {
                let [target, visibility, files @ ..] = command.args.as_slice() else {
                    continue;
                };

                if visibility != "PRIVATE" {
                    continue;
                }

                let target = target.strip_suffix("_obj").unwrap_or(target);

                for file in files {
                    let Some(output) = resolve(directory, file) else {
                        continue;
                    };

                    let Some((template, substitutions)) = templates.get(&output) else {
                        continue;
                    };

                    sources.push(ConfiguredSource {
                        template: template.clone(),
                        output,
                        substitutions: substitutions.clone(),
                        target: target.to_owned(),
                    });
                }
            }

            _ => {}
        }
    }

    Ok(sources)
}
