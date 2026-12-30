use clap::Parser;
use std::path::PathBuf;

#[derive(Debug, Parser)]
#[command(version, about = "Generate Bazel registry releases")]
pub struct Args {
    #[arg(value_parser = module_name, help = "Module name")]
    pub module: String,

    #[arg(help = "Upstream release version")]
    pub release: String,

    #[arg(short, long, help = "Module configuration file")]
    pub config: Option<PathBuf>,

    #[arg(
        short,
        long,
        default_value = "../../modules",
        help = "Bazel registry directory"
    )]
    pub output: PathBuf,

    #[arg(short, long, help = "Enable verbose output")]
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
