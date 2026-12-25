pub mod archive;
pub mod bazel;
pub mod buck;
pub mod cli;
pub mod cmake;
pub mod config;
pub mod fs;
pub mod registry;
pub mod translate;

use crate::registry::Registry;
use anyhow::Result;
use archive::Archive;
use buck::Rule;
use cli::Args;
use config::Config;
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

pub fn run(args: Args) -> Result<()> {
    let config = Config::load(&args.module, args.config.as_deref())?;
    let directory = tempfile::tempdir()?;
    let archive = Archive::download(config.source.url(&args.release), directory.path())?;

    let headers = cmake::discover(&archive.source, &config)?;
    let mut packages = buck::discover(&archive.source, &config.exclude)?;

    let local_packages = packages.keys().cloned().collect::<BTreeSet<_>>();
    let test_main = translate::test_main(&packages);

    let mut labels = BTreeSet::new();
    let mut dependencies = BTreeMap::<String, BTreeSet<String>>::new();

    let mut libraries = 0;
    let mut binaries = 0;
    let mut tests = 0;

    for (package, targets) in &mut packages {
        for target in targets {
            translate::apply_test_main(target, test_main.as_deref(), &config);
            translate::dependencies(package, target, &config, &local_packages);

            let label = format!("//{package}:{}", target.name);

            labels.insert(label.clone());

            match target.rule {
                Rule::Library => libraries += 1,
                Rule::Binary => binaries += 1,
                Rule::Test => {
                    tests += 1;
                }
            }

            for dep in &target.deps {
                dependencies
                    .entry(dep.clone())
                    .or_default()
                    .insert(label.clone());
            }
        }
    }

    let mut builds = bazel::Packages::new();
    builds
        .entry(PathBuf::new())
        .or_default()
        .license(&config.license);

    for header in &headers {
        bazel::configure(&mut builds, header)?;
    }

    bazel::targets(&mut builds, &packages)?;

    let external: Vec<_> = dependencies
        .keys()
        .filter(|label| label.starts_with('@'))
        .collect();

    let unresolved: Vec<_> = dependencies
        .iter()
        .filter(|(label, _)| {
            if let Some(external) = label.strip_prefix('@') {
                let module = external.split("//").next().unwrap();
                !config.dependencies.contains_key(module)
            } else {
                !labels.contains(*label)
            }
        })
        .collect();

    let (unsupported, unresolved): (BTreeMap<_, _>, BTreeMap<_, _>) = unresolved
        .into_iter()
        .partition(|(label, _)| label.starts_with("//third-party/"));

    println!("BUILD files: {}", builds.len());
    println!("Packages: {}", packages.len());
    println!("Libraries: {libraries}");
    println!("Binaries: {binaries}");
    println!("Tests: {tests}");
    println!("Unique dependencies: {}", dependencies.len());
    println!("External dependencies: {}", external.len());
    println!("Unsupported dependencies: {}", unsupported.len());
    println!("Unresolved dependencies: {}", unresolved.len());

    if args.verbose {
        for header in &headers {
            println!("\nCMake configuration:");
            println!("    Template: {}", header.template.display());
            println!("    Output: {}", header.output.display());
            println!("    Defines: {}", header.defines.len());
            println!("    Undefines: {}", header.undefines.len());

            for name in &header.undefines {
                println!("        {name}");
            }
        }

        println!("\nExternal dependencies:");

        for label in &external {
            println!("    {label}");
        }

        for (title, dependencies) in [
            ("Unsupported dependencies", &unsupported),
            ("Unresolved dependencies", &unresolved),
        ] {
            if dependencies.is_empty() {
                continue;
            }

            println!("\n{title}:");

            for (label, targets) in dependencies {
                println!("  {:3}  {label}", targets.len());

                for target in targets.iter() {
                    println!("         {target}");
                }
            }
        }

        if let Some(main) = &test_main {
            println!("Test main: {main}");
        }
    }

    let output = args.output.join(&args.module).join(&args.release);

    let mut registry = Registry::new(output.clone());

    registry.module(&bazel::module(&args.module, &args.release, &config))?;

    for (directory, package) in &builds {
        let path = directory.join("BUILD.bazel");

        registry.overlay(&path.to_string_lossy(), &package.render())?;
    }

    registry.finish(&archive)?;

    println!("Generated {}", output.display());

    Ok(())
}
