use crate::cmake::Header;
use crate::config::{Config, License};
use crate::generate::{ConfiguredSource, Generator, Generators};
use crate::include::Sources;
use crate::target::{self, Rule, Target};
use anyhow::{Context, Result};
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::fs;
use std::path::{Component, Path, PathBuf};

pub type Packages = BTreeMap<PathBuf, Package>;

#[derive(Debug, Default)]
pub struct Package {
    loads: BTreeMap<String, BTreeSet<String>>,
    exports: BTreeMap<String, BTreeSet<String>>,
    generated: BTreeMap<String, String>,
    license: Option<String>,
    rules: Vec<String>,
    test_env: BTreeMap<String, BTreeMap<String, String>>,
}

impl Package {
    pub fn load(&mut self, source: &str, symbol: &str) {
        self.loads
            .entry(source.to_owned())
            .or_default()
            .insert(symbol.to_owned());
    }

    pub fn export(&mut self, file: &str) {
        self.exports.entry(file.to_owned()).or_default().clear();
    }

    pub fn export_to(&mut self, file: &str, package: &Path) {
        let visibility = format!("//{}:__pkg__", package.display());

        self.exports
            .entry(file.to_owned())
            .and_modify(|packages| {
                if !packages.is_empty() {
                    packages.insert(visibility.clone());
                }
            })
            .or_insert_with(|| BTreeSet::from([visibility]));
    }

    pub fn license(&mut self, license: &License) {
        self.load("@rules_license//rules:license.bzl", "license");

        let kinds = license
            .kinds
            .iter()
            .map(|kind| format!("\"@rules_license//licenses/spdx:{kind}\""))
            .collect::<Vec<_>>()
            .join(", ");

        self.license = Some(format!(
            r#"license(
    name = "license",
    license_kinds = [{kinds}],
    license_text = "{}",
)"#,
            license.text.display()
        ));
    }

    pub fn rule(&mut self, contents: String) {
        self.rules.push(contents);
    }

    pub fn render(&self) -> String {
        let mut output = String::new();

        for (source, symbols) in &self.loads {
            write!(output, "load(\"{source}\"").unwrap();

            for symbol in symbols {
                write!(output, ", \"{symbol}\"").unwrap();
            }

            writeln!(output, ")").unwrap();
        }

        let mut attributes = Vec::new();

        if self.license.is_some() {
            attributes.push(r#"default_applicable_licenses = [":license"]"#);
        }

        if !self.rules.is_empty() {
            attributes.push(r#"default_visibility = ["//visibility:public"]"#);
        }

        if !attributes.is_empty() {
            if !output.is_empty() {
                output.push('\n');
            }

            if attributes.len() == 1 {
                writeln!(output, "package({})", attributes[0]).unwrap();
            } else {
                output.push_str("package(\n");

                for attribute in attributes {
                    writeln!(output, "    {attribute},").unwrap();
                }

                output.push_str(")\n");
            }
        }

        if let Some(license) = &self.license {
            writeln!(output, "\n{license}").unwrap();
        }

        let mut exports = BTreeMap::<&BTreeSet<String>, Vec<&str>>::new();

        for (file, visibility) in &self.exports {
            exports.entry(visibility).or_default().push(file);
        }

        for (visibility, files) in exports {
            if !output.is_empty() {
                output.push('\n');
            }

            output.push_str("exports_files(\n    [\n");

            for file in files {
                writeln!(output, "        \"{file}\",").unwrap();
            }

            output.push_str("    ],\n");

            output.push_str(&string_list(
                "visibility",
                visibility.iter().map(String::as_str),
            ));

            output.push_str(")\n");
        }

        for rule in &self.rules {
            writeln!(output, "\n{}", rule.trim_end()).unwrap();
        }

        output
    }
}

pub fn module(name: &str, release: &str, config: &Config) -> String {
    let mut output = format!("module(\n    name = \"{name}\",\n    version = \"{release}\",\n)\n");

    if !config.dependencies.is_empty() {
        output.push('\n');
    }

    for (name, dependency) in &config.dependencies {
        writeln!(
            output,
            "bazel_dep(name = \"{name}\", version = \"{}\")",
            dependency.version()
        )
        .unwrap();
    }

    output
}

fn string_list<'a>(name: &str, values: impl IntoIterator<Item = &'a str>) -> String {
    let mut values = values.into_iter().peekable();

    let Some(first) = values.next() else {
        return String::new();
    };

    let first = serde_json::to_string(first).unwrap();

    if values.peek().is_none() {
        return format!("    {name} = [{first}],\n");
    }

    let mut output = format!("    {name} = [\n        {first},\n");

    for value in values {
        writeln!(output, "        {},", serde_json::to_string(value).unwrap()).unwrap();
    }

    output.push_str("    ],\n");

    output
}

