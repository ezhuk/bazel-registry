use meta::bazel;
use meta::bazel::Package;
use meta::buck;
use meta::cmake::Header;
use meta::config::Config;
use meta::target;
use starlark_syntax::syntax::{AstModule, Dialect};
use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

fn config() -> Config {
    serde_json::from_str(
        r#"{
            "source": {
                "url": "https://example.com/v{release}.tar.gz"
            },
            "license": {
                "kinds": ["Apache-2.0"],
                "text": "LICENSE"
            },
            "dependencies": {
                "zlib": "1.3.2.bcr.2",
                "bzip2": {
                    "version": "1.0.8.bcr.4",
                    "targets": {
                        "bzlib2": "bz2"
                    }
                }
            }
        }"#,
    )
    .unwrap()
}

#[test]
fn renders_module() {
    let config = config();

    let result = bazel::module("example", "1.2.3", &config);

    assert_eq!(
        result,
        r#"module(
    name = "example",
    version = "1.2.3",
)

bazel_dep(name = "bzip2", version = "1.0.8.bcr.4")
bazel_dep(name = "zlib", version = "1.3.2.bcr.2")
"#
    );
}

#[test]
fn renders_license() {
    let config = config();
    let mut package = Package::default();

    package.license(&config.license);

    assert_eq!(
        package.render(),
        r#"load("@rules_license//rules:license.bzl", "license")

package(default_applicable_licenses = [":license"])

license(
    name = "license",
    license_kinds = ["@rules_license//licenses/spdx:Apache-2.0"],
    license_text = "LICENSE",
)
"#
    );
}

