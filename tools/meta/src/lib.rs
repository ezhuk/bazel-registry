pub mod archive;
pub mod cli;
pub mod config;

use anyhow::Result;
use archive::Archive;
use cli::Args;
use config::Config;

pub fn run(args: Args) -> Result<()> {
    let config = Config::load(&args.module, args.config.as_deref())?;
    let directory = tempfile::tempdir()?;
    let archive = Archive::download(config.source.url(&args.release), directory.path())?;

    if args.verbose {
        println!("{archive:#?}");
    }

    Ok(())
}
