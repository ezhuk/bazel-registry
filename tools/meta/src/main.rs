use anyhow::Result;
use clap::{Parser, ValueEnum};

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
}

fn main() -> Result<()> {
    let args = Args::parse();
    println!("Module: {:?}", args.module);
    Ok(())
}
