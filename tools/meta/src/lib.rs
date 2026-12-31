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
mod report;
pub mod target;
pub mod translate;

use crate::registry::Registry;
use anyhow::Result;
use archive::Archive;
use cli::Args;
use config::Config;
use std::path::{Component, Path, PathBuf};

pub fn run(args: Args) -> Result<()> {
    validate_output(&args)?;

    let config = Config::load(&args.module, args.config.as_deref())?;
    let directory = tempfile::tempdir()?;
    let archive = Archive::download(config.source.url(&args.release), directory.path())?;

    let builds = build(&archive.source, &args.module, &config, args.verbose)?;
    publish(&args, &config, &archive, &builds)
}

fn validate_output(args: &Args) -> Result<()> {
    let release = Path::new(&args.release);
    anyhow::ensure!(
        matches!(release.components().next(), Some(Component::Normal(name)) if name == release.as_os_str()),
        "Release must be a single directory name"
    );
    anyhow::ensure!(
        !args.output.join(&args.module).is_symlink(),
        "Refusing symlinked module directory"
    );

    Ok(())
}

fn build(source: &Path, module: &str, config: &Config, verbose: bool) -> Result<bazel::Packages> {
    let mut packages = buck::discover(source, &config.exclude)?;
    let project = cmake::discover(source, &config.exclude, &packages)?;
    let headers = cmake::headers(&project, config)?;
    let generators = generate::discover(&project)?;

    let registry = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../modules");

    let indexes = overlay::Indexes::new(&registry, config);
    let mut sources = include::Sources::new(source);
    let use_cmake = packages.is_empty();
    if use_cmake {
        packages = cmake::packages(&mut sources, &project, &headers)?;

        include::remove_sample_mains(&mut sources, &mut packages)?;
        cmake::external_dependencies(&mut packages, &indexes, &mut sources)?;

        include::configured_headers(&mut sources, &mut packages, &headers, &indexes)?;
        include::external_dependencies(&mut sources, &mut packages, &indexes)?;
    } else {
        cmake::discover_test_main(&project, &mut sources, &mut packages, &indexes)?;
    }

    anyhow::ensure!(!packages.is_empty(), "No supported targets found");

    cmake::apply_compatibility_aliases(project.aliases, module, &mut packages)?;

    include::generator_dependencies(source, &mut packages, &generators, &indexes)?;

    let generated_outputs = generators.supported_outputs();

    include::generated_implementations(&mut sources, &mut packages, &generated_outputs)?;
    generate::resolve_sources(&mut packages, &generated_outputs)?;

    let test_main = translate::packages(&mut packages, config, &generators.resolved_targets());
    let report = report::Report::collect(&packages, config);
    let builds = bazel::render(
        &mut packages,
        &config.license,
        &headers,
        &generators,
        use_cmake.then_some(&mut sources),
    )?;

    report.write(
        &mut std::io::stdout().lock(),
        builds.len(),
        &headers,
        &generators,
        test_main.as_deref(),
        verbose,
    )?;

    Ok(builds)
}

fn publish(
    args: &Args,
    config: &Config,
    archive: &Archive,
    builds: &bazel::Packages,
) -> Result<()> {
    let output = args.output.join(&args.module).join(&args.release);

    let mut registry = Registry::new(output.clone())?;

    registry.module(&bazel::module(&args.module, &args.release, config))?;

    for (directory, package) in builds {
        let path = directory.join("BUILD.bazel");

        registry.overlay(&path.to_string_lossy(), &package.render())?;
    }

    registry.finish(archive)?;

    println!("Generated {}", output.display());

    Ok(())
}
