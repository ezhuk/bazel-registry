use meta::cmake;
use meta::config::Config;
use meta::include::Sources;
use meta::overlay::Indexes;
use meta::target::{Packages, Rule, Target};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::tempdir;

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
            "defines": [
                "HAVE_FEATURE"
            ]
        }"#,
    )
    .unwrap()
}

fn load_packages(source: &Path, exclude: &BTreeSet<PathBuf>) -> anyhow::Result<Packages> {
    let project = cmake::discover(source, exclude, &Packages::new())?;
    cmake::packages(&mut Sources::new(source), &project, &[])
}

fn load_headers(source: &Path, config: &Config) -> anyhow::Result<Vec<cmake::Header>> {
    let project = cmake::discover(source, &config.exclude, &Packages::new())?;
    cmake::headers(&project, config)
}

#[test]
fn discovers_configuration_headers() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir(source.join("cmake")).unwrap();

    fs::write(
        source.join("CMakeLists.txt"),
        r#"
configure_file(
    ${CMAKE_CURRENT_SOURCE_DIR}/cmake/config.h.cmake
    ${CMAKE_CURRENT_BINARY_DIR}/example/config.h
)

configure_file(
    example.pc.in
    example.pc
    @ONLY
)
"#,
    )
    .unwrap();

    fs::write(
        source.join("cmake/config.h.cmake"),
        r#"
#pragma once

#cmakedefine HAVE_FEATURE 1
#cmakedefine01 HAVE_OTHER_FEATURE
#define VERSION 100
"#,
    )
    .unwrap();

    let headers = load_headers(source, &config()).unwrap();

    assert_eq!(headers.len(), 1);

    let header = &headers[0];

    assert_eq!(header.template, Path::new("cmake/config.h.cmake"));
    assert_eq!(header.output, Path::new("example/config.h"));
    assert_eq!(header.defines, BTreeSet::from(["HAVE_FEATURE".to_owned()]));
    assert_eq!(
        header.undefines,
        BTreeSet::from(["HAVE_OTHER_FEATURE".to_owned()])
    );
}

#[test]
fn resolves_relative_paths() {
    let dir = tempdir().unwrap();
    let source = dir.path();
    let package = source.join("example");

    fs::create_dir(&package).unwrap();

    fs::write(
        package.join("CMakeLists.txt"),
        r#"configure_file("config.h.in" "config.h")"#,
    )
    .unwrap();

    fs::write(package.join("config.h.in"), "#cmakedefine HAVE_FEATURE 1\n").unwrap();

    let headers = load_headers(source, &config()).unwrap();

    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].template, Path::new("example/config.h.in"));
    assert_eq!(headers[0].output, Path::new("example/config.h"));
}

#[test]
fn rejects_missing_template() {
    let dir = tempdir().unwrap();

    fs::write(
        dir.path().join("CMakeLists.txt"),
        "configure_file(missing.h.in config.h)",
    )
    .unwrap();

    assert!(load_headers(dir.path(), &config()).is_err());
}

#[test]
fn discovers_generated_configuration_header() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir(source.join("example")).unwrap();

    fs::write(
        source.join("example/CMakeLists.txt"),
        r#"
configure_file(
    example-config.h.in
    ${CMAKE_CURRENT_BINARY_DIR}/generated/example/example-config.h
)
"#,
    )
    .unwrap();

    fs::write(
        source.join("example/example-config.h.in"),
        r#"
#pragma once

#cmakedefine01 HAVE_FEATURE
#cmakedefine01 HAVE_OTHER_FEATURE
#define LOGGING_@LOGGING_BACKEND@ 1
"#,
    )
    .unwrap();

    let mut config = config();
    config.defines.insert("LOGGING_BACKEND=XLOG".to_owned());

    let headers = load_headers(source, &config).unwrap();

    assert_eq!(headers.len(), 1);

    let header = &headers[0];

    assert_eq!(header.template, Path::new("example/example-config.h.in"));

    assert_eq!(header.output, Path::new("example/example-config.h"));

    assert_eq!(
        header.defines,
        BTreeSet::from(["HAVE_FEATURE".to_owned(), "LOGGING_BACKEND=XLOG".to_owned(),])
    );

    assert_eq!(
        header.undefines,
        BTreeSet::from(["HAVE_OTHER_FEATURE".to_owned()])
    );
}

#[test]
fn parses_commands() {
    let source = r#"
        # Library declaration
        example_add_library(example_core
            SRCS
                Core.cpp
                Utility.cpp
            DEPS
                example_logging
                Folly::folly_io_async_async_socket
            EXPORTED_DEPS
                ${OPENSSL_LIBRARIES}
                fmt::fmt
        )

        add_gtest(test/CoreTest.cpp CoreTest)
    "#;

    let commands = cmake::commands(source).unwrap();

    assert_eq!(commands.len(), 2);

    assert_eq!(commands[0].name, "example_add_library");
    assert_eq!(
        commands[0].args,
        [
            "example_core",
            "SRCS",
            "Core.cpp",
            "Utility.cpp",
            "DEPS",
            "example_logging",
            "Folly::folly_io_async_async_socket",
            "EXPORTED_DEPS",
            "${OPENSSL_LIBRARIES}",
            "fmt::fmt",
        ]
    );

    assert_eq!(commands[1].name, "add_gtest");
    assert_eq!(commands[1].args, ["test/CoreTest.cpp", "CoreTest"]);
}

#[test]
fn parses_quoted_arguments_and_comments() {
    let source = r#"
        # add_library(ignored)
        SET (MESSAGE "Hello (world) #1") # comment
        configure_file(
            "config.h.in"
            "${CMAKE_CURRENT_BINARY_DIR}/config.h"
        )
        if((A OR B) AND C)
        endif()
    "#;

    let commands = cmake::commands(source).unwrap();

    assert_eq!(commands.len(), 4);
    assert_eq!(commands[0].name, "set");
    assert_eq!(commands[0].args, ["MESSAGE", "Hello (world) #1"]);

    assert_eq!(commands[1].name, "configure_file");
    assert_eq!(
        commands[1].args,
        ["config.h.in", "${CMAKE_CURRENT_BINARY_DIR}/config.h"]
    );

    assert_eq!(commands[2].name, "if");
    assert_eq!(commands[3].name, "endif");
    assert!(commands[3].args.is_empty());
}

