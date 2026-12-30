pub mod archive;
pub mod bazel;
pub mod buck;
pub mod cli;
pub mod cmake;
pub mod config;
pub mod fs;
pub mod generate;
pub mod include;
pub mod overlay;
pub mod registry;
pub mod target;
mod test_inputs;
pub mod translate;

use crate::registry::Registry;
use anyhow::Result;
use archive::Archive;
use cli::Args;
use config::Config;
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Component, Path, PathBuf};
use target::Rule;

pub fn run(args: Args) -> Result<()> {
    let release = Path::new(&args.release);
    anyhow::ensure!(
        matches!(release.components().next(), Some(Component::Normal(name)) if name == release.as_os_str()),
        "Release must be a single directory name"
    );
    anyhow::ensure!(
        !args.output.join(&args.module).is_symlink(),
        "Refusing symlinked module directory"
    );

    let config = Config::load(&args.module, args.config.as_deref())?;
    let directory = tempfile::tempdir()?;
    let archive = Archive::download(config.source.url(&args.release), directory.path())?;

    let headers = cmake::headers(&archive.source, &config)?;
    let generators = generate::discover(&archive.source, &config.exclude)?;

    let mut packages = buck::discover(&archive.source, &config.exclude)?;

    let registry = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../modules");

    let use_cmake = packages.is_empty();
    if use_cmake {
        packages = cmake::packages(&archive.source, &config.exclude, &headers)?;

        test_inputs::remove_sample_mains(&archive.source, &mut packages)?;
        cmake::external_dependencies(&mut packages, &config, &registry, &archive.source)?;

        include::external_dependencies(&archive.source, &mut packages, &config, &registry)?;
    } else {
        cmake::discover_test_main(&archive.source, &mut packages, &config, &registry)?;
    }

    anyhow::ensure!(!packages.is_empty(), "No supported targets found");

    cmake::apply_compatibility_aliases(
        &archive.source,
        &args.module,
        &mut packages,
        &config.exclude,
    )?;

    include::generator_dependencies(
        &archive.source,
        &mut packages,
        &generators,
        &config,
        &registry,
    )?;

    let generated_outputs = generators.supported_outputs();

    include::generated_implementations(&archive.source, &mut packages, &generated_outputs)?;
    generate::resolve_sources(&mut packages, &generated_outputs)?;

    let resolved_targets = generators.resolved_targets();

    let local_packages = packages.keys().cloned().collect::<BTreeSet<_>>();
    let test_main = translate::test_main(&packages);

    let mut labels = BTreeSet::new();
    let mut dependencies = BTreeMap::<String, BTreeSet<String>>::new();

    let mut libraries = 0;
    let mut binaries = 0;
    let mut tests = 0;
    let mut filegroups = 0;

    for (package, targets) in &mut packages {
        for target in targets {
            target
                .deps
                .retain(|dependency| !resolved_targets.contains(dependency));

            translate::apply_test_main(target, test_main.as_deref(), &config);
            translate::dependencies(package, target, &config, &local_packages);

            let label = format!("//{package}:{}", target.name);

            labels.insert(label.clone());

            match target.rule {
                Rule::Library => libraries += 1,
                Rule::Binary => binaries += 1,
                Rule::Test => tests += 1,
                Rule::Filegroup => filegroups += 1,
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

    for directory in packages.keys() {
        builds.entry(PathBuf::from(directory)).or_default();
    }

    for header in &headers {
        bazel::configure(&mut builds, header)?;
    }

    for generator in &generators.commands {
        bazel::header_script(&mut builds, &mut packages, generator)?;
        bazel::perfect_hash_script(&mut builds, &packages, generator)?;
        bazel::trace_constants(&mut builds, generator)?;
    }

    for source in &generators.configured {
        bazel::configured_source(&mut builds, &mut packages, source)?;
    }

    if use_cmake {
        test_inputs::resources(&archive.source, &mut packages, &mut builds)?;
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
    println!("Filegroups: {filegroups}");
    if !generators.commands.is_empty() || !generators.targets.is_empty() {
        println!("Custom commands: {}", generators.commands.len());
        println!("Custom targets: {}", generators.targets.len());
        println!("Generated files: {}", generators.outputs.len());
        println!("Configured sources: {}", generators.configured.len());
    }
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

        if !generators.commands.is_empty() {
            println!("\nCustom commands:");

            for generator in &generators.commands {
                println!("    Directory: {}", generator.directory.display());

                println!("    Command: {}", generator.command.join(" "));

                if let Some(directory) = &generator.working_directory {
                    println!("    Working directory: {}", directory.display());
                }

                println!("    Outputs:");

                for output in &generator.outputs {
                    println!("        {}", output.display());
                }

                if !generator.dependencies.is_empty() {
                    println!("    Dependencies:");

                    for dependency in &generator.dependencies {
                        println!("        {}", dependency.display());
                    }
                }
            }
        }

        if !generators.targets.is_empty() {
            println!("\nCustom targets:");

            for target in &generators.targets {
                println!("    {}", target.name);

                for dependency in &target.dependencies {
                    println!("        {dependency}");
                }
            }
        }

        if !generators.configured.is_empty() {
            println!("\nConfigured sources:");

            for source in &generators.configured {
                println!("    Target: {}", source.target);
                println!("    Template: {}", source.template.display());
                println!("    Output: {}", source.output.display());

                for (name, path) in &source.substitutions {
                    println!("    {name}: {}", path.display());
                }
            }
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

    let mut registry = Registry::new(output.clone())?;

    registry.module(&bazel::module(&args.module, &args.release, &config))?;

    for (directory, package) in &builds {
        let path = directory.join("BUILD.bazel");

        registry.overlay(&path.to_string_lossy(), &package.render())?;
    }

    registry.finish(&archive)?;

    println!("Generated {}", output.display());

    Ok(())
}
