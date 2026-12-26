use meta::buck::{self, Evaluator};
use meta::target::Rule;
use starlark_syntax::syntax::{AstModule, Dialect};
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

fn ast(source: &str) -> AstModule {
    AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap()
}

#[test]
fn parse() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("BUCK");

    fs::write(
        &path,
        r#"
cpp_library(
    name = "example",
    srcs = ["Example.cpp"],
    headers = ["Example.h"],
    deps = [":dependency"],
)
"#,
    )
    .unwrap();

    assert!(buck::parse(&path).is_ok());
}

#[test]
fn fb_only() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("BUCK");

    fs::write(
        &path,
        r#"
# @fb-only[end= ]: fb_dirsync_rule(
    # @fb-only[end= ]: name = "example",
    fbcode_rule = fb_native.export_file,
    # @fb-only[end= ]: visibility = ["PUBLIC"],
# @fb-only[end= ]: )

cpp_library(
    name = "example",
    srcs = ["Example.cpp"],
)
"#,
    )
    .unwrap();

    assert!(buck::parse(&path).is_ok());
}

#[test]
fn invalid_syntax() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("BUCK");

    fs::write(&path, "cpp_library(").unwrap();

    assert!(buck::parse(&path).is_err());
}

#[test]
fn strings() {
    let ast = ast(r#"
NAME = "example"
ALIAS = NAME
SRCS = ["Example.cpp", "Utility.cpp"]
EMPTY = []
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.string(evaluator.variable("ALIAS").unwrap()),
        Some("example")
    );

    assert_eq!(
        evaluator.strings(evaluator.variable("SRCS").unwrap()),
        Some(vec!["Example.cpp", "Utility.cpp"])
    );

    assert_eq!(
        evaluator.strings(evaluator.variable("EMPTY").unwrap()),
        Some(vec![])
    );
}

#[test]
fn concatenation() {
    let ast = ast(r#"
BASE = "//example:base"
COMMON = [BASE, "//example:utility"]
EXTRA = COMMON + ["//example:extra"]
DEPS = EXTRA + ["//example:logging"]
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.strings(evaluator.variable("DEPS").unwrap()),
        Some(vec![
            "//example:base",
            "//example:utility",
            "//example:extra",
            "//example:logging",
        ])
    );
}