#[test]
fn rejects_invalid_commands() {
    assert!(cmake::commands("add_library(example").is_err());
    assert!(cmake::commands("set(NAME \"example)").is_err());
    assert!(cmake::commands("add_library(example))").is_err());
}

#[test]
fn discovers_libraries() {
    let source = r#"
        example_add_library(example_core
            SRCS
                Core.cpp
                Utility.cpp
            DEPS
                example_logging
                Folly::folly_string
            EXPORTED_DEPS
                example_config
                ${OPENSSL_LIBRARIES}
                fmt::fmt
        )

        example_add_library(example_utility
            EXPORTED_DEPS
                example_core
        )

        add_subdirectory(test)
    "#;

    let commands = cmake::commands(source).unwrap();
    let targets = cmake::targets(&commands).unwrap();

    assert_eq!(targets.len(), 2);

    let target = &targets[0];

    assert_eq!(target.rule, Rule::Library);
    assert_eq!(target.name, "example_core");
    assert_eq!(target.srcs, ["Core.cpp", "Utility.cpp"]);
    assert_eq!(
        target.deps,
        [
            "example_logging",
            "Folly::folly_string",
            "example_config",
            "${OPENSSL_LIBRARIES}",
            "fmt::fmt",
        ]
    );

    let target = &targets[1];

    assert_eq!(target.rule, Rule::Library);
    assert_eq!(target.name, "example_utility");
    assert!(target.srcs.is_empty());
    assert_eq!(target.deps, ["example_core"]);
}

#[test]
fn rejects_invalid_libraries() {
    let commands = cmake::commands("example_add_library()").unwrap();

    assert!(cmake::targets(&commands).is_err());

    let commands = cmake::commands("example_add_library(core Core.cpp)").unwrap();

    assert!(cmake::targets(&commands).is_err());
}

#[test]
fn discovers_packages() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir_all(source.join("example/core")).unwrap();
    fs::create_dir_all(source.join("example/util")).unwrap();
    fs::create_dir_all(source.join("example/docs")).unwrap();

    fs::write(source.join("CMakeLists.txt"), "add_subdirectory(example)").unwrap();

    fs::write(
        source.join("example/core/CMakeLists.txt"),
        r#"
            example_add_library(example_core
                SRCS
                    Core.cpp
                EXPORTED_DEPS
                    example_util
            )
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/util/CMakeLists.txt"),
        r#"
            example_add_library(example_util
                DEPS
                    fmt::fmt
            )

            example_add_library(example_logging
                EXPORTED_DEPS
                    example_util
            )
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/docs/CMakeLists.txt"),
        "example_add_library(example_docs SRCS Example.cpp)",
    )
    .unwrap();

    let exclude = BTreeSet::from([Path::new("example/docs").to_owned()]);
    let packages = load_packages(source, &exclude).unwrap();

    assert_eq!(packages.len(), 2);
    assert_eq!(packages["example/core"].len(), 1);
    assert_eq!(packages["example/util"].len(), 2);

    let target = &packages["example/core"][0];

    assert_eq!(target.name, "example_core");
    assert_eq!(target.srcs, ["Core.cpp"]);
    assert_eq!(target.deps, ["//example/util:example_util"]);
}

#[test]
fn rejects_duplicate_targets() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    for package in ["first", "second"] {
        let directory = source.join(package);

        fs::create_dir(&directory).unwrap();

        fs::write(
            directory.join("CMakeLists.txt"),
            "example_add_library(example_core SRCS Core.cpp)",
        )
        .unwrap();
    }

    let error = load_packages(source, &BTreeSet::new()).unwrap_err();

    assert!(error.to_string().contains("Duplicate CMake target"));
}

#[test]
fn discovers_configuration_library() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir(source.join("example")).unwrap();

    fs::write(
        source.join("example/CMakeLists.txt"),
        r#"
            configure_file(
                example-config.h.in
                ${CMAKE_CURRENT_BINARY_DIR}/generated/example/example-config.h
            )

            add_library(example_settings INTERFACE)

            target_include_directories(example_settings INTERFACE
                $<BUILD_INTERFACE:${CMAKE_CURRENT_BINARY_DIR}/generated>
                $<INSTALL_INTERFACE:${INCLUDE_INSTALL_DIR}>
            )

            add_library(example_unrelated INTERFACE)

            example_add_library(example_core
                SRCS
                    Core.cpp
                EXPORTED_DEPS
                    example_settings
            )
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/example-config.h.in"),
        "#cmakedefine HAVE_FEATURE\n",
    )
    .unwrap();

    let config = config();
    let project = cmake::discover(source, &config.exclude, &Packages::new()).unwrap();
    let headers = cmake::headers(&project, &config).unwrap();
    let packages = cmake::packages(&mut Sources::new(source), &project, &headers).unwrap();

    let targets = &packages["example"];

    assert_eq!(targets.len(), 2);

    let settings = targets
        .iter()
        .find(|target| target.name == "example_settings")
        .unwrap();

    assert_eq!(settings.rule, Rule::Library);
    assert_eq!(settings.headers, ["example-config.h"]);
    assert!(settings.srcs.is_empty());

    let core = targets
        .iter()
        .find(|target| target.name == "example_core")
        .unwrap();

    assert_eq!(core.deps, ["//example:example_settings"]);
}

#[test]
fn resolves_external_dependencies() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let overlay = root.join("example/1.0.0/overlay/example/io");

    fs::create_dir_all(&overlay).unwrap();

    fs::write(
        overlay.join("BUILD.bazel"),
        r#"cc_library(name = "async_socket")"#,
    )
    .unwrap();

    let source = root.join("source");

    fs::create_dir_all(source.join("client")).unwrap();

    fs::write(
        source.join("client/CMakeLists.txt"),
        r#"
            client_add_library(client_core
                DEPS
                    Example::example_io_async_socket
                    Example::unknown
                    Example::example
                    fmt::fmt
            )
        "#,
    )
    .unwrap();

    let mut config = config();

    config.dependencies.insert(
        "example".to_owned(),
        meta::config::Dependency::Version("1.0.0".to_owned()),
    );

    let mut sources = Sources::new(&source);
    let project = cmake::discover(&source, &config.exclude, &Packages::new()).unwrap();
    let mut packages = cmake::packages(&mut sources, &project, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &Indexes::new(root, &config), &mut sources)
        .unwrap();

    assert_eq!(
        packages["client"][0].deps,
        [
            "@example//example/io:async_socket",
            "Example::unknown",
            "Example::example",
            "fmt::fmt",
        ]
    );
}

