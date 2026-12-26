use meta::include;
use meta::overlay::Index;
use meta::target::{Rule, Target};
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use tempfile::tempdir;

#[test]
fn discovers_includes() {
    let source = r#"
        #include <example/Core.h>
        #include "example/Utility.h"
        # include <example/Socket.h>
        #include <vector> // Standard library
        // #include <ignored.h>
        #define EXAMPLE 1
    "#;

    let headers = include::includes(source).collect::<Vec<_>>();

    assert_eq!(
        headers,
        [
            "example/Core.h",
            "example/Utility.h",
            "example/Socket.h",
            "vector",
        ]
    );
}

#[test]
fn resolves_dependencies() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::write(
        root.join("Client.cpp"),
        r#"
            #include <example/Core.h>
            #include <example/Utility.h>
            #include <vector>
        "#,
    )
    .unwrap();

    fs::write(
        root.join("Client.h"),
        r#"
            #include <example/Core.h>
            #include <example/Socket.h>
        "#,
    )
    .unwrap();

    let mut index = Index::default();

    for (header, label) in [
        ("example/Core.h", "@example//example:core"),
        ("example/Utility.h", "@example//example:core"),
        ("example/Socket.h", "@example//example/io:socket"),
    ] {
        index
            .headers
            .entry(header.to_owned())
            .or_default()
            .insert(label.to_owned());
    }

    let mut target = Target::new(Rule::Library, "client");
    target.srcs.push("Client.cpp".to_owned());

    let headers = ["Client.h".to_owned()];

    let deps = include::dependencies(root, &target, &headers, &index).unwrap();

    assert_eq!(
        deps,
        BTreeSet::from([
            "@example//example:core".to_owned(),
            "@example//example/io:socket".to_owned(),
        ])
    );
}

#[test]
fn rejects_ambiguous_headers() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::write(root.join("Client.cpp"), "#include <example/Core.h>\n").unwrap();

    let mut index = Index::default();

    index.headers.insert(
        "example/Core.h".to_owned(),
        BTreeSet::from([
            "@example//example:first".to_owned(),
            "@example//example:second".to_owned(),
        ]),
    );

    let mut target = Target::new(Rule::Library, "client");
    target.srcs.push("Client.cpp".to_owned());

    let error = include::dependencies(root, &target, &[], &index).unwrap_err();

    assert!(error.to_string().contains("Ambiguous header"));
}

#[test]
fn discovers_test_headers() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir_all(source.join("example/io/test")).unwrap();
    fs::create_dir_all(source.join("example/util/test")).unwrap();

    fs::write(
        source.join("example/io/test/SocketTest.cpp"),
        r#"
            #include <example/io/Socket.h>
            #include <example/io/test/Mocks.h>
            #include <example/util/test/Helpers.h>
            #include <example/io/test/Mocks.h>
            #include <gtest/gtest.h>
        "#,
    )
    .unwrap();

    fs::write(source.join("example/io/Socket.h"), "").unwrap();
    fs::write(source.join("example/io/test/Mocks.h"), "").unwrap();
    fs::write(source.join("example/util/test/Helpers.h"), "").unwrap();

    let mut target = Target::new(Rule::Test, "SocketTest");
    target.srcs.push("io/test/SocketTest.cpp".to_owned());

    let headers = include::test_headers(source, Path::new("example"), &target).unwrap();

    assert_eq!(headers, ["io/test/Mocks.h", "util/test/Helpers.h"]);
}

#[test]
fn discovers_resource_directories() {
    let source = r#"
#if !defined(EXAMPLE_CERTS_DIR)
#define EXAMPLE_CERTS_DIR "example/test/certs"
#endif

#ifndef EXAMPLE_DATA_DIR
#define EXAMPLE_DATA_DIR "example/test/data"
#endif

#define OTHER_DIR "ignored"
#define EXAMPLE_VERSION 1
"#;

    let resources = include::resource_dirs(source).collect::<Vec<_>>();

    assert_eq!(
        resources,
        [
            ("EXAMPLE_CERTS_DIR", "example/test/certs"),
            ("EXAMPLE_DATA_DIR", "example/test/data"),
        ]
    );
}

#[test]
fn resolves_test_resources() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::write(
        root.join("ExampleTest.cpp"),
        r#"
#ifndef EXAMPLE_CERTS_DIR
#define EXAMPLE_CERTS_DIR "example/test/certs"
#endif
"#,
    )
    .unwrap();

    let mut index = Index::default();

    index.filegroups.insert(
        "example/test/certs".to_owned(),
        BTreeSet::from(["@example//example/test/certs:certs".to_owned()]),
    );

    let mut target = Target::new(Rule::Test, "example_test");
    target.srcs.push("ExampleTest.cpp".to_owned());

    include::resources(root, &mut target, &index).unwrap();

    assert_eq!(target.data, ["@example//example/test/certs:certs"]);

    assert_eq!(
        target.resource_dirs["EXAMPLE_CERTS_DIR"],
        "@example//example/test/certs:certs"
    );
}
