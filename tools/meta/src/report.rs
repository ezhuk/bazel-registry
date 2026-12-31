use crate::cmake::Header;
use crate::config::Config;
use crate::generate::Generators;
use crate::overlay::Labels;
use crate::target::{Packages, Rule};
use std::collections::BTreeSet;
use std::io::{self, Write};

#[derive(Default)]
pub(crate) struct Report {
    packages: usize,
    libraries: usize,
    binaries: usize,
    tests: usize,
    filegroups: usize,
    unique: usize,
    external: BTreeSet<String>,
    unsupported: Labels,
    unresolved: Labels,
}

impl Report {
    pub(crate) fn collect(packages: &Packages, config: &Config) -> Self {
        let mut report = Self {
            packages: packages.len(),
            ..Self::default()
        };
        let mut labels = BTreeSet::new();
        for (package, targets) in packages {
            for target in targets {
                labels.insert(format!("//{package}:{}", target.name));
                match target.rule {
                    Rule::Library => report.libraries += 1,
                    Rule::Binary => report.binaries += 1,
                    Rule::Test => report.tests += 1,
                    Rule::Filegroup => report.filegroups += 1,
                }
            }
        }

        let mut unique = BTreeSet::new();
        for (package, targets) in packages {
            for target in targets {
                for dep in &target.deps {
                    let first = unique.insert(dep.as_str());
                    if let Some(external) = dep.strip_prefix('@') {
                        if first {
                            report.external.insert(dep.clone());
                        }
                        let module = external.split("//").next().unwrap();
                        if config.dependencies.contains_key(module) {
                            continue;
                        }
                    } else if labels.contains(dep) {
                        continue;
                    }

                    let missing = if dep.starts_with("//third-party/") {
                        &mut report.unsupported
                    } else {
                        &mut report.unresolved
                    };
                    missing
                        .entry(dep.clone())
                        .or_default()
                        .insert(format!("//{package}:{}", target.name));
                }
            }
        }
        report.unique = unique.len();
        report
    }

    pub(crate) fn write(
        &self,
        out: &mut impl Write,
        build_files: usize,
        headers: &[Header],
        generators: &Generators,
        test_main: Option<&str>,
        verbose: bool,
    ) -> io::Result<()> {
        writeln!(out, "BUILD files: {build_files}")?;
        writeln!(out, "Packages: {}", self.packages)?;
        writeln!(out, "Libraries: {}", self.libraries)?;
        writeln!(out, "Binaries: {}", self.binaries)?;
        writeln!(out, "Tests: {}", self.tests)?;
        writeln!(out, "Filegroups: {}", self.filegroups)?;
        if !generators.commands.is_empty() || !generators.targets.is_empty() {
            writeln!(out, "Custom commands: {}", generators.commands.len())?;
            writeln!(out, "Custom targets: {}", generators.targets.len())?;
            writeln!(out, "Generated files: {}", generators.outputs.len())?;
            writeln!(out, "Configured sources: {}", generators.configured.len())?;
        }
        writeln!(out, "Unique dependencies: {}", self.unique)?;
        writeln!(out, "External dependencies: {}", self.external.len())?;
        writeln!(out, "Unsupported dependencies: {}", self.unsupported.len())?;
        writeln!(out, "Unresolved dependencies: {}", self.unresolved.len())?;

        if !verbose {
            return Ok(());
        }

        for header in headers {
            writeln!(out, "\nCMake configuration:")?;
            writeln!(out, "    Template: {}", header.template.display())?;
            writeln!(out, "    Output: {}", header.output.display())?;
            writeln!(out, "    Defines: {}", header.defines.len())?;
            writeln!(out, "    Undefines: {}", header.undefines.len())?;

            for name in &header.undefines {
                writeln!(out, "        {name}")?;
            }
        }

        writeln!(out, "\nExternal dependencies:")?;

        for label in &self.external {
            writeln!(out, "    {label}")?;
        }

        write_generators(out, generators)?;

        for (title, dependencies) in [
            ("Unsupported dependencies", &self.unsupported),
            ("Unresolved dependencies", &self.unresolved),
        ] {
            if dependencies.is_empty() {
                continue;
            }

            writeln!(out, "\n{title}:")?;

            for (label, targets) in dependencies {
                writeln!(out, "  {:3}  {label}", targets.len())?;

                for target in targets {
                    writeln!(out, "         {target}")?;
                }
            }
        }

        if let Some(main) = test_main {
            writeln!(out, "Test main: {main}")?;
        }

        Ok(())
    }
}