pub fn configure(packages: &mut Packages, header: &Header) -> Result<()> {
    let template_dir = header
        .template
        .parent()
        .context("Invalid template directory")?;

    let template = header
        .template
        .file_name()
        .and_then(|name| name.to_str())
        .context("Invalid template filename")?;

    let output_dir = header.output.parent().context("Invalid output directory")?;

    let output = header
        .output
        .file_name()
        .and_then(|name| name.to_str())
        .context("Invalid output filename")?;

    let name = header
        .output
        .file_stem()
        .and_then(|name| name.to_str())
        .context("Invalid configuration rule name")?;

    if template_dir != output_dir {
        packages
            .entry(template_dir.to_owned())
            .or_default()
            .export(template);
    }

    let package = packages.entry(output_dir.to_owned()).or_default();

    package
        .generated
        .insert(output.to_owned(), format!(":{name}"));

    package.load(
        "@cmake_configure_file//:cmake_configure_file.bzl",
        "cmake_configure_file",
    );

    let src = if template_dir == output_dir {
        template.to_owned()
    } else {
        format!("//{}:{template}", template_dir.display())
    };

    let mut rule = format!(
        r#"cmake_configure_file(
    name = "{name}",
    src = "{src}",
    out = "{output}",
"#
    );

    rule.push_str(&string_list(
        "defines",
        header.defines.iter().map(String::as_str),
    ));

    rule.push_str(&string_list(
        "undefines",
        header.undefines.iter().map(String::as_str),
    ));

    rule.push(')');

    package.rule(rule);

    Ok(())
}