#[test]
fn unsupported_expression() {
    let ast = ast(r#"
DEPS = ["//example:base"] + unsupported()
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(evaluator.strings(evaluator.variable("DEPS").unwrap()), None);
}

#[test]
fn circular_reference() {
    let ast = ast(r#"
A = B
B = A
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(evaluator.strings(evaluator.variable("A").unwrap()), None);
}

#[test]
fn select() {
    let ast = ast(r#"
LINUX_SRCS = ["Linux.cpp"]

SRCS = ["Common.cpp"] + select({
    "DEFAULT": [],
    "ovr_config//os:linux": LINUX_SRCS,
    "ovr_config//os:windows": ["Windows.cpp"],
})
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.strings(evaluator.variable("SRCS").unwrap()),
        Some(vec!["Common.cpp", "Linux.cpp"])
    );
}

#[test]
fn select_default() {
    let ast = ast(r#"
SRCS = select({
    "DEFAULT": ["Portable.cpp"],
    "ovr_config//os:windows": ["Windows.cpp"],
})

UNSUPPORTED = select({
    "ovr_config//os:windows": ["Windows.cpp"],
})
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.strings(evaluator.variable("SRCS").unwrap()),
        Some(vec!["Portable.cpp"])
    );

    assert_eq!(
        evaluator.strings(evaluator.variable("UNSUPPORTED").unwrap()),
        None
    );
}

#[test]
fn select_with_or() {
    let ast = ast(r#"
CPU_SRCS = {
    "DEFAULT": [],
    "ovr_config//cpu:arm64": ["Arm.S"],
    "ovr_config//cpu:x86_64": ["X86.S"],
}

SRCS = selects.with_or({
    ("ovr_config//os:linux", "ovr_config//os:android"): select(CPU_SRCS),
    "DEFAULT": [],
})
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.strings(evaluator.variable("SRCS").unwrap()),
        Some(vec!["X86.S"])
    );
}

#[test]
fn select_dict() {
    let ast = ast(r#"
ELF_SRCS = {
    "ovr_config//cpu:arm64": ["Arm.S"],
    "ovr_config//cpu:x86_64": [
        "jump_x86_64_sysv_elf_gas.S",
        "make_x86_64_sysv_elf_gas.S",
    ],
}

SRCS = select({
    "DEFAULT": select(dict(ELF_SRCS, DEFAULT = [])),
    "ovr_config//os:windows": ["Windows.asm"],
})
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.strings(evaluator.variable("SRCS").unwrap()),
        Some(vec![
            "jump_x86_64_sysv_elf_gas.S",
            "make_x86_64_sysv_elf_gas.S",
        ])
    );
}

#[test]
fn select_dict_default() {
    let ast = ast(r#"
SRCS = {
    "DEFAULT": ["Original.cpp"],
    "ovr_config//cpu:arm64": ["Arm.cpp"],
}

RESULT = select(dict(SRCS, DEFAULT = ["Portable.cpp"]))
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.strings(evaluator.variable("RESULT").unwrap()),
        Some(vec!["Portable.cpp"])
    );
}

#[test]
fn headers() {
    let ast = ast(r#"
HEADERS = {
    "Example.h": "Example.h",
    "detail/Utility.h": "detail/Utility.h",
}

SIMPLE = ["Example.h"]

ALIASED = {
    "Public.h": "internal/Implementation.h",
}
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.headers(evaluator.variable("HEADERS").unwrap()),
        Some(vec!["Example.h", "detail/Utility.h"])
    );

    assert_eq!(
        evaluator.headers(evaluator.variable("SIMPLE").unwrap()),
        Some(vec!["Example.h"])
    );

    assert_eq!(
        evaluator.headers(evaluator.variable("ALIASED").unwrap()),
        None
    );
}

#[test]
fn library() {
    let ast = ast(r#"
COMMON_DEPS = [
    "//example:base",
    "//example:utility",
]

fb_dirsync_cpp_library(
    name = "example",
    srcs = ["Example.cpp"],
    headers = ["Example.h"],
    exported_headers = {
        "Public.h": "Public.h",
    },
    deps = COMMON_DEPS + [":detail"],
    exported_deps = ["//example:public"],
    compiler_flags = ["-Wall"],
    exported_linker_flags = ["-pthread"],
    link_whole = True,
)
"#);

    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 1);

    let target = &targets[0];

    assert_eq!(target.rule, Rule::Library);
    assert_eq!(target.name, "example");
    assert_eq!(target.srcs, ["Example.cpp"]);
    assert_eq!(target.headers, ["Example.h", "Public.h"]);
    assert_eq!(
        target.deps,
        [
            "//example:base",
            "//example:utility",
            ":detail",
            "//example:public",
        ]
    );
    assert_eq!(target.compiler_flags, ["-Wall"]);
    assert_eq!(target.linker_flags, ["-pthread"]);
    assert!(target.link_whole);
}

#[test]
fn targets() {
    let ast = ast(r#"
oncall("example")

cpp_library(
    name = "library",
)

fb_dirsync_cpp_binary(
    name = "binary",
    srcs = ["Main.cpp"],
)

fb_dirsync_cpp_unittest(
    name = "unit_test",
    srcs = ["Test.cpp"],
    headers = ["Test.h"],
    test_main = ":custom_main",
)

python_library(
    name = "ignored",
)
"#);

    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 3);

    assert_eq!(targets[0].rule, Rule::Library);
    assert_eq!(targets[1].rule, Rule::Binary);
    assert_eq!(targets[2].rule, Rule::Test);

    assert_eq!(targets[2].headers, ["Test.h"]);
    assert_eq!(targets[2].test_main.as_deref(), Some(":custom_main"));
}

#[test]
fn unsupported_target() {
    let ast = ast(r#"
cpp_library(
    name = "unsupported",
    srcs = ["Example.cpp"] + unknown_function(),
)

cpp_library(
    name = "supported",
    srcs = ["Supported.cpp"],
)
"#);

    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].name, "supported");
}

#[test]
fn conditional() {
    let ast = ast(r#"
DEPS = [
    "internal" if is_arvr_mode() else "external",
    "enabled" if True else "disabled",
]
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.strings(evaluator.variable("DEPS").unwrap()),
        Some(vec!["external", "enabled"])
    );
}

#[test]
fn select_if() {
    let ast = ast(r#"
DISABLED = selects.or_(False)
ENABLED = selects.or_(False, True)

FLAGS = selects.if_(
    DISABLED,
    unsupported(),
    [],
)

DEPS = selects.if_(
    ENABLED,
    ["//example:dependency"],
    [],
)
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.strings(evaluator.variable("FLAGS").unwrap()),
        Some(vec![])
    );

    assert_eq!(
        evaluator.strings(evaluator.variable("DEPS").unwrap()),
        Some(vec!["//example:dependency"])
    );
}

#[test]
fn unknown_condition() {
    let ast = ast(r#"
DEPS = ["internal"] if unknown_mode() else ["external"]
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(evaluator.strings(evaluator.variable("DEPS").unwrap()), None);
}

#[test]
fn discover() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();

    fs::create_dir_all(root.join("example/detail")).unwrap();
    fs::create_dir_all(root.join("example/python")).unwrap();
    fs::create_dir_all(root.join("example/docs")).unwrap();

    fs::write(
        root.join("example/BUCK"),
        r#"cpp_library(name = "example")"#,
    )
    .unwrap();

    fs::write(
        root.join("example/detail/BUCK"),
        r#"cpp_library(name = "detail")"#,
    )
    .unwrap();

    fs::write(
        root.join("example/python/BUCK"),
        r#"cpp_library(name = "excluded")"#,
    )
    .unwrap();

    fs::write(
        root.join("example/docs/BUCK"),
        r#"python_library(name = "unsupported")"#,
    )
    .unwrap();

    let exclude = BTreeSet::from([PathBuf::from("example/python")]);
    let packages = buck::discover(root, &exclude).unwrap();

    assert_eq!(packages.len(), 2);
    assert_eq!(packages["example"][0].name, "example");
    assert_eq!(packages["example/detail"][0].name, "detail");
}

#[test]
fn skips_incompatible_targets() {
    let source = r#"
fb_dirsync_cpp_library(
    name = "portable",
    srcs = ["Portable.cpp"],
)

fb_dirsync_cpp_unittest(
    name = "internal_test",
    srcs = ["InternalTest.cpp"],
    target_compatible_with = ["ovr_config//runtime:fbcode"],
)

fb_dirsync_cpp_binary(
    name = "broken_binary",
    srcs = ["Broken.cpp"],
    target_compatible_with = ["fbcode//opensource/macros:broken-in-oss"],
)

fb_dirsync_cpp_binary(
    name = "linux_binary",
    srcs = ["Linux.cpp"],
    target_compatible_with = ["ovr_config//os:linux"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].name, "portable");
    assert_eq!(targets[1].name, "linux_binary");
}

#[test]
fn collects_preprocessor_flags() {
    let source = r#"
fb_dirsync_cpp_library(
    name = "example",
    compiler_flags = ["-O2"],
    preprocessor_flags = ["-DEXAMPLE_NAMESPACE=optimized"],
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 1);

    assert_eq!(
        targets[0].compiler_flags,
        ["-O2", "-DEXAMPLE_NAMESPACE=optimized"]
    );
}

#[test]
fn recognizes_cpp_rules() {
    let ast = ast(r#"
cpp_library(name = "library")
cxx_library(name = "native_library")
fb_dirsync_cpp_library(name = "dirsync_library")
fizz_cpp_library(name = "client")
fizz_cxx_library(name = "server")
fizz_cpp_binary(name = "tool")
fizz_cxx_binary(name = "native_tool")
fizz_cpp_unittest(name = "client_test")
fizz_cxx_test(name = "server_test")
proxygen_cpp_library(name = "http")
mvfst_cpp_unittest(name = "transport_test")
python_library(name = "python")
rust_library(name = "rust")
"#);

    let targets = buck::targets(&ast, "example");

    let rules: Vec<_> = targets
        .iter()
        .map(|target| (target.name.as_str(), target.rule))
        .collect();

    assert_eq!(
        rules,
        [
            ("library", Rule::Library),
            ("native_library", Rule::Library),
            ("dirsync_library", Rule::Library),
            ("client", Rule::Library),
            ("server", Rule::Library),
            ("tool", Rule::Binary),
            ("native_tool", Rule::Binary),
            ("client_test", Rule::Test),
            ("server_test", Rule::Test),
            ("http", Rule::Library),
            ("transport_test", Rule::Test),
        ]
    );
}

#[test]
fn skips_multiple_variants() {
    let ast = ast(r#"
example_multi_cpp_unittest(
    name = "example_test",
    suffixes_and_constraints = [
        ("_default", []),
        ("_other", []),
    ],
    srcs = ["ExampleTest.cpp"],
)

example_cpp_library(
    name = "example",
    headers = ["Example.h"],
)
"#);

    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].name, "example");
}

#[test]
fn generated_headers() {
    let ast = ast(r#"
HEADERS = select({
    "DEFAULT": select({
        "DEFAULT": {
            "example-config.h": "//:example-config.h",
            "version.h": ":version.h",
        },
    }),
})
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.headers(evaluator.variable("HEADERS").unwrap()),
        Some(vec!["//:example-config.h", ":version.h"])
    );
}

#[test]
fn external_dependencies() {
    let ast = ast(r#"
example_cpp_library(
    name = "example",
    deps = [":config"],
    external_deps = [
        ("libsodium", None, "sodium"),
        "fmt",
    ],
    exported_external_deps = select({
        "DEFAULT": [
            ("openssl", None, "crypto"),
        ],
        "ovr_config//os:windows": [],
    }),
)
"#);

    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 1);
    assert_eq!(
        targets[0].deps,
        [
            ":config",
            "//third-party/libsodium:sodium",
            "//third-party/fmt:fmt",
            "//third-party/openssl:crypto",
        ]
    );
}

#[test]
fn unsupported_external_dependencies() {
    let ast = ast(r#"
DEPS = [
    ("example", None),
]
"#);

    let evaluator = Evaluator::new(&ast);

    assert_eq!(
        evaluator.external_deps(evaluator.variable("DEPS").unwrap()),
        None
    );
}

#[test]
fn default_variant_with_glob() {
    let ast = ast(r#"
example_multi_cpp_unittest(
    name = "example_test",
    srcs = glob(["*.cpp"]),
    suffixes_and_constraints = [
        ("", []),
        ("_other", ["//constraints:other"]),
    ],
    deps = [":library"],
)
"#);

    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 1);

    let target = &targets[0];

    assert_eq!(target.name, "example_test");
    assert_eq!(target.rule, Rule::Test);
    assert_eq!(target.srcs_glob, Some(vec!["*.cpp".to_owned()]));
    assert!(target.srcs.is_empty());
    assert_eq!(target.deps, [":library"]);
}

#[test]
fn discovers_filegroups() {
    let ast = ast(r#"
fb_dirsync_rule(
    name = "certs",
    srcs = glob(["*.pem"]),
    fbcode_rule = buck_filegroup,
    visibility = ["PUBLIC"],
)

fb_dirsync_rule(
    name = "scripts",
    srcs = ["example.lds"],
    fbcode_rule = fb_native.filegroup,
    visibility = ["PUBLIC"],
)

filegroup(
    name = "resources",
    srcs = ["example.txt"],
    visibility = ["PUBLIC"],
)
"#);

    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 3);

    assert_eq!(targets[0].rule, Rule::Filegroup);
    assert_eq!(targets[0].name, "certs");
    assert_eq!(targets[0].srcs_glob, Some(vec!["*.pem".to_owned()]));

    assert_eq!(targets[1].rule, Rule::Filegroup);
    assert_eq!(targets[1].name, "scripts");
    assert_eq!(targets[1].srcs, ["example.lds"]);

    assert_eq!(targets[2].rule, Rule::Filegroup);
    assert_eq!(targets[2].name, "resources");
    assert_eq!(targets[2].srcs, ["example.txt"]);
}

#[test]
fn skips_private_filegroups() {
    let ast = ast(r#"
fb_dirsync_rule(
    name = "internal",
    srcs = ["internal.txt"],
    fbcode_rule = buck_filegroup,
)

filegroup(
    name = "restricted",
    srcs = ["restricted.txt"],
    visibility = ["//example:__pkg__"],
)

fb_dirsync_rule(
    name = "unsupported",
    srcs = ["Example.cpp"],
    fbcode_rule = cpp_binary,
)
"#);

    let targets = buck::targets(&ast, "example");

    assert!(targets.is_empty());
}

#[test]
fn skips_fbcode_only_modifiers() {
    let source = r#"
cpp_binary(
    name = "internal",
    platforms = (FBCODE,),
    modifiers = ["fbcode//example:feature"],
)

cpp_binary(
    name = "internal_list",
    platforms = [FBCODE],
    modifiers = ["fbcode//example:feature"],
)

cpp_library(
    name = "portable",
    platforms = (CXX, ANDROID, APPLE, FBCODE, WINDOWS),
    modifiers = ["fbcode//example:feature"],
)

cpp_unittest(
    name = "host_test",
    platforms = (FBCODE,),
)

cpp_binary(
    name = "default",
)
"#;

    let ast = AstModule::parse("BUCK", source.to_owned(), &Dialect::Standard).unwrap();
    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 3);
    assert_eq!(targets[0].name, "portable");
    assert_eq!(targets[1].name, "host_test");
    assert_eq!(targets[2].name, "default");
}

#[test]
fn oss_only_alternative() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("BUCK");

    fs::write(
        &path,
        r#"
cpp_library(
    name = "config",
    headers = select({
        # @oss-only: "DEFAULT": {"config.h": "//:config.h"},
        "DEFAULT": {"config.h": "facebook/config-xplat.h"},  # @fb-only
        "ovr_config//runtime:fbcode": {"config.h": "facebook/config.h"},  # @fb-only
    }),
)
"#,
    )
    .unwrap();

    let ast = buck::parse(&path).unwrap();
    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].name, "config");
    assert_eq!(targets[0].headers, ["//:config.h"]);
}

