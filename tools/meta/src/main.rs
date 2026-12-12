use anyhow::Result;
use clap::{Parser, ValueEnum};
use meta::buck::parse;
use meta::fs::find_files;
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

    /// Upstream source directory.
    #[arg(long)]
    source: PathBuf,
}

fn main() -> Result<()> {
    let args = Args::parse();

    let files = find_files(&args.source, |path| {
        path.file_name().is_some_and(|name| name == "BUCK")
            || path.extension().is_some_and(|ext| ext == "bzl")
    })?;

    let mut failed = 0;
    for file in &files {
        if let Err(err) = parse(file) {
            eprintln!("{err}");
            failed += 1;
        }
    }
    println!("Parsed {} of {} files.", files.len() - failed, files.len());

    Ok(())
}