pub fn header_script(
    builds: &mut Packages,
    packages: &mut target::Packages,
    generator: &Generator,
) -> Result<()> {
    let Some(script) = generator.header_script() else {
        return Ok(());
    };

    let directory = &generator.directory;
    let output = &generator.outputs[0];

    let package = directory.to_str().context("Invalid generator directory")?;

    let relative = output
        .strip_prefix(directory)?
        .to_str()
        .context("Invalid generated header path")?;

    let script = script
        .strip_prefix(directory)?
        .to_str()
        .context("Invalid generator script path")?;

    let name = output
        .file_stem()
        .and_then(|stem| stem.to_str())
        .context("Invalid generator name")?;

    let name = format!("gen_{name}");

    let targets = packages
        .get_mut(package)
        .with_context(|| format!("Missing generator package //{package}"))?;

    anyhow::ensure!(
        !targets.iter().any(|target| target.name == name),
        "Conflicting generator //{package}:{name}"
    );

    let headers = targets
        .iter_mut()
        .find(|target| target.rule == Rule::Library && target.name == "headers")
        .with_context(|| format!("Missing //{package}:headers"))?;

    if !headers.headers.iter().any(|header| header == relative) {
        headers.headers.push(relative.to_owned());
        headers.headers.sort();
    }

    let mut srcs = Vec::new();

    for dependency in &generator.dependencies {
        let dependency = dependency
            .strip_prefix(directory)?
            .to_str()
            .context("Invalid generator dependency")?;

        if dependency != script {
            srcs.push(dependency);
        }
    }

    let build = builds.entry(directory.clone()).or_default();

    anyhow::ensure!(
        !build.generated.contains_key(relative),
        "Duplicate generated header: {relative}"
    );

    build
        .generated
        .insert(relative.to_owned(), format!(":{name}"));

    let root = std::iter::repeat_n("..", directory.components().count())
        .collect::<Vec<_>>()
        .join("/");

    let root = if root.is_empty() {
        "$(RULEDIR)".to_owned()
    } else {
        format!("$(RULEDIR)/{root}")
    };

    let cmd = format!(r#"bash "$(execpath {script})" "{root}""#);

    let mut rule = format!("genrule(\n    name = \"{name}\",\n");

    rule.push_str(&string_list("srcs", srcs));
    rule.push_str(&string_list("outs", [relative]));

    writeln!(rule, "    cmd = {},", serde_json::to_string(&cmd)?)?;

    rule.push_str(&string_list("tools", [script]));
    rule.push(')');

    build.rule(rule);

    Ok(())
}

pub fn perfect_hash_script(
    builds: &mut Packages,
    packages: &target::Packages,
    generator: &Generator,
) -> Result<()> {
    let Some(script) = generator.perfect_hash_script() else {
        return Ok(());
    };

    let output = &generator.outputs[0];

    let directory = output
        .parent()
        .context("Invalid perfect hash output directory")?;

    let package = directory.to_str().context("Invalid perfect hash package")?;

    anyhow::ensure!(
        packages.contains_key(package),
        "Missing perfect hash package //{package}"
    );

    let stem = output
        .file_stem()
        .and_then(|stem| stem.to_str())
        .context("Invalid perfect hash name")?;

    let name = format!("gen_{stem}");

    anyhow::ensure!(
        !packages[package].iter().any(|target| target.name == name),
        "Conflicting generator //{package}:{name}"
    );

    let script_name = script
        .file_name()
        .and_then(|name| name.to_str())
        .context("Invalid perfect hash script")?;

    let input = format!("{stem}.txt");

    let mut srcs = Vec::new();

    for dependency in &generator.dependencies {
        if dependency == &script {
            continue;
        }

        let owner = owner(builds, dependency)
            .with_context(|| format!("Missing package for {}", dependency.display()))?
            .to_owned();

        let relative = dependency
            .strip_prefix(&owner)?
            .to_str()
            .context("Invalid perfect hash dependency")?;

        if owner == directory {
            srcs.push(relative.to_owned());
        } else {
            builds
                .get_mut(&owner)
                .unwrap()
                .export_to(relative, directory);

            srcs.push(format!("//{}:{relative}", owner.display()));
        }
    }

    let outs = generator
        .outputs
        .iter()
        .map(|output| {
            output
                .strip_prefix(directory)?
                .to_str()
                .context("Invalid perfect hash output")
        })
        .collect::<Result<Vec<_>>>()?;

    let cmd = format!(
        r#"script="$(execpath {script_name})" && bash "$$script" "$(execpath {input})" "$${{script%/{package}/{script_name}}}" "$(RULEDIR)" "$(execpath @gperf//:gperf)""#
    );

    let mut rule = format!("genrule(\n    name = \"{name}\",\n");

    rule.push_str(&string_list("srcs", srcs.iter().map(String::as_str)));

    rule.push_str(&string_list("outs", outs));
    writeln!(rule, "    cmd = {},", serde_json::to_string(&cmd)?)?;

    rule.push_str(&string_list("tools", [script_name, "@gperf//:gperf"]));

    rule.push(')');

    builds.get_mut(directory).unwrap().rule(rule);

    Ok(())
}

pub fn trace_constants(builds: &mut Packages, generator: &Generator) -> Result<()> {
    let Some(trace) = generator.trace_constants() else {
        return Ok(());
    };

    let package = builds.get_mut(&trace.directory).with_context(|| {
        format!(
            "Missing trace constants package //{}",
            trace.directory.display()
        )
    })?;

    let tool = Path::new(&trace.script)
        .file_stem()
        .and_then(|stem| stem.to_str())
        .context("Invalid trace constants script")?;

    package.load("@rules_python//python:defs.bzl", "py_binary");

    package.rule(format!(
        r#"py_binary(
    name = "{tool}",
    srcs = ["{}"],
)"#,
        trace.script
    ));

    let inputs = trace
        .inputs
        .iter()
        .map(|input| format!("$(execpath {input})"))
        .collect::<Vec<_>>()
        .join(",");

    let outputs = generator
        .outputs
        .iter()
        .map(|output| {
            output
                .strip_prefix(&trace.directory)?
                .to_str()
                .context("Invalid trace constants output")
        })
        .collect::<Result<Vec<_>>>()?;

    let cmd = format!(
        "\"$(execpath :{tool})\" \
         --output_type=cpp \
         --input_files=\"{inputs}\" \
         --output_scope={} \
         --header_path={} \
         --install_dir=\"$(RULEDIR)\" \
         --fbcode_dir=.",
        trace.scope, trace.header_path
    );

    let mut rule = format!("genrule(\n    name = \"{tool}_cpp\",\n");

    rule.push_str(&string_list(
        "srcs",
        trace.inputs.iter().map(String::as_str),
    ));

    rule.push_str(&string_list("outs", outputs));

    writeln!(rule, "    cmd = {},", serde_json::to_string(&cmd)?)?;
    writeln!(rule, "    tools = [\":{tool}\"],")?;

    rule.push(')');

    package.rule(rule);

    Ok(())
}