#[test]
fn renders_license_with_rules() {
    let config = config();
    let mut package = Package::default();

    package.license(&config.license);
    package.load("@rules_cc//cc:defs.bzl", "cc_library");
    package.rule("cc_library(\n    name = \"example\",\n)".to_owned());

    let result = package.render();

    assert_eq!(result.matches("package(").count(), 1);
    assert!(result.contains(r#"default_applicable_licenses = [":license"]"#));
    assert!(result.contains(r#"default_visibility = ["//visibility:public"]"#));
    assert!(result.contains("license("));
    assert!(result.contains("cc_library("));
}

#[test]
fn renders_package() {
    let mut package = Package::default();

    package.load("@rules_cc//cc:defs.bzl", "cc_test");
    package.load("@rules_cc//cc:defs.bzl", "cc_library");
    package.load("@rules_cc//cc:defs.bzl", "cc_library");

    package.rule("cc_library(\n    name = \"example\",\n)".to_owned());
    package.rule("cc_test(\n    name = \"example_test\",\n)".to_owned());

    assert_eq!(
        package.render(),
        r#"load("@rules_cc//cc:defs.bzl", "cc_library", "cc_test")

package(default_visibility = ["//visibility:public"])

cc_library(
    name = "example",
)

cc_test(
    name = "example_test",
)
"#
    );
}

#[test]
fn renders_exports() {
    let mut package = Package::default();

    package.export("config.h.cmake");
    package.export("config.h.cmake");

    assert_eq!(
        package.render(),
        r#"exports_files(
    [
        "config.h.cmake",
    ],
)
"#
    );
}

#[test]
fn renders_empty_package() {
    assert!(Package::default().render().is_empty());
}

#[test]
fn renders_configuration_header() {
    let header = Header {
        template: PathBuf::from("cmake/config.h.cmake"),
        output: PathBuf::from("example/config.h"),
        defines: BTreeSet::from(["HAVE_FEATURE".to_owned(), "HAVE_OTHER_FEATURE".to_owned()]),
        undefines: BTreeSet::from(["USE_OPTIONAL_FEATURE".to_owned()]),
    };

    let mut packages = bazel::Packages::new();

    bazel::configure(&mut packages, &header).unwrap();

    assert_eq!(packages.len(), 2);

    assert_eq!(
        packages[Path::new("cmake")].render(),
        r#"exports_files(
    [
        "config.h.cmake",
    ],
)
"#
    );

    assert_eq!(
        packages[Path::new("example")].render(),
        r#"load("@cmake_configure_file//:cmake_configure_file.bzl", "cmake_configure_file")

package(default_visibility = ["//visibility:public"])

cmake_configure_file(
    name = "config",
    src = "//cmake:config.h.cmake",
    out = "config.h",
    defines = [
        "HAVE_FEATURE",
        "HAVE_OTHER_FEATURE",
    ],
    undefines = ["USE_OPTIONAL_FEATURE"],
)
"#
    );
}

#[test]
fn resolves_file_ownership() {
    let mut packages = bazel::Packages::new();

    packages.insert(PathBuf::from("example"), Package::default());
    packages.insert(PathBuf::from("example/detail"), Package::default());

    assert_eq!(
        bazel::owner(&packages, Path::new("example/File.cpp")),
        Some(Path::new("example"))
    );

    assert_eq!(
        bazel::owner(&packages, Path::new("example/internal/File.h")),
        Some(Path::new("example"))
    );

    assert_eq!(
        bazel::owner(&packages, Path::new("example/detail/File.cpp")),
        Some(Path::new("example/detail"))
    );

    assert_eq!(
        bazel::owner(&packages, Path::new("example/detail/internal/File.h")),
        Some(Path::new("example/detail"))
    );
}

#[test]
fn resolves_root_package() {
    let mut packages = bazel::Packages::new();

    packages.insert(PathBuf::new(), Package::default());

    assert_eq!(
        bazel::owner(&packages, Path::new("include/File.h")),
        Some(Path::new(""))
    );
}

#[test]
fn translates_cross_package_files() {
    let mut packages = bazel::Packages::new();

    packages.insert(PathBuf::from("example"), Package::default());
    packages.insert(PathBuf::from("example/detail"), Package::default());

    let package = Path::new("example");

    let source = bazel::file(&mut packages, package, "detail/File.cpp").unwrap();
    let header = bazel::file(&mut packages, package, "detail/File.h").unwrap();

    assert_eq!(source, "//example/detail:File.cpp");
    assert_eq!(header, "//example/detail:File.h");

    assert_eq!(
        packages[Path::new("example/detail")].render(),
        r#"exports_files(
    [
        "File.cpp",
        "File.h",
    ],
    visibility = ["//example:__pkg__"],
)
"#
    );
}

#[test]
fn preserves_local_files() {
    let mut packages = bazel::Packages::new();

    packages.insert(PathBuf::from("example"), Package::default());

    let package = Path::new("example");

    assert_eq!(
        bazel::file(&mut packages, package, "File.cpp").unwrap(),
        "File.cpp"
    );

    assert_eq!(
        bazel::file(&mut packages, package, "detail/File.h").unwrap(),
        "detail/File.h"
    );

    assert_eq!(
        bazel::file(&mut packages, package, ":generated").unwrap(),
        ":generated"
    );

    assert!(packages[package].render().is_empty());
}

#[test]
fn combines_export_visibility() {
    let mut package = Package::default();

    package.export_to("File.h", Path::new("example"));
    package.export_to("File.h", Path::new("example/test"));
    package.export_to("File.h", Path::new("example"));

    assert_eq!(
        package.render(),
        r#"exports_files(
    [
        "File.h",
    ],
    visibility = [
        "//example/test:__pkg__",
        "//example:__pkg__",
    ],
)
"#
    );
}