fn write_generators(out: &mut impl Write, generators: &Generators) -> io::Result<()> {
    if !generators.commands.is_empty() {
        writeln!(out, "\nCustom commands:")?;

        for generator in &generators.commands {
            writeln!(out, "    Directory: {}", generator.directory.display())?;

            writeln!(out, "    Command: {}", generator.command.join(" "))?;

            if let Some(directory) = &generator.working_directory {
                writeln!(out, "    Working directory: {}", directory.display())?;
            }

            writeln!(out, "    Outputs:")?;

            for output in &generator.outputs {
                writeln!(out, "        {}", output.display())?;
            }

            if !generator.dependencies.is_empty() {
                writeln!(out, "    Dependencies:")?;

                for dependency in &generator.dependencies {
                    writeln!(out, "        {}", dependency.display())?;
                }
            }
        }
    }

    if !generators.targets.is_empty() {
        writeln!(out, "\nCustom targets:")?;

        for target in &generators.targets {
            writeln!(out, "    {}", target.name)?;

            for dependency in &target.dependencies {
                writeln!(out, "        {dependency}")?;
            }
        }
    }

    if !generators.configured.is_empty() {
        writeln!(out, "\nConfigured sources:")?;

        for source in &generators.configured {
            writeln!(out, "    Target: {}", source.target)?;
            writeln!(out, "    Template: {}", source.template.display())?;
            writeln!(out, "    Output: {}", source.output.display())?;

            for (name, path) in &source.substitutions {
                writeln!(out, "    {name}: {}", path.display())?;
            }
        }
    }

    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::target::Target;

    fn output(verbose: bool) -> String {
        let config: Config = serde_json::from_str(
            r#"{
                "source": {"url": "example"},
                "license": {"kinds": [], "text": "LICENSE"},
                "dependencies": {"fmt": "1"}
            }"#,
        )
        .unwrap();
        let mut test = Target::new(Rule::Test, "test");
        test.deps = [
            "//example:core",
            "@fmt",
            "@missing//:lib",
            "//third-party/other:other",
            "//example:absent",
            "//example:absent",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        let mut core = Target::new(Rule::Library, "core");
        core.deps.push("//example:absent".to_owned());
        let packages = Packages::from([("example".to_owned(), vec![test, core])]);
        let report = Report::collect(&packages, &config);
        let mut out = Vec::new();
        report
            .write(
                &mut out,
                2,
                &[],
                &Generators::default(),
                Some("//example:test_main"),
                verbose,
            )
            .unwrap();
        String::from_utf8(out).unwrap()
    }

    const SUMMARY: &str = "BUILD files: 2
Packages: 1
Libraries: 1
Binaries: 0
Tests: 1
Filegroups: 0
Unique dependencies: 5
External dependencies: 2
Unsupported dependencies: 1
Unresolved dependencies: 2
";

    #[test]
    fn counts_unique_dependencies() {
        assert_eq!(output(false), SUMMARY);
    }

    #[test]
    fn lists_missing_dependencies_and_distinct_consumers_in_order() {
        let details = "
External dependencies:
    @fmt
    @missing//:lib

Unsupported dependencies:
    1  //third-party/other:other
         //example:test

Unresolved dependencies:
    2  //example:absent
         //example:core
         //example:test
    1  @missing//:lib
         //example:test
Test main: //example:test_main
";
        assert_eq!(output(true), format!("{SUMMARY}{details}"));
    }
}
