use meta::config::Config;
use meta::target::Packages;
use meta::translate::{dependencies, normalize};
use meta::{buck, translate};
use starlark_syntax::syntax::{AstModule, Dialect};
use std::collections::BTreeSet;

fn config() -> Config {
    serde_json::from_str(
        r#"{
            "source": {
                "url": "https://example.com/{release}.tar.gz"
            },
            "license": {
                "kinds": ["MIT"],
                "text": "LICENSE"
            },
            "dependencies": {
                "fmt": "1.0.0",
                "folly": "1.0.0",
                "boost.regex": "1.0.0",
                "googletest": "1.0.0",
                "openssl": "1.0.0",
                "xxhash": "1.0.0",
                "libevent": {
                    "version": "1.0.0",
                    "targets": {
                        "libevent": "event_core"
                    }
                }
            }
        }"#,
    )
    .unwrap()
}

#[test]
fn local_dependencies() {
    for label in [
        ":utility",
        "//example:utility",
        "//xplat/example:utility",
        "fbsource//xplat/example:utility",
    ] {
        assert_eq!(normalize("example", label), "//example:utility");
    }
}

#[test]
fn third_party_dependencies() {
    for label in [
        "//third-party/fmt:fmt",
        "//xplat/third-party/fmt:fmt",
        "fbsource//third-party/fmt:fmt",
        "fbsource//xplat/third-party/fmt:fmt",
    ] {
        assert_eq!(normalize("example", label), "//third-party/fmt:fmt");
    }
}

#[test]
fn unrelated_dependencies() {
    for label in [
        "//other/package:target",
        "other//example:target",
        "@external//example:target",
    ] {
        assert_eq!(normalize("example", label), label);
    }
}