pub fn configured_source(
    builds: &mut Packages,
    packages: &mut target::Packages,
    source: &ConfiguredSource,
) -> Result<()> {
    let directory = source
        .output
        .parent()
        .context("Invalid configured source directory")?;

    let package = directory
        .to_str()
        .context("Invalid configured source package")?;

    let output = source
        .output
        .file_name()
        .and_then(|name| name.to_str())
        .context("Invalid configured source filename")?;

    let stem = source
        .output
        .file_stem()
        .and_then(|stem| stem.to_str())
        .context("Invalid configured source stem")?;

    let name = format!("gen_{stem}");

    let template = source
        .template
        .strip_prefix(directory)?
        .to_str()
        .context("Invalid configured source template")?;

    let targets = packages
        .get_mut(package)
        .with_context(|| format!("Missing package //{package}"))?;

    anyhow::ensure!(
        !targets.iter().any(|target| target.name == name),
        "Conflicting generator //{package}:{name}"
    );

    let target = targets
        .iter_mut()
        .find(|target| target.name == source.target)
        .with_context(|| format!("Missing configured source target: {}", source.target))?;

    let mut srcs = vec![template.to_owned()];

    let mut args = vec![format!("\"$(execpath {template})\"")];

    for (variable, path) in &source.substitutions {
        anyhow::ensure!(
            !variable.is_empty()
                && variable
                    .bytes()
                    .all(|byte| { byte.is_ascii_alphanumeric() || byte == b'_' }),
            "Invalid substitution variable: {variable}"
        );

        let owner = owner(builds, path)
            .with_context(|| format!("Missing package for {}", path.display()))?
            .to_owned();

        let relative = path
            .strip_prefix(&owner)?
            .to_str()
            .context("Invalid substitution input")?;

        let label = if owner == directory {
            relative.to_owned()
        } else {
            builds
                .get_mut(&owner)
                .unwrap()
                .export_to(relative, directory);

            format!("//{}:{relative}", owner.display())
        };

        args.push(variable.clone());
        args.push(format!("\"$(execpath {label})\""));

        if !srcs.contains(&label) {
            srcs.push(label);
        }
    }

    let script = concat!(
        "use strict; ",
        "use warnings FATAL => \"all\"; ",
        "my $$text = <>; ",
        "my %values; ",
        "while (@ARGV) { ",
        "my $$key = shift; ",
        "$$values{$$key} = <> // \"\"; ",
        "} ",
        r#"$$text =~ s{\@([A-Za-z0-9_]+)\@}{$$values{$$1} // die "Unknown variable: $$1"}ge; "#,
        "print $$text;"
    );

    let cmd = format!("perl -0777 -e '{script}' {} > \"$@\"", args.join(" "));

    let mut rule = format!("genrule(\n    name = \"{name}\",\n");

    rule.push_str(&string_list("srcs", srcs.iter().map(String::as_str)));

    rule.push_str(&string_list("outs", [output]));

    writeln!(rule, "    cmd = {},", serde_json::to_string(&cmd)?)?;

    rule.push(')');

    let build = builds
        .get_mut(directory)
        .context("Missing configured source build")?;

    anyhow::ensure!(
        !build.generated.contains_key(output),
        "Duplicate generated source: {output}"
    );

    build
        .generated
        .insert(output.to_owned(), format!(":{name}"));

    build.rule(rule);

    if !target.srcs.iter().any(|src| src == output) {
        target.srcs.push(output.to_owned());
    }

    Ok(())
}