#[test]
fn resolves_third_party_dependencies() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("client")).unwrap();

    fs::write(
        root.join("client/CMakeLists.txt"),
        r#"
            client_add_library(client_core
                DEPS
                    fmt::fmt
                    ${OPENSSL_LIBRARIES}
                    Example::Core
                    Unknown::library
                    cares
                    ${GFLAG_DEPENDENCIES}
            )
        "#,
    )
    .unwrap();

    let config: Config = serde_json::from_str(
        r#"{
            "source": {
                "url": "https://example.com/{release}.tar.gz"
            },
            "license": {
                "kinds": ["Apache-2.0"],
                "text": "LICENSE"
            },
            "dependencies": {
                "fmt": "1.0.0",
                "openssl": "1.0.0",
                "example": {
                    "version": "1.0.0",
                    "targets": {
                        "Core": "core"
                    }
                },
                "c-ares": {
                    "version": "1.0.0",
                    "targets": {
                        "cares": "ares"
                    }
                },
                "gflags": {
                    "version": "1.0.0",
                    "targets": {
                        "${GFLAG_DEPENDENCIES}": "gflags"
                    }
                }
            }
        }"#,
    )
    .unwrap();

    let mut sources = Sources::new(root);
    let project = cmake::discover(root, &config.exclude, &Packages::new()).unwrap();
    let mut packages = cmake::packages(&mut sources, &project, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &Indexes::new(root, &config), &mut sources)
        .unwrap();

    assert_eq!(
        packages["client"][0].deps,
        [
            "@fmt",
            "@openssl//:ssl",
            "@openssl//:crypto",
            "@example//:core",
            "Unknown::library",
            "@c-ares//:ares",
            "@gflags",
        ]
    );
}

#[test]
fn discovers_shared_headers() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    for directory in [
        "example/io/detail",
        "example/io/test",
        "example/io/internal",
        "example/io/ssl",
    ] {
        fs::create_dir_all(source.join(directory)).unwrap();
    }

    fs::write(
        source.join("example/CMakeLists.txt"),
        r#"
            file(GLOB_RECURSE EXAMPLE_HEADERS
                "${CMAKE_CURRENT_SOURCE_DIR}/*.h"
            )

            list(FILTER EXAMPLE_HEADERS EXCLUDE REGEX "(^|/)test/")

            example_install_headers(example . ${EXAMPLE_HEADERS})
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/io/CMakeLists.txt"),
        r#"
            example_add_library(example_io
                SRCS
                    Socket.cpp
            )

            example_add_library(example_socket
                EXPORTED_DEPS
                    example_io
            )
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/io/ssl/CMakeLists.txt"),
        "example_add_library(example_ssl SRCS SSL.cpp)",
    )
    .unwrap();

    for header in [
        "example/io/Socket.h",
        "example/io/Socket-inl.h",
        "example/io/detail/SocketImpl.h",
        "example/io/test/SocketTest.h",
        "example/io/internal/Internal.h",
        "example/io/ssl/SSL.h",
    ] {
        fs::write(source.join(header), "").unwrap();
    }

    let exclude = BTreeSet::from([Path::new("example/io/internal").to_owned()]);

    let packages = load_packages(source, &exclude).unwrap();

    assert_eq!(packages.len(), 2);

    let targets = &packages["example/io"];

    assert_eq!(targets.len(), 3);

    let headers = targets
        .iter()
        .find(|target| target.name == "headers")
        .unwrap();

    assert_eq!(
        headers.headers,
        ["Socket-inl.h", "Socket.h", "detail/SocketImpl.h"]
    );

    assert!(headers.deps.is_empty());

    let library = targets
        .iter()
        .find(|target| target.name == "example_io")
        .unwrap();

    assert_eq!(library.deps, ["//example/io:headers"]);

    let socket = targets
        .iter()
        .find(|target| target.name == "example_socket")
        .unwrap();

    assert_eq!(
        socket.deps,
        ["//example/io:example_io", "//example/io:headers"]
    );

    let ssl = packages["example/io/ssl"]
        .iter()
        .find(|target| target.name == "headers")
        .unwrap();

    assert_eq!(ssl.headers, ["SSL.h"]);
}

#[test]
fn resolves_aggregate_dependency() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let overlay = root.join("example/1.0.0/overlay/example/io");

    fs::create_dir_all(&overlay).unwrap();

    fs::write(
        overlay.join("BUILD.bazel"),
        r#"
cc_library(
    name = "socket",
    hdrs = ["Socket.h"],
    include_prefix = "example/io",
)
"#,
    )
    .unwrap();

    let source = root.join("source");

    fs::create_dir_all(source.join("client")).unwrap();

    fs::write(
        source.join("client/CMakeLists.txt"),
        r#"
            client_add_library(client_core
                SRCS
                    Client.cpp
                DEPS
                    example::example
            )
        "#,
    )
    .unwrap();

    fs::write(
        source.join("client/Client.cpp"),
        "#include <example/io/Socket.h>\n",
    )
    .unwrap();

    let mut config = config();

    config.dependencies.insert(
        "example".to_owned(),
        meta::config::Dependency::Version("1.0.0".to_owned()),
    );

    let mut sources = Sources::new(&source);
    let project = cmake::discover(&source, &config.exclude, &Packages::new()).unwrap();
    let mut packages = cmake::packages(&mut sources, &project, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &Indexes::new(root, &config), &mut sources)
        .unwrap();

    assert_eq!(packages["client"][0].deps, ["@example//example/io:socket"]);
}

#[test]
fn discovers_tests() {
    let source = r#"
        macro(add_unit_test source name)
            add_executable(${name} ${source} test/TestMain.cpp)

            target_link_libraries(
                ${name}
                PRIVATE
                example
                Folly::folly_init_init
                ${LIBGMOCK_LIBRARIES}
            )

            add_test(${name} bin/${name})
        endmacro(add_unit_test)

        add_unit_test(io/test/SocketTest.cpp SocketTest)

        add_unit_test(
            util/test/UtilityTest.cpp
            UtilityTest
        )

        # add_unit_test(test/DisabledTest.cpp DisabledTest)

        add_executable(Example example.cpp)
    "#;

    let commands = cmake::commands(source).unwrap();
    let targets = cmake::tests(&commands).unwrap();

    assert_eq!(targets.len(), 2);

    let target = &targets[0];

    assert_eq!(target.rule, Rule::Test);
    assert_eq!(target.name, "SocketTest");
    assert_eq!(target.srcs, ["io/test/SocketTest.cpp", "test/TestMain.cpp"]);
    assert_eq!(target.test_main.as_deref(), Some(""));

    let target = &targets[1];

    assert_eq!(target.name, "UtilityTest");
    assert_eq!(
        target.srcs,
        ["util/test/UtilityTest.cpp", "test/TestMain.cpp"]
    );
    assert_eq!(
        target.deps,
        ["example", "Folly::folly_init_init", "${LIBGMOCK_LIBRARIES}",]
    );
}

