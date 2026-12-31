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

#[test]
fn renders_header_script() {
    use meta::generate::Generator;
    use meta::target::{Rule, Target};
    use std::path::Path;

    let generator = Generator {
        directory: "example/lib".into(),
        outputs: vec!["example/lib/stats/Wrapper.h".into()],
        dependencies: vec!["example/lib/stats/Base.h".into()],
        command: vec![
            "${CMAKE_CURRENT_SOURCE_DIR}/stats/gen_Wrapper.sh".into(),
            "${EXAMPLE_FBCODE_ROOT}".into(),
        ],
        working_directory: None,
    };

    let mut headers = Target::new(Rule::Library, "headers");
    headers.headers.push("stats/Base.h".into());

    let mut packages = meta::target::Packages::new();
    packages.insert("example/lib".into(), vec![headers]);

    let mut builds = meta::bazel::Packages::new();

    meta::bazel::header_script(&mut builds, &mut packages, &generator).unwrap();
    meta::bazel::targets(&mut builds, &packages).unwrap();

    let output = builds[Path::new("example/lib")].render();

    assert!(output.contains("genrule("));
    assert!(output.contains(r#"name = "gen_Wrapper""#));
    assert!(output.contains(r#"srcs = ["stats/Base.h"]"#));
    assert!(output.contains(r#"outs = ["stats/Wrapper.h"]"#));
    assert!(output.contains(r#"tools = ["stats/gen_Wrapper.sh"]"#));
    assert!(output.contains("$(RULEDIR)/../.."));
    assert!(output.contains(r#"":gen_Wrapper""#));
}

#[test]
fn resolves_repository_source_ownership() {
    use std::path::Path;

    let mut packages = meta::bazel::Packages::new();

    packages.entry("example/lib".into()).or_default();

    packages
        .entry("example/external/parser".into())
        .or_default();

    let label = meta::bazel::file(
        &mut packages,
        Path::new("example/lib"),
        "${EXAMPLE_FBCODE_ROOT}/example/external/parser/parser.cpp",
    )
    .unwrap();

    assert_eq!(label, "//example/external/parser:parser.cpp");

    let output = packages[Path::new("example/external/parser")].render();

    assert!(output.contains("exports_files("));
    assert!(output.contains("\"parser.cpp\""));
    assert!(output.contains("\"//example/lib:__pkg__\""));
}

#[test]
fn renders_configured_source() {
    use meta::generate::ConfiguredSource;
    use meta::target::{Rule, Target};
    use std::collections::BTreeMap;
    use std::path::Path;

    let source = ConfiguredSource {
        template: "example/client/Embedded.cpp.in".into(),
        output: "example/client/Embedded.cpp".into(),
        substitutions: BTreeMap::from([("CONTENT".into(), "example/data/input.txt".into())]),
        target: "example_client".into(),
    };

    let mut packages = meta::target::Packages::new();

    packages.insert(
        "example/client".into(),
        vec![Target::new(Rule::Library, "example_client")],
    );

    let mut builds = meta::bazel::Packages::new();

    builds.entry("example/client".into()).or_default();
    builds.entry("example/data".into()).or_default();

    meta::bazel::configured_source(&mut builds, &mut packages, &source).unwrap();

    meta::bazel::targets(&mut builds, &packages).unwrap();

    let client = builds[Path::new("example/client")].render();
    let data = builds[Path::new("example/data")].render();

    assert!(client.contains("genrule("));
    assert!(client.contains(r#"name = "gen_Embedded""#));
    assert!(client.contains(r#""Embedded.cpp.in""#));
    assert!(client.contains(r#""//example/data:input.txt""#));
    assert!(client.contains(r#"outs = ["Embedded.cpp"]"#));
    assert!(!client.contains("    tools = "));
    assert!(client.contains("$(execpath Embedded.cpp.in)"));
    assert!(client.contains("$(execpath //example/data:input.txt)"));
    assert!(client.contains(r#"srcs = [":gen_Embedded"]"#));

    assert!(data.contains("exports_files("));
    assert!(data.contains(r#""input.txt""#));
    assert!(data.contains(r#""//example/client:__pkg__""#));
}

#[test]
fn resolves_parent_relative_source() {
    use std::path::Path;

    let mut packages = meta::bazel::Packages::new();

    packages.entry("example/server".into()).or_default();
    packages.entry("example/server/test".into()).or_default();

    let label = meta::bazel::file(
        &mut packages,
        Path::new("example/server/test"),
        "../Server.cpp",
    )
    .unwrap();

    assert_eq!(label, "//example/server:Server.cpp");

    let output = packages[Path::new("example/server")].render();

    assert!(output.contains("exports_files("));
    assert!(output.contains(r#""Server.cpp""#));
    assert!(output.contains(r#""//example/server/test:__pkg__""#));
}

#[test]
fn resolves_parent_relative_source_in_ancestor_package() {
    use std::path::Path;

    let mut packages = meta::bazel::Packages::new();

    packages.entry("example".into()).or_default();
    packages
        .entry("example/samples/echo/test".into())
        .or_default();

    let label = meta::bazel::file(
        &mut packages,
        Path::new("example/samples/echo/test"),
        "../EchoServer.cpp",
    )
    .unwrap();

    assert_eq!(label, "//example:samples/echo/EchoServer.cpp");

    let output = packages[Path::new("example")].render();

    assert!(output.contains(r#""samples/echo/EchoServer.cpp""#));
    assert!(output.contains(r#""//example/samples/echo/test:__pkg__""#));
}

#[test]
fn rejects_source_outside_repository() {
    use std::path::Path;

    let mut packages = meta::bazel::Packages::new();

    packages.entry("example".into()).or_default();

    assert!(meta::bazel::file(&mut packages, Path::new("example"), "../../Outside.cpp",).is_err());
}

#[test]
fn renders_perfect_hash_inputs_and_exports() {
    let generator = meta::generate::Generator {
        directory: "example".into(),
        outputs: vec![
            "example/http/Names.h".into(),
            "example/http/Names.cpp".into(),
        ],
        dependencies: vec![
            "example/http/gen_Names.sh".into(),
            "example/http/Names.txt".into(),
            "example/utils/gen_perfect_hash_table.sh".into(),
        ],
        command: vec![
            "http/gen_Names.sh".into(),
            "http/Names.txt".into(),
            "${EXAMPLE_FBCODE_ROOT}".into(),
            "http".into(),
        ],
        working_directory: None,
    };
    let packages = target::Packages::from([("example/http".to_owned(), Vec::new())]);
    let mut builds = bazel::Packages::from([
        ("example/http".into(), Package::default()),
        ("example/utils".into(), Package::default()),
    ]);

    bazel::perfect_hash_script(&mut builds, &packages, &generator).unwrap();

    let http = builds[Path::new("example/http")].render();
    assert!(http.contains(r#""//example/utils:gen_perfect_hash_table.sh""#));
    assert!(http.contains(r#""Names.txt""#));
    assert!(http.contains(r#""Names.h""#));
    assert!(http.contains(r#""Names.cpp""#));
    assert!(http.contains(r#""@gperf//:gperf""#));
    AstModule::parse("BUILD.bazel", http, &Dialect::Standard).unwrap();

    let utils = builds[Path::new("example/utils")].render();
    assert!(utils.contains(r#""gen_perfect_hash_table.sh""#));
    assert!(utils.contains(r#"visibility = ["//example/http:__pkg__"]"#));
}