fn normalize_path(path: &Path) -> Result<PathBuf> {
    let mut normalized = PathBuf::new();

    for component in path.components() {
        match component {
            Component::Normal(name) => normalized.push(name),
            Component::CurDir => {}
            Component::ParentDir => {
                anyhow::ensure!(
                    normalized.pop(),
                    "Path escapes repository: {}",
                    path.display()
                );
            }
            Component::RootDir | Component::Prefix(_) => {
                anyhow::bail!("Expected repository-relative path: {}", path.display());
            }
        }
    }

    Ok(normalized)
}

pub fn owner<'a>(packages: &'a Packages, path: &Path) -> Option<&'a Path> {
    path.parent()?.ancestors().find_map(|directory| {
        packages
            .get_key_value(directory)
            .map(|(package, _)| package.as_path())
    })
}

pub fn file(packages: &mut Packages, package: &Path, file: &str) -> Result<String> {
    let name = file
        .strip_prefix("//:")
        .or_else(|| file.strip_prefix(':'))
        .unwrap_or(file);

    if let Some(label) = packages
        .get(package)
        .and_then(|package| package.generated.get(name))
    {
        return Ok(label.clone());
    }

    if file.starts_with([':', '@']) || file.starts_with("//") {
        return Ok(file.to_owned());
    }

    let path = crate::cmake::repository_source(file)
        .map(Path::to_path_buf)
        .unwrap_or_else(|| package.join(file));

    let path = normalize_path(&path)?;

    let directory = owner(packages, &path)
        .with_context(|| format!("Missing package for {}", path.display()))?;

    if directory == package {
        return Ok(path
            .strip_prefix(package)?
            .to_str()
            .context("Invalid source filename")?
            .to_owned());
    }

    let directory = directory.to_owned();

    let relative = path
        .strip_prefix(&directory)?
        .to_str()
        .context("Invalid source filename")?;

    packages
        .get_mut(&directory)
        .unwrap()
        .export_to(relative, package);

    Ok(format!("//{}:{relative}", directory.display()))
}