#[test]
fn discovers_tests_without_main() {
    let source = r#"
        macro(register_test name source)
            add_executable(${name} ${source} test/Utility.cpp)
            add_test(${name} bin/${name})
        endmacro()

        register_test(SocketTest io/test/SocketTest.cpp)
    "#;

    let commands = cmake::commands(source).unwrap();
    let targets = cmake::tests(&commands).unwrap();

    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].name, "SocketTest");
    assert_eq!(targets[0].test_main, None);
}

#[test]
fn rejects_invalid_test_arguments() {
    let source = r#"
        macro(add_unit_test source name)
            add_executable(${name} ${source})
            add_test(${name} bin/${name})
        endmacro()

        add_unit_test(SocketTest.cpp)
    "#;

    let commands = cmake::commands(source).unwrap();

    assert!(cmake::tests(&commands).is_err());
}

#[test]
fn discovers_monolithic_library() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir_all(source.join("example/io")).unwrap();
    fs::create_dir_all(source.join("example/util")).unwrap();

    fs::write(
        source.join("example/CMakeLists.txt"),
        r#"
            project("example" LANGUAGES CXX)

            add_subdirectory(io)
            add_subdirectory(util)

            example_create_monolithic_library()
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/io/CMakeLists.txt"),
        r#"
            example_add_library(example_io
                SRCS
                    Socket.cpp
            )
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/util/CMakeLists.txt"),
        r#"
            example_add_library(example_util
                EXPORTED_DEPS
                    fmt::fmt
            )
        "#,
    )
    .unwrap();

    let packages = load_packages(source, &BTreeSet::new()).unwrap();

    assert_eq!(packages.len(), 3);

    let target = &packages["example"][0];

    assert_eq!(target.rule, Rule::Library);
    assert_eq!(target.name, "example");
    assert!(target.srcs.is_empty());
    assert!(target.headers.is_empty());

    assert_eq!(
        target.deps,
        ["//example/io:example_io", "//example/util:example_util",]
    );
}

#[test]
fn skips_implicit_monolithic_library() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir_all(source.join("example/io")).unwrap();

    fs::write(
        source.join("example/CMakeLists.txt"),
        r#"
            project(example LANGUAGES CXX)
            add_subdirectory(io)
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/io/CMakeLists.txt"),
        "example_add_library(example_io SRCS Socket.cpp)",
    )
    .unwrap();

    let packages = load_packages(source, &BTreeSet::new()).unwrap();

    assert_eq!(packages.len(), 1);
    assert!(packages.contains_key("example/io"));
    assert!(!packages.contains_key("example"));
}

#[test]
fn resolves_cmake_variables() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::write(
        root.join("CMakeLists.txt"),
        r#"
            example_add_library(example_core
                DEPS
                    ${LIBEVENT_LIB}
                    ${UNKNOWN_LIBRARY}
            )
        "#,
    )
    .unwrap();

    let mut config = config();

    config.dependencies.insert(
        "libevent".to_owned(),
        meta::config::Dependency::Detailed {
            version: "1.0.0".to_owned(),
            targets: std::collections::BTreeMap::from([(
                "${LIBEVENT_LIB}".to_owned(),
                "event_core".to_owned(),
            )]),
        },
    );

    let mut sources = Sources::new(root);
    let project = cmake::discover(root, &config.exclude, &Packages::new()).unwrap();
    let mut packages = cmake::packages(&mut sources, &project, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &Indexes::new(root, &config), &mut sources)
        .unwrap();

    assert_eq!(
        packages[""][0].deps,
        ["@libevent//:event_core", "${UNKNOWN_LIBRARY}"]
    );
}

#[test]
fn resolves_test_include_dependencies() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    let overlay = root.join("example/1.0.0/overlay/example");

    fs::create_dir_all(&overlay).unwrap();

    fs::write(
        overlay.join("BUILD.bazel"),
        r#"
cc_library(
    name = "init",
    hdrs = ["Init.h"],
    include_prefix = "example",
)

cc_library(
    name = "testing",
    hdrs = ["Testing.h"],
    include_prefix = "example",
)
"#,
    )
    .unwrap();

    let source = root.join("source");

    fs::create_dir_all(source.join("client/test")).unwrap();

    fs::write(
        source.join("client/CMakeLists.txt"),
        r#"
            macro(add_unit_test source name)
                add_executable(${name} ${source} test/TestMain.cpp)
                target_link_libraries(${name} Example::example_init)
                add_test(${name} bin/${name})
            endmacro()

            add_unit_test(test/ClientTest.cpp ClientTest)
        "#,
    )
    .unwrap();

    fs::write(
        source.join("client/test/TestMain.cpp"),
        r#"
            #include <example/Init.h>
            #include <example/Testing.h>
        "#,
    )
    .unwrap();

    fs::write(
        source.join("client/test/ClientTest.cpp"),
        "#include <example/Testing.h>\n",
    )
    .unwrap();

    let mut config = config();

    config.dependencies.insert(
        "example".to_owned(),
        meta::config::Dependency::Version("1.0.0".to_owned()),
    );

    let mut sources = Sources::new(&source);
    let project = cmake::discover(&source, &config.exclude, &Packages::new()).unwrap();
    let mut packages = cmake::packages(&mut sources, &project, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &Indexes::new(root, &config), &mut sources)
        .unwrap();

    let target = &packages["client"][0];

    assert_eq!(target.rule, Rule::Test);
    assert_eq!(target.deps.len(), 2);
    assert!(target.deps.contains(&"@example//example:init".to_owned()));
    assert!(
        target
            .deps
            .contains(&"@example//example:testing".to_owned())
    );
}

