use anyhow::{Context, Result, ensure};
use clap::{Parser, ValueEnum};
use meta::bazel::{self, Mappings};
use meta::buck;
use meta::fs::find_files;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::PathBuf;

#[derive(Clone, Debug, ValueEnum)]
enum Module {
    Fizz,
    Folly,
    Mvfst,
    Proxygen,
    Wangle,
}

#[derive(Parser)]
struct Args {
    /// Bazel module name.
    #[arg(value_enum)]
    module: Module,

    /// Path to the configuration file.
    #[arg(long)]
    config: Option<PathBuf>,

    /// Upstream source directory.
    #[arg(long)]
    source: PathBuf,

    /// New directory for the generated overlay.
    #[arg(long)]
    output: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();
    ensure!(
        !args.output.try_exists()?,
        "Output directory already exists"
    );

    let config = match args.config {
        Some(path) => fs::read_to_string(&path).with_context(|| path.display().to_string())?,
        None => include_str!("../config.json").to_owned(),
    };
    let mappings: Mappings = serde_json::from_str(&config)?;
    for rule in mappings.rules.values() {
        ensure!(
            matches!(rule.as_str(), "cc_library" | "cc_binary" | "cc_test"),
            "Unsupported Bazel rule: {rule}"
        );
    }

    let excluded: Vec<_> = mappings
        .exclude
        .iter()
        .map(|path| args.source.join(path))
        .collect();

    let files = find_files(&args.source, |path| {
        path.file_name().is_some_and(|name| name == "BUCK")
            && !excluded.iter().any(|dir| path.starts_with(dir))
    })?;

    let mut modules = Vec::new();
    for file in &files {
        match buck::parse(file) {
            Ok(ast) => {
                let package = file
                    .strip_prefix(&args.source)?
                    .parent()
                    .context("Invalid BUCK path")?;
                modules.push((package.to_str().context("Non-UTF-8 package")?, ast));
            }
            Err(err) => eprintln!("Skipping {}: {err}", file.display()),
        }
    }

    let mut labels = BTreeMap::new();
    let mut packages = BTreeMap::new();
    let mut skipped = BTreeSet::new();
    for (package, ast) in &modules {
        let mut targets = BTreeMap::new();
        for mut target in buck::targets(
            ast,
            package,
            &mappings.select,
            &mappings.attributes,
            |rule, name| {
                if !mappings.rules.contains_key(rule) {
                    skipped.insert(rule.to_owned());
                    return false;
                }

                !mappings
                    .exclude_targets
                    .contains(&format!("//{package}:{name}"))
            },
        ) {
            target.rule = &mappings.rules[target.rule];
            let name = target.name.rsplit('/').next().unwrap();
            ensure!(!name.is_empty(), "Empty target name in //{package}");
            labels.insert(
                format!("//{package}:{}", target.name),
                format!("//{package}:{name}"),
            );
            ensure!(
                targets.insert(name, target).is_none(),
                "Duplicate target after normalization: //{package}:{name}"
            );
        }
        if !targets.is_empty() {
            packages.insert(*package, targets);
        }
    }

    ensure!(!packages.is_empty(), "No supported C++ targets found");
    let count = packages.len();
    for (package, targets) in packages {
        let content = bazel::render(
            package,
            targets,
            &labels,
            &mappings,
            matches!(args.module, Module::Folly),
        )?;
        let dir = args.output.join(package);
        fs::create_dir_all(&dir)?;
        fs::write(dir.join("BUILD.bazel"), content)?;
    }

    for rule in skipped {
        eprintln!("Skipped unsupported function: {rule}");
    }
    println!("Parsed {} of {} BUCK files.", modules.len(), files.len());
    println!(
        "Generated {} targets in {count} BUILD.bazel files.",
        labels.len()
    );
    Ok(())
}