pub(crate) fn render(
    packages: &mut target::Packages,
    license: &License,
    headers: &[Header],
    generators: &Generators,
    test_sources: Option<&mut Sources<'_>>,
) -> Result<Packages> {
    let mut builds = Packages::new();

    builds.entry(PathBuf::new()).or_default().license(license);

    register_packages(&mut builds, packages);

    for header in headers {
        configure(&mut builds, header)?;
    }

    for generator in &generators.commands {
        header_script(&mut builds, packages, generator)?;
        perfect_hash_script(&mut builds, packages, generator)?;
        trace_constants(&mut builds, generator)?;
    }

    for source in &generators.configured {
        configured_source(&mut builds, packages, source)?;
    }

    if let Some(sources) = test_sources {
        test_resources(sources, packages, &mut builds)?;
    }
    render_targets(&mut builds, packages)?;

    Ok(builds)
}

fn register_packages(builds: &mut Packages, packages: &target::Packages) {
    for directory in packages.keys() {
        builds.entry(PathBuf::from(directory)).or_default();
    }
}

pub fn targets(builds: &mut Packages, packages: &target::Packages) -> Result<()> {
    register_packages(builds, packages);
    render_targets(builds, packages)
}

fn render_targets(builds: &mut Packages, packages: &target::Packages) -> Result<()> {
    for (directory, targets) in packages {
        let directory = Path::new(directory);

        for target in targets {
            render_target(builds, directory, target)?;
        }
    }

    Ok(())
}

fn render_target(builds: &mut Packages, directory: &Path, target: &Target) -> Result<()> {
    let kind = match target.rule {
        Rule::Library => "cc_library",
        Rule::Binary => "cc_binary",
        Rule::Test => "cc_test",
        Rule::Filegroup => "filegroup",
    };

    let mut srcs = Vec::new();
    let mut hdrs = Vec::new();
    let mut textual_hdrs = Vec::new();

    for src in &target.srcs {
        srcs.push(file(builds, directory, src)?);
    }

    for header in &target.headers {
        let label = file(builds, directory, header)?;

        if target.rule != Rule::Library {
            srcs.push(label);
        } else if header.ends_with("-inl.h") {
            textual_hdrs.push(label);
        } else {
            hdrs.push(label);
        }
    }

    let deps = dependencies(directory, &target.deps);

    let mut rule = format!("{kind}(\n    name = \"{}\",\n", target.name);

    if let Some(patterns) = &target.srcs_glob {
        let patterns = serde_json::to_string(patterns)?;

        if srcs.is_empty() {
            writeln!(rule, "    srcs = glob({patterns}),")?;
        } else {
            let files = serde_json::to_string(&srcs)?;
            writeln!(rule, "    srcs = glob({patterns}) + {files},")?;
        }
    } else {
        rule.push_str(&string_list("srcs", srcs.iter().map(String::as_str)));
    }
    if target.rule == Rule::Filegroup {
        rule.push(')');

        builds.get_mut(directory).unwrap().rule(rule);

        return Ok(());
    }
    rule.push_str(&string_list("hdrs", hdrs.iter().map(String::as_str)));

    rule.push_str(&compiler_flags(&target.compiler_flags));
    rule.push_str(&string_list("data", target.data.iter().map(String::as_str)));

    if (!hdrs.is_empty() || !textual_hdrs.is_empty()) && !directory.as_os_str().is_empty() {
        writeln!(rule, "    include_prefix = \"{}\",", directory.display()).unwrap();
    }

    if target.rule == Rule::Test
        && let Some(env) = builds[directory].test_env.get(&target.name)
    {
        writeln!(rule, "    env = {},", serde_json::to_string(env)?)?;
    }

    rule.push_str(&resource_defines(&target.resource_dirs)?);

    if target.rule != Rule::Library && !target.headers.is_empty() {
        let root = if directory.as_os_str().is_empty() {
            PathBuf::from(".")
        } else {
            directory.components().map(|_| "..").collect()
        };

        writeln!(rule, "    local_includes = [\"{}\"],", root.display()).unwrap();
    }

    rule.push_str(&string_list(
        "linkopts",
        target.linker_flags.iter().map(String::as_str),
    ));

    rule.push_str(&string_list(
        "textual_hdrs",
        textual_hdrs.iter().map(String::as_str),
    ));

    rule.push_str(&string_list("deps", deps.iter().map(String::as_str)));

    if target.rule == Rule::Library && target.link_whole {
        rule.push_str("    alwayslink = True,\n");
    }

    rule.push(')');

    let package = builds.get_mut(directory).unwrap();

    package.load("@rules_cc//cc:defs.bzl", kind);
    package.rule(rule);

    Ok(())
}