#[test]
fn discovers_shared_test_main() {
    let dir = tempdir().unwrap();
    let root = dir.path();
    let source = root.join("source");

    fs::create_dir_all(source.join("cmake")).unwrap();
    fs::create_dir_all(source.join("example/test")).unwrap();

    fs::write(
        source.join("cmake/ExampleTest.cmake"),
        r#"
function(example_add_test)
    add_executable(${TEST_TARGET}
        "${TEST_SOURCES}"
        "${EXAMPLE_ROOT}/example/test/TestMain.cpp"
    )
endfunction()
"#,
    )
    .unwrap();

    fs::write(
        source.join("example/test/TestMain.cpp"),
        "#include <example/init/Init.h>",
    )
    .unwrap();

    let overlay = root.join("example/1.0.0/overlay/example/init");

    fs::create_dir_all(&overlay).unwrap();

    fs::write(
        overlay.join("BUILD.bazel"),
        r#"
cc_library(
    name = "init",
    hdrs = ["Init.h"],
    include_prefix = "example/init",
)
"#,
    )
    .unwrap();

    let mut config = config();

    config.dependencies.insert(
        "example".to_owned(),
        meta::config::Dependency::Version("1.0.0".to_owned()),
    );

    let mut packages = Packages::new();

    packages.insert(
        "example/test".to_owned(),
        vec![Target::new(Rule::Test, "example_test")],
    );

    let project = cmake::discover(&source, &config.exclude, &packages).unwrap();
    cmake::discover_test_main(
        &project,
        &mut Sources::new(&source),
        &mut packages,
        &Indexes::new(root, &config),
    )
    .unwrap();

    let targets = &packages["example/test"];

    assert_eq!(targets.len(), 2);
    assert_eq!(targets[1].name, "test_main");
    assert_eq!(targets[1].rule, Rule::Library);
    assert_eq!(targets[1].srcs, ["TestMain.cpp"]);
    assert_eq!(targets[1].deps, ["@example//example/init:init"]);

    assert_eq!(
        meta::translate::test_main(&packages).as_deref(),
        Some("//example/test:test_main")
    );
}

#[test]
fn preserves_existing_test_main() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/test")).unwrap();

    fs::write(
        root.join("Test.cmake"),
        r#"
function(example_add_test)
    add_executable(${TARGET}
        "${ROOT}/example/test/TestMain.cpp"
    )
endfunction()
"#,
    )
    .unwrap();

    fs::write(root.join("example/test/TestMain.cpp"), "").unwrap();

    let mut packages = Packages::new();

    packages.insert(
        "example/common".to_owned(),
        vec![Target::new(Rule::Library, "test_main")],
    );

    packages.insert(
        "example/test".to_owned(),
        vec![Target::new(Rule::Test, "example_test")],
    );

    let config = config();
    let project = cmake::discover(root, &config.exclude, &packages).unwrap();
    cmake::discover_test_main(
        &project,
        &mut Sources::new(root),
        &mut packages,
        &Indexes::new(root, &config),
    )
    .unwrap();

    assert_eq!(packages["example/test"].len(), 1);

    assert_eq!(
        meta::translate::test_main(&packages).as_deref(),
        Some("//example/common:test_main")
    );
}

#[test]
fn excludes_libraries_from_monolith() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir_all(source.join("example/tools")).unwrap();

    fs::write(
        source.join("example/CMakeLists.txt"),
        r#"
            project(example)

            example_add_library(example_core
                SRCS
                    Core.cpp
            )

            example_create_monolithic_library()
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/tools/CMakeLists.txt"),
        r#"
            example_add_library(example_tool
                EXCLUDE_FROM_MONOLITH
                SRCS
                    Tool.cpp
                EXPORTED_DEPS
                    example
            )
        "#,
    )
    .unwrap();

    let packages = load_packages(source, &BTreeSet::new()).unwrap();

    let aggregate = packages["example"]
        .iter()
        .find(|target| target.name == "example")
        .unwrap();

    assert_eq!(aggregate.deps, ["//example:example_core"]);

    let tool = &packages["example/tools"][0];

    assert_eq!(tool.name, "example_tool");
    assert_eq!(tool.srcs, ["Tool.cpp"]);
    assert_eq!(tool.deps, ["//example:example"]);
}

#[test]
fn discovers_compatibility_aliases() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::create_dir_all(source.join("cmake")).unwrap();

    fs::write(
        source.join("cmake/ExampleCompatAliases.cmake"),
        r#"
            macro(example_compat_alias _name)
                add_library(${_name} INTERFACE)
                target_link_libraries(${_name} INTERFACE ${ARGN})
            endmacro()

            example_compat_alias(example_client
                example_client_client
                example_logging
            )

            example_compat_alias(example_server
                example_server_server
            )
        "#,
    )
    .unwrap();

    let targets = cmake::discover(source, &BTreeSet::new(), &Packages::new())
        .unwrap()
        .aliases;

    assert_eq!(targets.len(), 2);

    assert_eq!(targets[0].rule, Rule::Library);
    assert_eq!(targets[0].name, "example_client");
    assert_eq!(
        targets[0].deps,
        ["example_client_client", "example_logging"]
    );

    assert_eq!(targets[1].rule, Rule::Library);
    assert_eq!(targets[1].name, "example_server");
    assert_eq!(targets[1].deps, ["example_server_server"]);

    assert!(targets[0].srcs.is_empty());
    assert!(targets[0].headers.is_empty());
}

#[test]
fn rejects_invalid_compatibility_aliases() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    let path = source.join("ExampleCompatAliases.cmake");

    for contents in [
        "example_compat_alias()",
        "example_compat_alias(example_client)",
    ] {
        fs::write(&path, contents).unwrap();

        assert!(cmake::discover(source, &BTreeSet::new(), &Packages::new()).is_err());
    }
}

#[test]
fn resolves_compatibility_aliases() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::write(
        source.join("ExampleCompatAliases.cmake"),
        r#"
            example_compat_alias(example_client
                example_client_client
                example_logging_logger
            )
        "#,
    )
    .unwrap();

    let mut packages = Packages::new();

    packages.insert(
        "transport/client".to_owned(),
        vec![Target::new(Rule::Library, "client")],
    );

    packages.insert(
        "transport/logging".to_owned(),
        vec![Target::new(Rule::Library, "logger")],
    );

    let aliases = cmake::discover(source, &BTreeSet::new(), &Packages::new())
        .unwrap()
        .aliases;
    cmake::apply_compatibility_aliases(aliases, "example", &mut packages).unwrap();

    let alias = &packages[""][0];

    assert_eq!(alias.name, "example_client");
    assert_eq!(alias.rule, Rule::Library);

    assert_eq!(
        alias.deps,
        ["//transport/client:client", "//transport/logging:logger",]
    );
}

