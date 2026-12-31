use crate::config::Config;
use crate::target::{Packages, Rule, Target};
use std::borrow::Cow;
use std::collections::BTreeSet;
use std::path::Path;

pub fn normalize<'a>(package: &str, label: &'a str) -> Cow<'a, str> {
    if label.starts_with(':') {
        return format!("//{package}{label}").into();
    }

    let label = label
        .strip_prefix("fbsource")
        .filter(|label| label.starts_with("//"))
        .unwrap_or(label);

    if let Some(path) = label.strip_prefix("//xplat/") {
        return format!("//{path}").into();
    }

    label.into()
}

fn linkopt(label: &str) -> Option<&'static str> {
    match label {
        "//third-party/glibc:dl" | "//third-party/linker_lib:dl" => Some("-ldl"),

        "//third-party/glibc:pthread" | "//third-party/linker_lib:pthread" => Some("-pthread"),

        "//third-party/glibc:rt" | "//third-party/toolchains:rt" => Some("-lrt"),

        _ => None,
    }
}

fn external(label: &str, config: &Config) -> Option<String> {
    let label = label.strip_prefix("//third-party/")?;
    let (package, target) = label.split_once(':')?;
    let module = package.to_ascii_lowercase();

    for (name, dependency) in &config.dependencies {
        if let Some(target) = dependency.target(label) {
            return Some(bazel_label(name, target));
        }
    }

    if let Some(dependency) = config.dependencies.get(&module) {
        let target = dependency.target(target).unwrap_or(target);
        return Some(bazel_label(&module, target));
    }

    let component = target.strip_prefix(package)?.strip_prefix('_')?;
    let module = format!("{module}.{component}");

    config
        .dependencies
        .contains_key(&module)
        .then(|| format!("@{module}"))
}

fn repository(label: &str, config: &Config, packages: &BTreeSet<String>) -> Option<String> {
    let path = label.strip_prefix("//")?;
    let (package, _) = path.split_once(':')?;

    if packages.contains(package) {
        return None;
    }

    let module = package.split('/').next()?;

    config
        .dependencies
        .contains_key(module)
        .then(|| format!("@{module}{label}"))
}

pub(crate) fn bazel_label(module: &str, target: &str) -> String {
    if module == target {
        format!("@{module}")
    } else {
        format!("@{module}//:{target}")
    }
}

pub fn dependencies(
    package: &str,
    target: &mut Target,
    config: &Config,
    packages: &BTreeSet<String>,
) {
    target.deps.retain_mut(|dep| {
        let label = normalize(package, dep);

        if config.exclude.contains(Path::new(label.as_ref())) {
            return false;
        }

        if let Some(flag) = linkopt(&label) {
            if !target.linker_flags.iter().any(|existing| existing == flag) {
                target.linker_flags.push(flag.to_owned());
            }

            return false;
        }

        if let Some(mapped) =
            external(&label, config).or_else(|| repository(&label, config, packages))
        {
            *dep = mapped;
        } else if label != dep.as_str() {
            *dep = label.into_owned();
        }

        true
    });
}

pub fn test_main(packages: &Packages) -> Option<String> {
    let mut candidates = packages.iter().filter(|(_, targets)| {
        targets
            .iter()
            .any(|target| target.rule == Rule::Library && target.name == "test_main")
    });

    let (package, _) = candidates.next()?;

    if candidates.next().is_some() {
        return None;
    }

    Some(format!("//{package}:test_main"))
}

pub fn apply_test_main(target: &mut Target, default: Option<&str>, config: &Config) {
    if target.rule != Rule::Test {
        return;
    }

    if target.deps.iter().any(|dep| {
        matches!(
            dep.rsplit(':').next(),
            Some("test_main" | "gtest_main" | "gmock_main")
        )
    }) {
        return;
    }

    let fallback = config
        .dependencies
        .contains_key("googletest")
        .then_some("@googletest//:gtest_main");

    if let Some(main) = target.test_main.as_deref().or(default).or(fallback)
        && !main.is_empty()
        && !target.deps.iter().any(|dep| dep == main)
    {
        target.deps.push(main.to_owned());
    }
}

pub(crate) fn packages(
    packages: &mut Packages,
    config: &Config,
    resolved_targets: &BTreeSet<String>,
) -> Option<String> {
    let local_packages = packages.keys().cloned().collect::<BTreeSet<_>>();
    let test_main = test_main(packages);

    for (package, targets) in packages {
        for target in targets {
            target
                .deps
                .retain(|dependency| !resolved_targets.contains(dependency));

            apply_test_main(target, test_main.as_deref(), config);
            dependencies(package, target, config, &local_packages);
        }
    }

    test_main
}
