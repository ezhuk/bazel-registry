use std::fs;
use std::process::Command;

#[test]
fn test() {
    let output = Command::new(env!("CARGO_BIN_EXE_meta"))
        .output()
        .expect("Failed to execute meta");

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}

#[test]
fn generates_overlay() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::create_dir_all(root.join("src/folly/test"))?;
    fs::write(root.join("src/BUCK"), "broken(")?;
    fs::write(
        root.join("src/folly/BUCK"),
        r#"fb_dirsync_cpp_library(name = "detail/foo", headers = ["Foo.h"])"#,
    )?;
    fs::write(
        root.join("src/folly/test/BUCK"),
        r#"fb_dirsync_cpp_unittest(
    name = "foo_test",
    srcs = ["FooTest.cpp"],
    deps = ["//folly:detail/foo", "fbsource//third-party/fmt:fmt"] + select({
        "DEFAULT": ["//folly/portability:gtest"],
        "linux": [":linux_only"],
    }),
)"#,
    )?;
    fs::write(
        root.join("config.json"),
        r#"{
        "rules": {
            "fb_dirsync_cpp_library": "cc_library",
            "fb_dirsync_cpp_unittest": "cc_test"
        },
        "deps": {
            "fbsource//third-party/fmt:fmt": "@fmt"
        }
    }"#,
    )?;
    let output = Command::new(env!("CARGO_BIN_EXE_meta"))
        .current_dir(root)
        .args([
            "folly",
            "--source",
            "src",
            "--output",
            "overlay",
            "--config",
            "config.json",
        ])
        .output()?;
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    assert!(!root.join("overlay/BUILD.bazel").exists());
    let lib = root.join("overlay/folly/BUILD.bazel");
    let test = root.join("overlay/folly/test/BUILD.bazel");
    meta::buck::parse(&lib)?;
    meta::buck::parse(&test)?;
    assert_eq!(
        fs::read_to_string(lib)?,
        r#"load("@rules_cc//cc:defs.bzl", "cc_library")

package(default_visibility = ["//visibility:public"])

cc_library(
    name = "foo",
    hdrs = ["Foo.h"],
    include_prefix = "folly",
)
"#
    );
    let content = fs::read_to_string(test)?;
    assert!(content.contains("cc_test("));
    assert!(content.contains("\"//folly:foo\""));
    assert!(content.contains("//folly/test/common:test_main"));
    assert!(content.contains("\"@fmt\""));
    assert!(!content.contains("linux_only"));
    Ok(())
}

#[test]
fn custom_rules_and_collisions() -> anyhow::Result<()> {
    let tmp = tempfile::tempdir()?;
    let root = tmp.path();
    fs::write(
        root.join("rules.json"),
        r#"{"rules":{"custom":"cc_binary"}}"#,
    )?;
    let mut command = Command::new(env!("CARGO_BIN_EXE_meta"));
    command.current_dir(root).args([
        "fizz",
        "--source",
        ".",
        "--output",
        "out",
        "--config",
        "rules.json",
    ]);
    fs::write(
        root.join("BUCK"),
        "custom(name='a/foo')\ncustom(name='b/foo')",
    )?;
    let result = command.output()?;
    assert!(!result.status.success());
    assert!(String::from_utf8_lossy(&result.stderr).contains("Duplicate target"));
    assert!(!root.join("out").exists());
    fs::write(root.join("BUCK"), "custom(name='a/foo')")?;
    assert!(command.output()?.status.success());
    assert!(fs::read_to_string(root.join("out/BUILD.bazel"))?.contains("cc_binary("));
    assert!(!command.output()?.status.success());
    Ok(())
}