#[test]
fn resolves_local_compatibility_dependencies() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::write(
        source.join("ExampleCompatAliases.cmake"),
        r#"
            example_compat_alias(example_transport
                example_http_transport
            )
        "#,
    )
    .unwrap();

    let mut packages = Packages::new();

    packages.insert(
        "example/http".to_owned(),
        vec![Target::new(Rule::Library, "example_http_transport")],
    );

    let mut client = Target::new(Rule::Library, "example_client");
    client.deps.push("example_transport".to_owned());

    packages.insert("example/client".to_owned(), vec![client]);

    let aliases = cmake::discover(source, &BTreeSet::new(), &Packages::new())
        .unwrap()
        .aliases;
    cmake::apply_compatibility_aliases(aliases, "example", &mut packages).unwrap();

    assert_eq!(
        packages[""][0].deps,
        ["//example/http:example_http_transport"]
    );

    assert_eq!(packages["example/client"][0].deps, ["//:example_transport"]);
}

#[test]
fn skips_incomplete_compatibility_aliases() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::write(
        source.join("ExampleCompatAliases.cmake"),
        r#"
            example_compat_alias(example_client
                example_core
                example_missing
            )
        "#,
    )
    .unwrap();

    let mut packages = Packages::new();

    packages.insert(
        "example".to_owned(),
        vec![Target::new(Rule::Library, "core")],
    );

    let aliases = cmake::discover(source, &BTreeSet::new(), &Packages::new())
        .unwrap()
        .aliases;
    cmake::apply_compatibility_aliases(aliases, "example", &mut packages).unwrap();

    assert!(!packages.contains_key(""));
}

#[test]
fn discovers_nested_monolithic_library() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::create_dir_all(source.join("example/lib/io")).unwrap();

    fs::write(
        source.join("CMakeLists.txt"),
        r#"
            project(example)
            add_subdirectory(example)
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/lib/CMakeLists.txt"),
        r#"
            example_create_monolithic_library()

            target_link_libraries(example
                PUBLIC
                    Other::transport
                    Other::client
            )

            target_link_libraries(example
                INTERFACE
                    Other::definitions
            )

            target_link_libraries(unrelated
                PRIVATE
                    Other::unrelated
            )
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/lib/io/CMakeLists.txt"),
        r#"
            example_add_library(example_io
                SRCS
                    Socket.cpp
            )
        "#,
    )
    .unwrap();

    let packages = load_packages(source, &BTreeSet::new()).unwrap();

    let target = packages["example/lib"]
        .iter()
        .find(|target| target.name == "example")
        .unwrap();

    assert_eq!(target.rule, Rule::Library);

    assert_eq!(
        target.deps,
        [
            "//example/lib/io:example_io",
            "Other::transport",
            "Other::client",
            "Other::definitions",
        ]
    );
}

#[test]
fn discovers_interface_libraries() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::create_dir_all(source.join("example")).unwrap();

    fs::write(
        source.join("example/CMakeLists.txt"),
        r#"
            example_add_library(example_server)
            example_add_library(example_logging)

            add_library(examplehttpserver INTERFACE)

            target_link_libraries(examplehttpserver INTERFACE
                example_server
                example_logging
            )

            add_library(example::examplehttpserver
                ALIAS examplehttpserver
            )

            example_create_monolithic_library()
        "#,
    )
    .unwrap();

    let packages = load_packages(source, &BTreeSet::new()).unwrap();

    let targets = &packages["example"];

    let interface = targets
        .iter()
        .find(|target| target.name == "examplehttpserver")
        .unwrap();

    assert_eq!(interface.rule, Rule::Library);
    assert!(interface.srcs.is_empty());
    assert!(interface.headers.is_empty());

    assert_eq!(
        interface.deps,
        ["//example:example_server", "//example:example_logging",]
    );

    let aggregate = targets
        .iter()
        .find(|target| target.name == "example")
        .unwrap();

    assert_eq!(
        aggregate.deps,
        ["//example:example_server", "//example:example_logging",]
    );

    assert_eq!(targets.len(), 4);
}

#[test]
fn skips_empty_interface_libraries() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::write(
        source.join("CMakeLists.txt"),
        r#"
            add_library(example_config INTERFACE)

            target_include_directories(example_config INTERFACE
                ${CMAKE_CURRENT_BINARY_DIR}
            )

            add_library(example::config ALIAS example_config)
        "#,
    )
    .unwrap();

    let packages = load_packages(source, &BTreeSet::new()).unwrap();

    assert!(packages.is_empty());
}

#[test]
fn resolves_deferred_dependencies() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::create_dir_all(source.join("example/lib")).unwrap();

    fs::write(
        source.join("example/CMakeLists.txt"),
        r#"
            example_resolve_deferred_dependencies()
        "#,
    )
    .unwrap();

    fs::write(
        source.join("example/lib/CMakeLists.txt"),
        r#"
            example_add_library(example_core)

            example_add_library(example_client
                DEPS
                    example_core
                    example_missing
                    example-generated
                    Other::library
                EXPORTED_DEPS
                    example_unavailable
            )
        "#,
    )
    .unwrap();

    let packages = load_packages(source, &BTreeSet::new()).unwrap();

    let client = packages["example/lib"]
        .iter()
        .find(|target| target.name == "example_client")
        .unwrap();

    assert_eq!(
        client.deps,
        [
            "//example/lib:example_core",
            "example-generated",
            "Other::library",
        ]
    );
}

#[test]
fn preserves_non_deferred_dependencies() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::write(
        source.join("CMakeLists.txt"),
        r#"
            example_add_library(example_client
                DEPS
                    example_missing
            )
        "#,
    )
    .unwrap();

    let packages = load_packages(source, &BTreeSet::new()).unwrap();

    assert_eq!(packages[""][0].deps, ["example_missing"]);
}

