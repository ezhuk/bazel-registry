use crate::buck::Target;
use crate::cmake::{self, Configure};
use anyhow::{Context, Result, ensure};
use serde::Deserialize;
use std::collections::{BTreeMap, BTreeSet};
use std::fmt::Write;
use std::path::{Path, PathBuf};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Mappings {
    #[serde(default)]
    pub exclude: Vec<PathBuf>,
    #[serde(default)]
    pub exclude_targets: BTreeSet<String>,
    pub rules: BTreeMap<String, String>,
    #[serde(default)]
    pub prefixes: BTreeMap<String, String>,
    #[serde(default)]
    pub deps: BTreeMap<String, String>,
    #[serde(default)]
    pub linkopts: BTreeMap<String, String>,
    #[serde(default)]
    pub overrides: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    #[serde(default)]
    pub select: Vec<String>,
    #[serde(default)]
    pub attributes: BTreeMap<String, BTreeMap<String, Vec<String>>>,
    #[serde(default)]
    pub configure: BTreeMap<String, Configure>,
}

fn write_list(out: &mut String, key: &str, values: &[&str]) -> Result<()> {
    match values {
        [] => {}
        [value] => writeln!(out, "    {key} = [{value:?}],")?,
        _ => {
            writeln!(out, "    {key} = [")?;
            for value in values {
                writeln!(out, "        {value:?},")?;
            }
            writeln!(out, "    ],")?;
        }
    }
    Ok(())
}

fn write_configure(out: &mut String, source: &Path, config: &Configure) -> Result<String> {
    let name = Path::new(&config.out)
        .file_stem()
        .and_then(|name| name.to_str())
        .context("Invalid configuration output")?;

    let package = config
        .src
        .parent()
        .and_then(|path| path.to_str())
        .context("Invalid template package")?;

    let file = config
        .src
        .file_name()
        .and_then(|name| name.to_str())
        .context("Invalid template filename")?;

    let defines: Vec<_> = config.defines.iter().map(String::as_str).collect();

    let undefines = cmake::undefines(source, config)?;
    let undefines: Vec<_> = undefines.iter().map(String::as_str).collect();

    writeln!(out, "\ncmake_configure_file(")?;
    writeln!(out, "    name = {name:?},")?;
    writeln!(out, "    src = \"//{package}:{file}\",")?;
    writeln!(out, "    out = {:?},", config.out)?;

    write_list(out, "defines", &defines)?;
    write_list(out, "undefines", &undefines)?;

    writeln!(out, ")")?;

    Ok(format!(":{name}"))
}