#[test]
fn renders_library() {
    let source = r#"
fb_dirsync_cpp_library(
    name = "example",
    srcs = ["Example.cpp"],
    headers = [
        "Example.h",
        "Example-inl.h",
    ],
    deps = [
        "@fmt",
        "//example/detail:helper",
        "//example:utility",
        "//third-party/unsupported:unsupported",
    ],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let packages = target::Packages::from([("example".to_owned(), buck::targets(&ast, "example"))]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    assert_eq!(
        builds[Path::new("example")].render(),
        r#"load("@rules_cc//cc:defs.bzl", "cc_library")

package(default_visibility = ["//visibility:public"])

cc_library(
    name = "example",
    srcs = ["Example.cpp"],
    hdrs = ["Example.h"],
    include_prefix = "example",
    textual_hdrs = ["Example-inl.h"],
    deps = [
        ":utility",
        "//example/detail:helper",
        "@fmt",
    ],
)
"#
    );
}

#[test]
fn renders_library_with_cross_package_files() {
    let source = r#"
fb_dirsync_cpp_library(
    name = "example",
    srcs = [
        "Example.cpp",
        "detail/Helper.cpp",
    ],
    headers = [
        "Example.h",
        "detail/Helper.h",
    ],
)
"#;

    let detail = r#"
fb_dirsync_cpp_library(
    name = "utility",
    headers = ["Utility.h"],
)
"#;

    let source = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let detail = AstModule::parse("BUCK", detail.to_owned(), &Dialect::Standard).unwrap();

    let packages = target::Packages::from([
        ("example".to_owned(), buck::targets(&source, "example")),
        (
            "example/detail".to_owned(),
            buck::targets(&detail, "example/detail"),
        ),
    ]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    let parent = builds[Path::new("example")].render();
    let child = builds[Path::new("example/detail")].render();

    assert!(parent.contains("\"//example/detail:Helper.cpp\""));
    assert!(parent.contains("\"//example/detail:Helper.h\""));

    assert!(child.contains("exports_files("));
    assert!(child.contains("\"Helper.cpp\""));
    assert!(child.contains("\"Helper.h\""));
    assert!(child.contains("visibility = [\"//example:__pkg__\"]"));
    assert!(child.contains("name = \"utility\""));
}

#[test]
fn renders_library_flags() {
    let source = r#"
fb_dirsync_cpp_library(
    name = "example",
    srcs = ["Example.cpp"],
    compiler_flags = [
        "-fno-omit-frame-pointer",
        "-DEXAMPLE_NAME=\"example\"",
    ],
    linker_flags = ["-ldl"],
    exported_linker_flags = ["-pthread"],
    link_whole = True,
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let packages = target::Packages::from([("example".to_owned(), buck::targets(&ast, "example"))]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    assert_eq!(
        builds[Path::new("example")].render(),
        r#"load("@rules_cc//cc:defs.bzl", "cc_library")

package(default_visibility = ["//visibility:public"])

cc_library(
    name = "example",
    srcs = ["Example.cpp"],
    copts = [
        "-fno-omit-frame-pointer",
        "-DEXAMPLE_NAME=\\\"example\\\"",
    ],
    linkopts = [
        "-ldl",
        "-pthread",
    ],
    alwayslink = True,
)
"#
    );
}

#[test]
fn resolves_generated_headers() {
    let header = Header {
        template: PathBuf::from("cmake/example-config.h.cmake"),
        output: PathBuf::from("example/example-config.h"),
        defines: BTreeSet::new(),
        undefines: BTreeSet::new(),
    };

    let source = r#"
fb_dirsync_cpp_library(
    name = "config",
    headers = ["//:example-config.h"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let packages = target::Packages::from([("example".to_owned(), buck::targets(&ast, "example"))]);

    let mut builds = bazel::Packages::new();

    bazel::configure(&mut builds, &header).unwrap();
    bazel::targets(&mut builds, &packages).unwrap();

    let result = builds[Path::new("example")].render();

    assert!(result.contains(r#"name = "example-config""#));
    assert!(result.contains(r#"hdrs = [":example-config"]"#));
    assert!(!result.contains("//:example-config.h"));
}

#[test]
fn renders_binaries_and_tests() {
    let source = r#"
fb_dirsync_cpp_binary(
    name = "example",
    srcs = ["Main.cpp"],
    deps = [":library"],
)

fb_dirsync_cpp_unittest(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    deps = [
        ":library",
        "//testing:test_main",
    ],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let packages = target::Packages::from([("example".to_owned(), buck::targets(&ast, "example"))]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    assert_eq!(
        builds[Path::new("example")].render(),
        r#"load("@rules_cc//cc:defs.bzl", "cc_binary", "cc_test")

package(default_visibility = ["//visibility:public"])

cc_binary(
    name = "example",
    srcs = ["Main.cpp"],
    deps = [":library"],
)

cc_test(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    deps = [
        ":library",
        "//testing:test_main",
    ],
)
"#
    );
}

#[test]
fn renders_binary_with_headers() {
    let source = r#"
example_cpp_binary(
    name = "tool",
    srcs = ["Main.cpp"],
    headers = [
        "Commands.h",
        "Options.h",
    ],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let packages = target::Packages::from([(
        "example/tool".to_owned(),
        buck::targets(&ast, "example/tool"),
    )]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    assert_eq!(
        builds[Path::new("example/tool")].render(),
        r#"load("@rules_cc//cc:defs.bzl", "cc_binary")

package(default_visibility = ["//visibility:public"])

cc_binary(
    name = "tool",
    srcs = [
        "Main.cpp",
        "Commands.h",
        "Options.h",
    ],
    local_includes = ["../.."],
)
"#
    );
}

#[test]
fn renders_glob() {
    let source = r#"
example_cpp_unittest(
    name = "example_test",
    srcs = glob(["*.cpp"]),
    deps = [":library"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let packages = target::Packages::from([("example".to_owned(), buck::targets(&ast, "example"))]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    assert_eq!(
        builds[Path::new("example")].render(),
        r#"load("@rules_cc//cc:defs.bzl", "cc_test")

package(default_visibility = ["//visibility:public"])

cc_test(
    name = "example_test",
    srcs = glob(["*.cpp"]),
    deps = [":library"],
)
"#
    );
}

#[test]
fn renders_test_with_headers() {
    let source = r#"
example_cpp_unittest(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    headers = [
        "ExampleTest.h",
        "TestUtil.h",
    ],
    deps = [":library"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let packages = target::Packages::from([(
        "example/detail/test".to_owned(),
        buck::targets(&ast, "example/detail/test"),
    )]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    assert_eq!(
        builds[Path::new("example/detail/test")].render(),
        r#"load("@rules_cc//cc:defs.bzl", "cc_test")

package(default_visibility = ["//visibility:public"])

cc_test(
    name = "example_test",
    srcs = [
        "ExampleTest.cpp",
        "ExampleTest.h",
        "TestUtil.h",
    ],
    local_includes = ["../../.."],
    deps = [":library"],
)
"#
    );
}

#[test]
fn renders_filegroup() {
    let source = r#"
fb_dirsync_rule(
    name = "certs",
    srcs = glob(["*.pem"]),
    fbcode_rule = buck_filegroup,
    visibility = ["PUBLIC"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let packages = target::Packages::from([("example".to_owned(), buck::targets(&ast, "example"))]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    assert_eq!(
        builds[Path::new("example")].render(),
        r#"package(default_visibility = ["//visibility:public"])

filegroup(
    name = "certs",
    srcs = glob(["*.pem"]),
)
"#
    );
}

#[test]
fn renders_test_data() {
    let mut test = target::Target::new(target::Rule::Test, "example_test");

    test.srcs.push("ExampleTest.cpp".to_owned());
    test.data
        .push("@example//example/test:resources".to_owned());

    let packages = target::Packages::from([("client".to_owned(), vec![test])]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    assert_eq!(
        builds[Path::new("client")].render(),
        r#"load("@rules_cc//cc:defs.bzl", "cc_test")

package(default_visibility = ["//visibility:public"])

cc_test(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    data = ["@example//example/test:resources"],
)
"#
    );
}

#[test]
fn renders_resource_defines() {
    let mut test = target::Target::new(target::Rule::Test, "example_test");

    test.srcs.push("ExampleTest.cpp".to_owned());

    let label = "@example//example/test/certs:certs";

    test.data.push(label.to_owned());

    test.resource_dirs
        .insert("EXAMPLE_CERTS_DIR".to_owned(), label.to_owned());

    let packages = target::Packages::from([("client".to_owned(), vec![test])]);

    let mut builds = bazel::Packages::new();

    bazel::targets(&mut builds, &packages).unwrap();

    let contents = builds[Path::new("client")].render();

    assert!(contents.contains(r#"data = ["@example//example/test/certs:certs"]"#));

    assert!(contents.contains(
        r#""'EXAMPLE_CERTS_DIR=\"../{}/example/test/certs\"'".format(package_relative_label("@example//example/test/certs:certs").repo_name)"#
    ));
}