#[test]
fn preserves_deferred_compatibility_aliases() {
    let directory = tempdir().unwrap();
    let source = directory.path();

    fs::write(
        source.join("CMakeLists.txt"),
        r#"
            example_add_library(example_core)

            example_add_library(example_client
                DEPS
                    example_transport
            )

            example_resolve_deferred_dependencies()
        "#,
    )
    .unwrap();

    fs::write(
        source.join("ExampleCompatAliases.cmake"),
        r#"
            example_compat_alias(example_transport
                example_core
            )
        "#,
    )
    .unwrap();

    let exclude = BTreeSet::new();
    let project = cmake::discover(source, &exclude, &Packages::new()).unwrap();
    fs::remove_file(source.join("ExampleCompatAliases.cmake")).unwrap();
    let mut packages = cmake::packages(&mut Sources::new(source), &project, &[]).unwrap();

    cmake::apply_compatibility_aliases(project.aliases, "example", &mut packages).unwrap();

    assert_eq!(packages[""][1].deps, ["//:example_transport"]);
}

#[test]
fn collects_private_compile_definitions() {
    let commands = cmake::commands(
        r#"
        example_add_library(example_parser
            SRCS parser.cpp
        )

        target_compile_definitions(
            example_parser_obj
            PRIVATE
                STRICT_URL=1
                ENABLE_FEATURE
                -DEXISTING=1
        )
        "#,
    )
    .unwrap();

    let targets = cmake::targets(&commands).unwrap();

    assert_eq!(
        targets[0].compiler_flags,
        ["-DSTRICT_URL=1", "-DENABLE_FEATURE", "-DEXISTING=1"]
    );
}

#[test]
fn collects_direct_compile_definitions() {
    let commands = cmake::commands(
        r#"
        example_add_library(example_parser
            SRCS parser.cpp
        )

        target_compile_definitions(
            example_parser
            PRIVATE STRICT_URL=1
        )

        target_compile_definitions(
            example_parser
            PRIVATE STRICT_URL=1
        )
        "#,
    )
    .unwrap();

    let targets = cmake::targets(&commands).unwrap();

    assert_eq!(targets[0].compiler_flags, ["-DSTRICT_URL=1"]);
}

#[test]
fn skips_non_private_compile_definitions() {
    let commands = cmake::commands(
        r#"
        example_add_library(example_parser
            SRCS parser.cpp
        )

        target_compile_definitions(
            example_parser
            PUBLIC PUBLIC_FEATURE
            PRIVATE PRIVATE_FEATURE
            INTERFACE INTERFACE_FEATURE
        )
        "#,
    )
    .unwrap();

    let targets = cmake::targets(&commands).unwrap();

    assert_eq!(targets[0].compiler_flags, ["-DPRIVATE_FEATURE"]);
}

#[test]
fn discovers_repository_source_packages() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/lib")).unwrap();
    fs::create_dir_all(root.join("example/external/parser")).unwrap();

    fs::write(
        root.join("example/lib/CMakeLists.txt"),
        r#"
            example_add_library(example_parser
                SRCS
                    ${EXAMPLE_FBCODE_ROOT}/example/external/parser/parser.cpp
            )
        "#,
    )
    .unwrap();

    fs::write(root.join("example/external/parser/parser.cpp"), "").unwrap();

    fs::write(root.join("example/external/parser/parser.h"), "").unwrap();

    let packages = load_packages(root, &config().exclude).unwrap();

    let parser = &packages["example/lib"][0];

    assert_eq!(parser.deps, ["//example/external/parser:headers"]);

    let headers = &packages["example/external/parser"][0];

    assert_eq!(headers.name, "headers");
    assert_eq!(headers.headers, ["parser.h"]);
}

#[test]
fn rejects_missing_repository_source() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/lib")).unwrap();

    fs::write(
        root.join("example/lib/CMakeLists.txt"),
        r#"
            example_add_library(example_parser
                SRCS
                    ${EXAMPLE_FBCODE_ROOT}/example/external/parser/parser.cpp
            )
        "#,
    )
    .unwrap();

    assert!(load_packages(root, &config().exclude).is_err());
}

#[test]
fn discovers_named_tests() {
    let commands = cmake::commands(
        r#"
        example_add_test(TARGET CodecTests
            SOURCES
                CodecTest.cpp
                ParserTest.cpp
            DEPENDS
                example_codec
                testmain
        )
        "#,
    )
    .unwrap();

    let targets = cmake::tests(&commands).unwrap();

    assert_eq!(targets.len(), 1);

    let target = &targets[0];

    assert_eq!(target.rule, meta::target::Rule::Test);
    assert_eq!(target.name, "CodecTests");
    assert_eq!(target.srcs, ["CodecTest.cpp", "ParserTest.cpp"]);
    assert_eq!(
        target.deps,
        [
            "example_codec",
            "testmain",
            "${LIBGMOCK_LIBRARIES}",
            "${GLOG_LIBRARY}",
        ]
    );
    assert_eq!(target.test_main.as_deref(), Some(""));
}

#[test]
fn discovers_named_test_with_default_source() {
    let commands = cmake::commands(
        r#"
        example_add_test(TARGET AcceptorTest DEPENDS example testmain)
        "#,
    )
    .unwrap();

    let targets = cmake::tests(&commands).unwrap();

    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].name, "AcceptorTest");
    assert_eq!(targets[0].srcs, ["AcceptorTest.cpp"]);
    assert_eq!(
        targets[0].deps,
        [
            "example",
            "testmain",
            "${LIBGMOCK_LIBRARIES}",
            "${GLOG_LIBRARY}",
        ]
    );
}

#[test]
fn discovers_named_test_without_main_dependency() {
    let commands = cmake::commands(
        r#"
        example_add_test(TARGET ExampleTest
            SOURCES ExampleTest.cpp
            DEPENDS example
        )
        "#,
    )
    .unwrap();

    let targets = cmake::tests(&commands).unwrap();

    assert_eq!(targets[0].test_main, None);
}

#[test]
fn rejects_missing_named_test_target() {
    let commands = cmake::commands(
        r#"
        example_add_test(TARGET)
        "#,
    )
    .unwrap();

    assert!(cmake::tests(&commands).is_err());
}