#[test]
fn preserves_unpaired_oss_only() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("BUCK");

    fs::write(
        &path,
        r#"
cpp_library(
    name = "config",
    headers = select({
        # @oss-only: "DEFAULT": {"config.h": "//:config.h"},
        "DEFAULT": select({
            "DEFAULT": {"config.h": "config.h"},  # @fb-only
        }),
    }),
)
"#,
    )
    .unwrap();

    let ast = buck::parse(&path).unwrap();
    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].headers, ["config.h"]);
}

#[test]
fn fbcode_compatible() {
    let ast = ast(r#"
cpp_library(
    name = "example",
    deps = [":common"] + (
        [":internal"] if is_fbcode_compatible() else []
    ),
)

cpp_library(
    name = "other",
    deps = [":internal"] if is_fbcode_compatible() else [":public"],
)
"#);

    let targets = buck::targets(&ast, "example");

    assert_eq!(targets.len(), 2);
    assert_eq!(targets[0].deps, [":common"]);
    assert_eq!(targets[1].deps, [":public"]);
}

#[test]
fn imports_constants() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();

    fs::create_dir_all(root.join("example/tools")).unwrap();

    fs::write(
        root.join("example/defs.bzl"),
        r#"
CXXFLAGS = [
    "-frtti",
    "-fexceptions",
]
"#,
    )
    .unwrap();

    fs::write(
        root.join("example/tools/BUCK"),
        r#"
load("@fbsource//xplat/example:defs.bzl", "CXXFLAGS")

cpp_library(
    name = "example",
    compiler_flags = CXXFLAGS,
)
"#,
    )
    .unwrap();

    let packages = buck::discover(root, &BTreeSet::new()).unwrap();

    let target = &packages["example/tools"][0];

    assert_eq!(target.name, "example");
    assert_eq!(target.compiler_flags, ["-frtti", "-fexceptions"]);
}

#[test]
fn imports_aliased_constants() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();

    fs::create_dir_all(root.join("example")).unwrap();

    fs::write(root.join("example/defs.bzl"), r#"CXXFLAGS = ["-frtti"]"#).unwrap();

    fs::write(
        root.join("example/BUCK"),
        r#"
load(":defs.bzl", FLAGS = "CXXFLAGS")

cpp_library(
    name = "example",
    compiler_flags = FLAGS + ["-fexceptions"],
)
"#,
    )
    .unwrap();

    let packages = buck::discover(root, &BTreeSet::new()).unwrap();

    assert_eq!(
        packages["example"][0].compiler_flags,
        ["-frtti", "-fexceptions"]
    );
}

#[test]
fn ignores_unavailable_modules() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();

    fs::create_dir_all(root.join("example")).unwrap();

    fs::write(
        root.join("example/BUCK"),
        r#"
load("@fbsource//tools/build_defs:rules.bzl", "example_cpp_library")

example_cpp_library(
    name = "example",
    srcs = ["Example.cpp"],
)
"#,
    )
    .unwrap();

    let packages = buck::discover(root, &BTreeSet::new()).unwrap();

    assert_eq!(packages["example"][0].name, "example");
}