pub fn render(
    package: &str,
    targets: BTreeMap<&str, Target<'_>>,
    labels: &BTreeMap<String, String>,
    mappings: &Mappings,
    source: &Path,
    folly: bool,
) -> Result<String> {
    let prefix = format!("//{package}:");

    let configs: Vec<_> = mappings
        .configure
        .iter()
        .filter_map(|(label, config)| label.strip_prefix(&prefix).map(|name| (name, config)))
        .collect();

    let rules: BTreeSet<_> = targets.values().map(|t| t.rule).collect();

    let mut out = String::new();

    if !configs.is_empty() {
        writeln!(
            out,
            "load(\"@cmake_configure_file//:cmake_configure_file.bzl\", \"cmake_configure_file\")"
        )?;
    }

    out.push_str("load(\"@rules_cc//cc:defs.bzl\"");

    for rule in &rules {
        write!(out, ", {rule:?}")?;
    }

    writeln!(out, ")")?;

    if rules.contains("cc_library") {
        writeln!(
            out,
            "\npackage(default_visibility = [\"//visibility:public\"])"
        )?;
    }

    let mut generated = BTreeMap::new();

    for (name, config) in configs {
        ensure!(
            targets.contains_key(name),
            "Unknown configuration target {prefix}{name}"
        );

        let header = write_configure(&mut out, source, config)?;

        ensure!(
            !targets.contains_key(header.trim_start_matches(':'))
                && !generated.values().any(|value| value == &header),
            "Duplicate generated target {header} in //{package}"
        );

        generated.insert(name, header);
    }
    for (name, target) in targets {
        let mut srcs = target.srcs;
        let mut headers = target.headers;
        if let Some(header) = generated.get(name) {
            let config = &mappings.configure[&format!("{prefix}{name}")];
            let original = format!("//:{}", config.out);

            let entry = headers
                .iter_mut()
                .find(|value| **value == original.as_str())
                .with_context(|| format!("Missing header {original} in {prefix}{name}"))?;

            *entry = header.as_str();
        }
        if target.rule != "cc_library" {
            srcs.append(&mut headers);
        }
        srcs.sort_unstable();
        srcs.dedup();
        headers.sort_unstable();
        headers.dedup();
        let (textual, hdrs): (Vec<_>, Vec<_>) = headers
            .into_iter()
            .partition(|h| h.ends_with("-inl.h") || h.ends_with(".inc"));

        let mut deps = BTreeSet::new();
        let mut linkopts = target.linker_flags;
        let overrides = mappings.overrides.get(&format!("{prefix}{name}"));
        for dep in target.deps {
            if let Some(mapped) = overrides.and_then(|overrides| overrides.get(dep)) {
                deps.extend(mapped.iter().cloned());
                continue;
            }
            if let Some(mapped) = mappings.deps.get(dep) {
                deps.insert(mapped.clone());
                continue;
            }
            if let Some(flag) = mappings.linkopts.get(dep) {
                if !linkopts.contains(&flag.as_str()) {
                    linkopts.push(flag.as_str());
                }
                continue;
            }

            let rewritten = mappings
                .prefixes
                .iter()
                .filter(|(from, _)| dep.starts_with(from.as_str()))
                .max_by_key(|(from, _)| from.len())
                .map(|(from, to)| format!("{to}{}", &dep[from.len()..]));

            let dep = rewritten.as_deref().unwrap_or(dep);

            if dep.starts_with('@') {
                deps.insert(dep.to_owned());
                continue;
            }

            let full = if dep.starts_with(':') {
                format!("//{package}{dep}")
            } else if dep.starts_with("//") {
                dep.to_owned()
            } else {
                eprintln!("{prefix}{name}: omitted unmapped dependency {dep}");
                continue;
            };

            let Some(label) = labels.get(&full) else {
                eprintln!("{prefix}{name}: unresolved dependency {full}");
                deps.insert(dep.to_owned());
                continue;
            };

            deps.insert(match label.strip_prefix(&prefix) {
                Some(local) => format!(":{local}"),
                None => label.clone(),
            });
        }
        if folly
            && target.rule == "cc_test"
            && !target.has_test_main
            && deps.contains("//folly/portability:gtest")
        {
            let main = "//folly/test/common:test_main";
            if !labels.contains_key(main) {
                eprintln!("{prefix}{name}: unresolved dependency {main}");
            }
            deps.insert(main.to_owned());
        }

        writeln!(out, "\n{}(", target.rule)?;
        writeln!(out, "    name = {name:?},")?;
        write_list(&mut out, "srcs", &srcs)?;
        write_list(&mut out, "hdrs", &hdrs)?;
        write_list(&mut out, "copts", &target.compiler_flags)?;
        write_list(&mut out, "defines", &target.defines)?;
        if !package.is_empty() && (!hdrs.is_empty() || !textual.is_empty()) {
            writeln!(out, "    include_prefix = {package:?},")?;
        }
        write_list(&mut out, "linkopts", &linkopts)?;
        write_list(&mut out, "textual_hdrs", &textual)?;
        let mut deps: Vec<_> = deps.iter().map(String::as_str).collect();

        deps.sort_unstable_by_key(|&dep| {
            let (package, target) = dep.split_once(':').unwrap_or((dep, ""));
            (package, target)
        });

        write_list(&mut out, "deps", &deps)?;
        if target.link_whole && target.rule == "cc_library" {
            writeln!(out, "    alwayslink = True,")?;
        }
        writeln!(out, ")")?;
    }
    Ok(out)
}