#[test]
fn discovers_ordinary_test_libraries() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/test")).unwrap();

    fs::write(
        root.join("example/test/CMakeLists.txt"),
        r#"
        add_library(testmain TestMain.cpp)
        target_link_libraries(testmain PUBLIC Folly::folly)

        add_library(testutils STATIC TestUtils.cpp)
        target_link_libraries(testutils PUBLIC testmain)

        example_add_test(TARGET ExampleTest
            SOURCES ExampleTest.cpp
            DEPENDS testutils testmain
        )
        "#,
    )
    .unwrap();

    for file in ["TestMain.cpp", "TestUtils.cpp", "ExampleTest.cpp"] {
        fs::write(root.join("example/test").join(file), "").unwrap();
    }

    let packages = load_packages(root, &config().exclude).unwrap();
    let targets = &packages["example/test"];

    let main = targets
        .iter()
        .find(|target| target.name == "testmain")
        .unwrap();

    assert_eq!(main.srcs, ["TestMain.cpp"]);
    assert_eq!(main.deps, ["Folly::folly"]);

    let utils = targets
        .iter()
        .find(|target| target.name == "testutils")
        .unwrap();

    assert_eq!(utils.srcs, ["TestUtils.cpp"]);
    assert_eq!(utils.deps, ["//example/test:testmain"]);

    let test = targets
        .iter()
        .find(|target| target.name == "ExampleTest")
        .unwrap();

    assert!(test.deps.iter().any(|dep| dep == "//example/test:testmain"));

    assert!(
        test.deps
            .iter()
            .any(|dep| dep == "//example/test:testutils")
    );

    assert_eq!(test.test_main.as_deref(), Some(""));
}

#[test]
fn resolves_test_library_alias() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/server/test")).unwrap();

    fs::write(
        root.join("example/server/CMakeLists.txt"),
        r#"
        example_add_library(example_http_server
            SRCS Server.cpp
        )
        "#,
    )
    .unwrap();

    fs::write(
        root.join("example/server/test/CMakeLists.txt"),
        r#"
        example_add_test(TARGET ServerTest
            DEPENDS exampleserver
        )
        "#,
    )
    .unwrap();

    fs::write(root.join("example/server/Server.cpp"), "").unwrap();
    fs::write(root.join("example/server/test/ServerTest.cpp"), "").unwrap();

    let packages = load_packages(root, &config().exclude).unwrap();

    let test = &packages["example/server/test"][0];

    assert!(
        test.deps
            .iter()
            .any(|dep| dep == "//example/server:example_http_server")
    );
}

#[test]
fn preserves_ambiguous_test_library_alias() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/server/test")).unwrap();

    fs::write(
        root.join("example/server/CMakeLists.txt"),
        r#"
        example_add_library(example_server_a
            SRCS Server.cpp
        )

        example_add_library(example_server_b
            SRCS Server.cpp
        )
        "#,
    )
    .unwrap();

    fs::write(
        root.join("example/server/test/CMakeLists.txt"),
        r#"
        example_add_test(TARGET ServerTest
            DEPENDS exampleserver
        )
        "#,
    )
    .unwrap();

    fs::write(root.join("example/server/Server.cpp"), "").unwrap();
    fs::write(root.join("example/server/test/ServerTest.cpp"), "").unwrap();

    let packages = load_packages(root, &config().exclude).unwrap();

    let test = &packages["example/server/test"][0];

    assert!(test.deps.iter().any(|dep| dep == "exampleserver"));
}

#[test]
fn reuses_dependency_index_across_passes() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let overlay = root.join("example/1/overlay/example");
    let source = root.join("source");
    fs::create_dir_all(&overlay)?;
    fs::create_dir_all(source.join("client"))?;
    let build = overlay.join("BUILD.bazel");
    fs::write(
        &build,
        r#"
cc_library(name = "socket", hdrs = ["Socket.h"], deps = [":base"])
cc_library(name = "base", hdrs = ["Base.h"])
cc_library(name = "extra", hdrs = ["Extra.h"])
"#,
    )?;
    fs::write(
        source.join("client/Client.cpp"),
        "#include <example/Base.h>\n#include <example/Extra.h>\n",
    )?;
    let mut config = config();
    config.dependencies.insert(
        "example".to_owned(),
        meta::config::Dependency::Version("1".to_owned()),
    );
    let indexes = Indexes::new(root, &config);
    let mut target = Target::new(Rule::Library, "client");
    target.srcs.push("Client.cpp".to_owned());
    target.deps.push("example::example_socket".to_owned());
    let mut packages = Packages::new();
    packages.insert("client".to_owned(), vec![target]);

    let mut sources = Sources::new(&source);
    cmake::external_dependencies(&mut packages, &indexes, &mut sources)?;
    assert_eq!(packages["client"][0].deps, ["@example//example:socket"]);

    fs::write(&build, "cc_library(")?;
    meta::include::external_dependencies(&mut sources, &mut packages, &indexes)?;
    assert_eq!(
        packages["client"][0].deps,
        ["@example//example:socket", "@example//example:extra"]
    );

    let fresh = Indexes::new(root, &config);
    assert!(fresh.get("example").is_err());
    fs::write(&build, r#"cc_library(name = "updated")"#)?;
    let updated = fresh.get("example")?.unwrap();
    assert!(updated.targets.contains_key("example_updated"));
    Ok(())
}

#[test]
fn reuses_discovered_commands() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let config = config();
    let file = root.join("CMakeLists.txt");
    fs::write(
        &file,
        r#"
configure_file(config.h.in config.h)
example_add_library(example_core)
add_custom_command(OUTPUT ${EXAMPLE_GENERATED_ROOT}/Generated.h COMMAND generate.sh)
"#,
    )?;
    fs::write(root.join("config.h.in"), "#cmakedefine HAVE_FEATURE 1")?;
    let project = cmake::discover(root, &config.exclude, &Packages::new())?;
    fs::write(&file, "add_library(")?;

    let headers = cmake::headers(&project, &config)?;
    assert_eq!(headers.len(), 1);
    let generators = meta::generate::discover(&project)?;
    assert!(generators.outputs.contains(Path::new("Generated.h")));
    let packages = cmake::packages(&mut Sources::new(root), &project, &headers)?;
    assert_eq!(packages[""][0].name, "example_core");
    assert!(cmake::discover(root, &config.exclude, &Packages::new()).is_err());
    Ok(())
}

#[test]
fn buck_discovery_skips_unrelated_cmake_syntax() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let root = dir.path();
    let config = config();
    let buck = Packages::from([(
        "example".to_owned(),
        vec![Target::new(Rule::Library, "test_main")],
    )]);
    fs::write(root.join("Test.cmake"), "add_executable(TestMain.cpp")?;
    fs::write(
        root.join("CMakeLists.txt"),
        "configure_file(config.h.in config.h)\nunsupported(",
    )?;
    fs::write(root.join("config.h.in"), "#cmakedefine HAVE_FEATURE 1")?;

    let project = cmake::discover(root, &config.exclude, &buck)?;
    assert_eq!(cmake::headers(&project, &config)?.len(), 1);
    Ok(())
}
