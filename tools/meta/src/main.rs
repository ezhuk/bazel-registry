use anyhow::Result;
use clap::Parser;
use meta::cli::Args;

fn main() -> Result<()> {
    meta::run(Args::parse())
}