#[test]
fn system_dependencies() {
    let source = r#"
cpp_library(
    name = "example",
    deps = [
        ":config",
        "fbsource//third-party/glibc:dl",
        "//xplat/third-party/linker_lib:dl",
        "fbsource//third-party/glibc:pthread",
        "//third-party/toolchains:rt",
        "fbsource//third-party/fmt:fmt",
    ],
    linker_flags = ["-pthread"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");
    let target = &mut targets[0];

    dependencies("example", target, &config(), &BTreeSet::new());

    assert_eq!(target.deps, ["//example:config", "@fmt"]);
    assert_eq!(target.linker_flags, ["-pthread", "-ldl", "-lrt"]);
}

#[test]
fn external_dependencies() {
    let source = r#"
cpp_library(
    name = "example",
    deps = [
        "fbsource//third-party/fmt:fmt",
        "fbsource//third-party/boost:boost_regex",
        "fbsource//third-party/libevent:libevent",
        "fbsource//third-party/openssl:crypto",
        "fbsource//third-party/xxHash:xxhash",
        "fbsource//third-party/unknown:unknown",
    ],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");
    let target = &mut targets[0];

    dependencies("example", target, &config(), &BTreeSet::new());

    assert_eq!(
        target.deps,
        [
            "@fmt",
            "@boost.regex",
            "@libevent//:event_core",
            "@openssl//:crypto",
            "@xxhash",
            "//third-party/unknown:unknown",
        ]
    );
}

#[test]
fn discovers_test_main() {
    let source = r#"
fb_dirsync_cpp_library(
    name = "test_main",
    srcs = ["TestMain.cpp"],
)

fb_dirsync_cpp_unittest(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
)

fb_dirsync_cpp_binary(
    name = "example",
    srcs = ["Main.cpp"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let mut packages = Packages::from([(
        "example/testing".to_owned(),
        buck::targets(&ast, "example/testing"),
    )]);

    let main = translate::test_main(&packages);

    assert_eq!(main.as_deref(), Some("//example/testing:test_main"));

    let targets = packages.get_mut("example/testing").unwrap();

    for target in targets.iter_mut() {
        translate::apply_test_main(target, main.as_deref(), &config());
    }

    assert!(targets[0].deps.is_empty());
    assert_eq!(targets[1].deps, ["//example/testing:test_main"]);
    assert!(targets[2].deps.is_empty());
}

#[test]
fn preserves_explicit_test_main() {
    let source = r#"
fb_dirsync_cpp_unittest(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    test_main = "//testing:custom_main",
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");

    translate::apply_test_main(&mut targets[0], Some("//testing:test_main"), &config());

    assert_eq!(targets[0].deps, ["//testing:custom_main"]);
}

#[test]
fn requires_unique_test_main() {
    let source = r#"
fb_dirsync_cpp_library(
    name = "test_main",
    srcs = ["TestMain.cpp"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();

    let mut packages = Packages::new();

    assert!(translate::test_main(&packages).is_none());

    packages.insert("first".to_owned(), buck::targets(&ast, "first"));
    packages.insert("second".to_owned(), buck::targets(&ast, "second"));

    assert!(translate::test_main(&packages).is_none());
}

#[test]
fn repository_dependencies() {
    let source = r#"
cpp_library(
    name = "example",
    deps = [
        ":config",
        "fbsource//xplat/fizz/client:protocol",
        "fbsource//xplat/folly:benchmark",
        "fbsource//xplat/folly/io:iobuf",
        "//folly/lang:bits",
        "//unknown:target",
    ],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "fizz");
    let target = &mut targets[0];

    let packages = BTreeSet::from(["fizz".to_owned(), "fizz/client".to_owned()]);

    dependencies("fizz", target, &config(), &packages);

    assert_eq!(
        target.deps,
        [
            "//fizz:config",
            "//fizz/client:protocol",
            "@folly//folly:benchmark",
            "@folly//folly/io:iobuf",
            "@folly//folly/lang:bits",
            "//unknown:target",
        ]
    );
}

#[test]
fn prefers_local_packages() {
    let source = r#"
cpp_library(
    name = "example",
    deps = ["//folly/io:iobuf"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");
    let target = &mut targets[0];

    let packages = BTreeSet::from(["folly/io".to_owned()]);

    dependencies("example", target, &config(), &packages);

    assert_eq!(target.deps, ["//folly/io:iobuf"]);
}

#[test]
fn discovers_googletest_main() {
    let source = r#"
example_cpp_unittest(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    deps = [
        "fbsource//xplat/folly/portability:gmock",
        "fbsource//xplat/folly/portability:gtest",
    ],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");

    translate::apply_test_main(&mut targets[0], None, &config());

    assert_eq!(
        targets[0].deps,
        [
            "fbsource//xplat/folly/portability:gmock",
            "fbsource//xplat/folly/portability:gtest",
            "@googletest//:gtest_main",
        ]
    );
}

#[test]
fn prefers_repository_test_main() {
    let source = r#"
example_cpp_unittest(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    deps = ["//testing:gtest"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");

    translate::apply_test_main(&mut targets[0], Some("//testing:test_main"), &config());

    assert_eq!(targets[0].deps, ["//testing:gtest", "//testing:test_main"]);
}

#[test]
fn respects_disabled_test_main() {
    let source = r#"
example_cpp_unittest(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    test_main = "",
    deps = ["//testing:gtest"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");

    translate::apply_test_main(&mut targets[0], None, &config());

    assert_eq!(targets[0].deps, ["//testing:gtest"]);
}

#[test]
fn implicit_googletest_main() {
    let source = r#"
example_cpp_unittest(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    deps = [":library"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");

    translate::apply_test_main(&mut targets[0], None, &config());

    assert_eq!(targets[0].deps, [":library", "@googletest//:gtest_main"]);
}

#[test]
fn no_test_main_without_googletest() {
    let source = r#"
example_cpp_unittest(
    name = "example_test",
    srcs = ["ExampleTest.cpp"],
    deps = [":library"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");

    let mut config = config();
    config.dependencies.remove("googletest");

    translate::apply_test_main(&mut targets[0], None, &config);

    assert_eq!(targets[0].deps, [":library"]);
}

#[test]
fn excludes_dependencies() {
    let source = r#"
cpp_library(
    name = "example",
    deps = [
        ":utility",
        "//common/network:hooks",
        "//common/network:other",
        "fbsource//xplat/folly:string",
    ],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let mut targets = buck::targets(&ast, "example");

    let mut config = config();
    config.exclude.insert("//common/network:hooks".into());

    dependencies("example", &mut targets[0], &config, &BTreeSet::new());

    assert_eq!(
        targets[0].deps,
        [
            "//example:utility",
            "//common/network:other",
            "@folly//folly:string",
        ]
    );
}
