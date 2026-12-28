use crate::bazel;
use crate::target::{Packages, Rule};
use anyhow::{Context, Result, ensure};
use std::collections::BTreeMap;
use std::fs;
use std::path::{Component, Path};

fn sample_main(text: &str) -> bool {
    text.lines().any(|line| {
        line.trim_start()
            .strip_prefix("int main")
            .is_some_and(|tail| {
                tail.trim_start().starts_with('(') && !tail.trim_end().ends_with(';')
            })
    }) && !text.contains("RUN_ALL_TESTS")
        && !text.contains("InitGoogleTest")
}

pub(crate) fn remove_sample_mains(source: &Path, packages: &mut Packages) -> Result<()> {
    for (package, targets) in packages {
        for test in targets.iter_mut().filter(|t| t.rule == Rule::Test) {
            if !test.deps.iter().any(|d| {
                matches!(
                    d.rsplit(':').next(),
                    Some("testmain" | "test_main" | "gtest_main" | "gmock_main")
                )
            }) {
                continue;
            }
            let mut keep = Vec::new();
            for file in &test.srcs {
                if file.starts_with("../")
                    && file.ends_with(".cpp")
                    && sample_main(&fs::read_to_string(source.join(package).join(file))?)
                {
                    eprintln!(
                        "Skipping standalone main {file} in //{package}:{}",
                        test.name
                    );
                    continue;
                }
                keep.push(file.clone());
            }
            ensure!(
                !keep.is_empty() || test.srcs.is_empty(),
                "Removed all sources from {}",
                test.name
            );
            test.srcs = keep;
        }
    }
    Ok(())
}

fn safe(path: &str) -> bool {
    !path.is_empty()
        && path
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b"._-/".contains(&b))
        && Path::new(path)
            .components()
            .all(|c| matches!(c, Component::Normal(_)))
}

fn collect_files(
    root: &Path,
    dir: &Path,
    files: &mut BTreeMap<String, String>,
    package: &str,
    name: &str,
) -> Result<()> {
    for entry in fs::read_dir(dir)? {
        let entry = entry?;
        let path = entry.path();
        let ty = entry.file_type()?;
        if ty.is_dir() {
            collect_files(root, &path, files, package, name)?;
        } else if ty.is_file()
            && matches!(
                path.extension().and_then(|ext| ext.to_str()),
                Some("json" | "pem" | "key" | "crt" | "der")
            )
        {
            let file = path
                .strip_prefix(root)?
                .to_str()
                .context("Invalid fixture path")?;
            ensure!(safe(file), "Invalid fixture path: {file}");
            files.insert(
                format!("{package}/{file}"),
                format!("{name}.fixtures/{file}"),
            );
        }
    }
    Ok(())
}

