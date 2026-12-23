use clap::Parser;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(version, about = "Generate Bazel registry releases")]
pub struct Args {
    /// Module name.
    #[arg(value_parser = module_name)]
    pub module: String,

    /// Upstream release version.
    pub release: String,

    /// Module configuration file.
    #[arg(short, long)]
    pub config: Option<PathBuf>,

    /// Bazel registry directory.
    #[arg(short, long, default_value = "../../modules")]
    pub output: PathBuf,

    /// Enable verbose output.
    #[arg(short, long)]
    pub verbose: bool,
}

fn module_name(value: &str) -> Result<String, String> {
    if value.is_empty()
        || !value
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b"-_".contains(&b))
    {
        return Err(format!("Invalid module name: {value}"));
    }

    Ok(value.to_owned())
}
