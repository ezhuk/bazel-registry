use meta::cmake;
use meta::config::Config;
use meta::target::{Packages, Rule, Target};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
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

    let headers = cmake::headers(source, &config()).unwrap();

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

    let headers = cmake::headers(source, &config()).unwrap();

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

    assert!(cmake::headers(dir.path(), &config()).is_err());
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

    let headers = cmake::headers(source, &config).unwrap();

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
    let packages = cmake::packages(source, &exclude, &[]).unwrap();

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

    let error = cmake::packages(source, &BTreeSet::new(), &[]).unwrap_err();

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
    let headers = cmake::headers(source, &config).unwrap();
    let packages = cmake::packages(source, &config.exclude, &headers).unwrap();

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

    let mut packages = cmake::packages(&source, &config.exclude, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &config, root, &source).unwrap();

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
                }
            }
        }"#,
    )
    .unwrap();

    let mut packages = cmake::packages(root, &config.exclude, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &config, root, root).unwrap();

    assert_eq!(
        packages["client"][0].deps,
        [
            "@fmt",
            "@openssl//:ssl",
            "@openssl//:crypto",
            "@example//:core",
            "Unknown::library",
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

    let packages = cmake::packages(source, &exclude, &[]).unwrap();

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

    let mut packages = cmake::packages(&source, &config.exclude, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &config, root, &source).unwrap();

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

    let packages = cmake::packages(source, &BTreeSet::new(), &[]).unwrap();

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

    let packages = cmake::packages(source, &BTreeSet::new(), &[]).unwrap();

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

    let mut packages = cmake::packages(root, &config.exclude, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &config, root, root).unwrap();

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

    let mut packages = cmake::packages(&source, &config.exclude, &[]).unwrap();

    cmake::external_dependencies(&mut packages, &config, root, &source).unwrap();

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

    cmake::discover_test_main(&source, &mut packages, &config, root).unwrap();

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

    cmake::discover_test_main(root, &mut packages, &config(), root).unwrap();

    assert_eq!(packages["example/test"].len(), 1);

    assert_eq!(
        meta::translate::test_main(&packages).as_deref(),
        Some("//example/common:test_main")
    );
}