fn fixture_rule(package: &str, name: &str, files: &BTreeMap<String, String>) -> Result<String> {
    ensure!(safe(name) && safe(package), "Invalid fixture target");
    let manifest = format!("{name}.resources.json");
    let mut srcs = Vec::new();
    let mut outs = vec![manifest.clone()];
    let mut commands = Vec::new();
    for (key, dest) in files {
        let src = key
            .strip_prefix(package)
            .and_then(|s| s.strip_prefix('/'))
            .context("Invalid fixture key")?;
        srcs.push(src);
        outs.push(dest.clone());
        let parent = Path::new(dest)
            .parent()
            .context("Invalid fixture directory")?;
        commands.push(format!(r#"mkdir -p "$(RULEDIR)/{}""#, parent.display()));
        commands.push(format!(r#"cp "$(location {src})" "$(RULEDIR)/{dest}""#));
    }
    commands.push(format!(
        r#"printf '%s' '{}' > "$(RULEDIR)/{manifest}""#,
        serde_json::to_string(files)?
    ));
    Ok(format!(
        "genrule(\n    name = \"{name}_fixtures\",\n    testonly = True,\n    srcs = {},\n    outs = {},\n    cmd = {},\n)",
        serde_json::to_string(&srcs)?,
        serde_json::to_string(&outs)?,
        serde_json::to_string(&commands.join(" && "))?
    ))
}

pub(crate) fn resources(
    source: &Path,
    packages: &mut Packages,
    builds: &mut bazel::Packages,
) -> Result<()> {
    for (package, targets) in packages {
        if !matches!(package.rsplit('/').next(), Some("test" | "tests")) {
            continue;
        }
        let root = source.join(package);
        let prefix = format!("{package}/");
        for test in targets.iter_mut().filter(|t| t.rule == Rule::Test) {
            let mut files = BTreeMap::new();
            for src in &test.srcs {
                if !safe(src) || !src.ends_with(".cpp") {
                    continue;
                }
                let path = root.join(src);
                if !path.is_file() {
                    continue;
                }
                let text = fs::read_to_string(path)?;
                // Match setenv("KEY", (kTestDir + "file").c_str(), 0).
                for line in text.lines() {
                    let Some(tail) = line.trim().strip_prefix("setenv(\"") else {
                        continue;
                    };
                    let Some((var, tail)) = tail.split_once("\", (kTestDir + \"") else {
                        continue;
                    };
                    let Some((file, _)) = tail.split_once("\").c_str()") else {
                        continue;
                    };
                    if safe(file) && root.join(file).is_file() {
                        if !test.data.iter().any(|d| d == file) {
                            test.data.push(file.to_owned());
                        }
                        builds
                            .get_mut(Path::new(package))
                            .unwrap()
                            .test_env
                            .entry(test.name.clone())
                            .or_default()
                            .insert(var.to_owned(), format!("$(rootpath {file})"));
                    }
                }
                if !text.contains("folly::test::find_resource(") {
                    continue;
                }
                for literal in text
                    .lines()
                    .flat_map(|line| line.split('"').skip(1).step_by(2))
                {
                    let Some(relative) = literal.strip_prefix(&prefix) else {
                        continue;
                    };
                    if !safe(relative) {
                        continue;
                    }
                    let path = root.join(relative);
                    let dir = if path.is_dir() {
                        path.as_path()
                    } else if path.is_file() {
                        path.parent().unwrap()
                    } else {
                        continue;
                    };
                    if dir != root {
                        collect_files(&root, dir, &mut files, package, &test.name)?;
                    }
                }
            }
            if !files.is_empty() {
                builds
                    .get_mut(Path::new(package))
                    .unwrap()
                    .rule(fixture_rule(package, &test.name, &files)?);
                test.data.push(format!(":{}_fixtures", test.name));
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::Target;
    use std::path::PathBuf;

    #[test]
    fn keeps_test_runners() {
        assert!(sample_main("int main(int argc, char** argv) {"));
        assert!(!sample_main("int main() { return RUN_ALL_TESTS(); }"));
        assert!(!sample_main("int main();"));
    }

    #[test]
    fn collects_nested_fixtures_and_certificate_environment() -> Result<()> {
        let tmp = tempfile::tempdir()?;
        let package = "example/test";
        let root = tmp.path().join(package);
        fs::create_dir_all(root.join("fixtures/sub"))?;
        fs::write(root.join("fixtures/sub/data.json"), "[]")?;
        fs::write(root.join("cert.pem"), "fixture")?;
        fs::write(
            root.join("Test.cpp"),
            r#"
            setenv("CERT", (kTestDir + "cert.pem").c_str(), 0);
            auto path = folly::test::find_resource("example/test/fixtures/");
        "#,
        )?;
        let mut test = Target::new(Rule::Test, "Example");
        test.srcs.push("Test.cpp".to_owned());
        let mut packages = Packages::from([(package.to_owned(), vec![test])]);
        let mut builds = bazel::Packages::new();
        builds.entry(PathBuf::from(package)).or_default();
        resources(tmp.path(), &mut packages, &mut builds)?;
        let build = &builds[Path::new(package)];
        assert_eq!(build.test_env["Example"]["CERT"], "$(rootpath cert.pem)");
        assert!(build.render().contains("Example.resources.json"));
        assert!(
            build
                .render()
                .contains("Example.fixtures/fixtures/sub/data.json")
        );
        assert_eq!(packages[package][0].data, ["cert.pem", ":Example_fixtures"]);
        Ok(())
    }
}
