use anyhow::{Context, Result, ensure};
use meta::fs::find_files;
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

fn files(root: &Path) -> Result<Vec<PathBuf>> {
    find_files(root, &BTreeSet::new(), |_| true)?
        .into_iter()
        .map(|path| Ok(path.strip_prefix(root)?.to_owned()))
        .collect()
}

#[test]
#[ignore = "Downloads all five upstream releases and compares with the registry"]
fn matches_registry() -> Result<()> {
    let release = "2026.12.28.00";
    let output = tempfile::tempdir()?;
    for module in ["folly", "fizz", "wangle", "mvfst", "proxygen"] {
        let status = Command::new(env!("CARGO_BIN_EXE_meta"))
            .args([module, release, "--output"])
            .arg(output.path())
            .status()
            .with_context(|| format!("Failed to start generator for {module}"))?;
        ensure!(status.success(), "Generation failed for {module}");

        let expected = Path::new("../../modules").join(module).join(release);
        let actual = output.path().join(module).join(release);
        let paths = files(&expected)?;
        assert_eq!(paths, files(&actual)?, "File list changed for {module}");
        for path in paths {
            ensure!(
                fs::read(expected.join(&path))? == fs::read(actual.join(&path))?,
                "Changed {module}/{release}/{}",
                path.display()
            );
        }
    }
    Ok(())
}