fn dependencies(directory: &Path, deps: &[String]) -> Vec<String> {
    let prefix = format!("//{}:", directory.display());

    let mut deps: Vec<_> = deps
        .iter()
        .filter(|dep| !dep.starts_with("//third-party/"))
        .map(|dep| {
            if let Some(name) = dep.strip_prefix(&prefix) {
                format!(":{name}")
            } else {
                dep.clone()
            }
        })
        .collect();

    deps.sort_unstable_by(|a, b| {
        let rank = |label: &str| match label.as_bytes().first() {
            Some(b':') => 0,
            Some(b'/') => 1,
            _ => 2,
        };

        rank(a).cmp(&rank(b)).then_with(|| a.cmp(b))
    });

    deps.dedup();
    deps
}

fn compiler_flags(flags: &[String]) -> String {
    let flags: Vec<_> = flags
        .iter()
        .map(|flag| flag.replace('\\', "\\\\").replace('"', "\\\""))
        .collect();

    string_list("copts", flags.iter().map(String::as_str))
}

fn resource_defines(dirs: &BTreeMap<String, String>) -> Result<String> {
    if dirs.is_empty() {
        return Ok(String::new());
    }

    let mut output = String::from("    local_defines = [\n");

    for (name, label) in dirs {
        let (_, path) = label.split_once("//").context("Invalid resource label")?;

        let (directory, _) = path.split_once(':').context("Invalid resource target")?;

        let define = format!("'{name}=\"../{{}}/{directory}\"'");
        let define = serde_json::to_string(&define)?;
        let label = serde_json::to_string(label)?;

        writeln!(
            output,
            "        {define}.format(package_relative_label({label}).repo_name),"
        )?;
    }

    output.push_str("    ],\n");

    Ok(output)
}

fn safe_fixture_path(path: &str) -> bool {
    !path.is_empty()
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn collect_files(
    root: &Path,
    dir: &Path,
    files: &mut BTreeMap<String, String>,
    package: &str,
    name: &str,
) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ty = entry.file_type()?;
        if ty.is_dir() {
            collect_files(root, &path, files, package, name)?;
        } else if ty.is_file()
            && matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("json" | "pem" | "key" | "crt" | "der")
            )
        {
            let file = path
                .strip_prefix(root)?
                .to_str()
                .context("Invalid fixture path")?;
            anyhow::ensure!(safe_fixture_path(file), "Invalid fixture path: {file}");
            files.insert(
                format!("{package}/{file}"),
                format!("{name}.fixtures/{file}"),
            );
        }
    }
    Ok(())
}

fn fixture_rule(package: &str, name: &str, files: &BTreeMap<String, String>) -> Result<String> {
    anyhow::ensure!(
        safe_fixture_path(name) && safe_fixture_path(package),
        "Invalid fixture target"
    );
    let manifest = format!("{name}.resources.json");
    let mut srcs = Vec::new();
    let mut outs = vec![manifest.clone()];
    let mut commands = Vec::new();
    for (key, dest) in files {
        let src = key
            .strip_prefix(package)
            .and_then(|s| s.strip_prefix('/'))
            .context("Invalid fixture key")?;
        srcs.push(src);
        outs.push(dest.clone());
        let parent = Path::new(dest)
            .parent()
            .context("Invalid fixture directory")?;
        commands.push(format!(r#"mkdir -p "$(RULEDIR)/{}""#, parent.display()));
        commands.push(format!(r#"cp "$(location {src})" "$(RULEDIR)/{dest}""#));
    }
    commands.push(format!(
        r#"printf '%s' '{}' > "$(RULEDIR)/{manifest}""#,
        serde_json::to_string(files)?
    ));
    Ok(format!(
        "genrule(\n    name = \"{name}_fixtures\",\n    testonly = True,\n    srcs = {},\n    outs = {},\n    cmd = {},\n)",
        serde_json::to_string(&srcs)?,
        serde_json::to_string(&outs)?,
        serde_json::to_string(&commands.join(" && "))?
    ))
}

fn test_resources(
    sources: &mut Sources<'_>,
    packages: &mut target::Packages,
    builds: &mut Packages,
) -> Result<()> {
    for (package, targets) in packages {
        if !matches!(package.rsplit('/').next(), Some("test" | "tests")) {
            continue;
        }
        let root = sources.root.join(package);
        let prefix = format!("{package}/");
        for test in targets.iter_mut().filter(|t| t.rule == Rule::Test) {
            let mut files = BTreeMap::new();
            for src in &test.srcs {
                if !safe_fixture_path(src) || !src.ends_with(".cpp") {
                    continue;
                }
                let path = Path::new(package).join(src);
                if !sources.root.join(&path).is_file() {
                    continue;
                }
                let inputs = sources.get(path)?;
                for (var, file) in &inputs.env {
                    if safe_fixture_path(file) && root.join(file).is_file() {
                        if !test.data.contains(file) {
                            test.data.push(file.clone());
                        }
                        builds
                            .get_mut(Path::new(package))
                            .unwrap()
                            .test_env
                            .entry(test.name.clone())
                            .or_default()
                            .insert(var.clone(), format!("$(rootpath {file})"));
                    }
                }
                for literal in &inputs.resources {
                    let Some(relative) = literal.strip_prefix(&prefix) else {
                        continue;
                    };
                    if !safe_fixture_path(relative) {
                        continue;
                    }
                    let path = root.join(relative);
                    let dir = if path.is_dir() {
                        path.as_path()
                    } else if path.is_file() {
                        path.parent().unwrap()
                    } else {
                        continue;
                    };
                    if dir != root {
                        collect_files(&root, dir, &mut files, package, &test.name)?;
                    }
                }
            }
            if !files.is_empty() {
                builds
                    .get_mut(Path::new(package))
                    .unwrap()
                    .rule(fixture_rule(package, &test.name, &files)?);
                test.data.push(format!(":{}_fixtures", test.name));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn collects_nested_fixtures_and_certificate_environment() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let package = "example/test";
        let root = tmp.path().join(package);
        fs::create_dir_all(root.join("fixtures/sub"))?;
        fs::write(root.join("fixtures/sub/data.json"), "[]")?;
        fs::write(root.join("cert.pem"), "fixture")?;
        fs::write(
            root.join("Test.cpp"),
            r#"
            setenv("CERT", (kTestDir + "cert.pem").c_str(), 0);
            auto path = folly::test::find_resource("example/test/fixtures/");
        "#,
        )?;
        let mut test = Target::new(Rule::Test, "Example");
        test.srcs.push("Test.cpp".to_owned());
        let mut packages = target::Packages::from([(package.to_owned(), vec![test])]);
        let mut builds = Packages::new();
        builds.entry(PathBuf::from(package)).or_default();
        test_resources(&mut Sources::new(tmp.path()), &mut packages, &mut builds)?;
        let build = &builds[Path::new(package)];
        assert_eq!(build.test_env["Example"]["CERT"], "$(rootpath cert.pem)");
        assert!(build.render().contains("Example.resources.json"));
        assert!(
            build
                .render()
                .contains("Example.fixtures/fixtures/sub/data.json")
        );
        assert_eq!(packages[package][0].data, ["cert.pem", ":Example_fixtures"]);
        Ok(())
    }
}
