use meta::include::{self, Sources};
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

    let deps = include::dependencies(
        &mut Sources::new(root),
        Path::new(""),
        &target,
        &headers,
        &index,
    )
    .unwrap();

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

    let error = include::dependencies(&mut Sources::new(root), Path::new(""), &target, &[], &index)
        .unwrap_err();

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

    let headers =
        include::test_headers(&mut Sources::new(source), Path::new("example"), &target).unwrap();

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

    include::resources(&mut Sources::new(root), Path::new(""), &mut target, &index).unwrap();

    assert_eq!(target.data, ["@example//example/test/certs:certs"]);

    assert_eq!(
        target.resource_dirs["EXAMPLE_CERTS_DIR"],
        "@example//example/test/certs:certs"
    );
}

#[test]
fn discovers_local_header_dependencies() {
    use meta::target::{Packages, Rule, Target};
    use std::fs;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/codec")).unwrap();
    fs::create_dir_all(root.join("example/session")).unwrap();

    fs::write(
        root.join("example/codec/Filter.cpp"),
        "#include <example/codec/Filter.h>\n",
    )
    .unwrap();

    fs::write(
        root.join("example/codec/Filter.h"),
        "#include <example/session/Stats.h>\n",
    )
    .unwrap();

    fs::write(root.join("example/session/Stats.h"), "").unwrap();

    let mut filter = Target::new(Rule::Library, "filter");
    filter.srcs.push("Filter.cpp".into());

    let mut codec_headers = Target::new(Rule::Library, "headers");
    codec_headers.headers.push("Filter.h".into());

    let mut session_headers = Target::new(Rule::Library, "headers");
    session_headers.headers.push("Stats.h".into());

    let mut packages = Packages::new();

    packages.insert("example/codec".into(), vec![filter, codec_headers]);
    packages.insert("example/session".into(), vec![session_headers]);

    include::local_dependencies(&mut Sources::new(root), &mut packages).unwrap();

    assert_eq!(
        packages["example/codec"][0].deps,
        ["//example/session:headers"]
    );

    assert!(packages["example/codec"][1].deps.is_empty());
    assert!(packages["example/session"][0].deps.is_empty());
}

#[test]
fn ignores_unrelated_local_headers() {
    use meta::target::{Packages, Rule, Target};
    use std::fs;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/client")).unwrap();
    fs::create_dir_all(root.join("example/server")).unwrap();

    fs::write(root.join("example/client/Client.cpp"), "").unwrap();

    fs::write(
        root.join("example/client/Unused.h"),
        "#include <example/server/Server.h>\n",
    )
    .unwrap();

    fs::write(root.join("example/server/Server.h"), "").unwrap();

    let mut client = Target::new(Rule::Library, "client");
    client.srcs.push("Client.cpp".into());

    let mut client_headers = Target::new(Rule::Library, "headers");
    client_headers.headers.push("Unused.h".into());

    let mut server_headers = Target::new(Rule::Library, "headers");
    server_headers.headers.push("Server.h".into());

    let mut packages = Packages::new();

    packages.insert("example/client".into(), vec![client, client_headers]);
    packages.insert("example/server".into(), vec![server_headers]);

    include::local_dependencies(&mut Sources::new(root), &mut packages).unwrap();

    assert!(packages["example/client"][0].deps.is_empty());
}

#[test]
fn preserves_transitive_header_dependencies() {
    use meta::target::{Packages, Rule, Target};
    use std::fs;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/client")).unwrap();
    fs::create_dir_all(root.join("example/utils")).unwrap();

    fs::write(
        root.join("example/client/Client.cpp"),
        "#include <example/utils/Export.h>\n",
    )
    .unwrap();

    fs::write(root.join("example/utils/Export.h"), "").unwrap();

    let mut client = Target::new(Rule::Library, "client");
    client.srcs.push("Client.cpp".into());
    client.deps.push("//example/utils:logging".into());

    let mut logging = Target::new(Rule::Library, "logging");
    logging.deps.push("//example/utils:headers".into());

    let mut headers = Target::new(Rule::Library, "headers");
    headers.headers.push("Export.h".into());

    let mut packages = Packages::new();

    packages.insert("example/client".into(), vec![client]);
    packages.insert("example/utils".into(), vec![logging, headers]);

    include::local_dependencies(&mut Sources::new(root), &mut packages).unwrap();

    assert_eq!(
        packages["example/client"][0].deps,
        ["//example/utils:logging"]
    );
}

#[test]
fn discovers_cross_package_test_headers() {
    use meta::target::{Packages, Rule, Target};
    use std::fs;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/server/test")).unwrap();
    fs::create_dir_all(root.join("example/client/test")).unwrap();

    fs::write(
        root.join("example/server/test/ServerTest.cpp"),
        "#include <example/client/test/Mocks.h>\n",
    )
    .unwrap();

    fs::write(root.join("example/client/test/Mocks.h"), "").unwrap();

    let mut test = Target::new(Rule::Test, "ServerTest");
    test.srcs.push("ServerTest.cpp".into());

    let mut headers = Target::new(Rule::Library, "headers");
    headers.headers.push("Mocks.h".into());

    let mut packages = Packages::new();

    packages.insert("example/server/test".into(), vec![test]);
    packages.insert("example/client/test".into(), vec![headers]);

    include::local_dependencies(&mut Sources::new(root), &mut packages).unwrap();

    assert_eq!(
        packages["example/server/test"][0].deps,
        ["//example/client/test:headers"]
    );
}

#[test]
fn discovers_same_package_test_headers() {
    use meta::target::{Packages, Rule, Target};
    use std::fs;
    use tempfile::tempdir;

    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/test")).unwrap();

    fs::write(
        root.join("example/test/ClientTest.cpp"),
        "#include <example/test/Mocks.h>\n",
    )
    .unwrap();

    fs::write(root.join("example/test/Mocks.h"), "").unwrap();

    let mut test = Target::new(Rule::Test, "ClientTest");
    test.srcs.push("ClientTest.cpp".into());

    let mut headers = Target::new(Rule::Library, "headers");
    headers.headers.push("Mocks.h".into());

    let mut packages = Packages::new();

    packages.insert("example/test".into(), vec![test, headers]);

    include::local_dependencies(&mut Sources::new(root), &mut packages).unwrap();

    assert_eq!(packages["example/test"][0].deps, ["//example/test:headers"]);

    assert!(packages["example/test"][1].deps.is_empty());
}

#[test]
fn shares_source_reads_across_dependency_passes() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let file = dir.path().join("Client.cpp");
    let mut sources = Sources::new(dir.path());
    let mut target = Target::new(Rule::Library, "client");
    target.srcs.push("Client.cpp".to_owned());
    let mut index = Index::default();
    index.headers.insert(
        "example/Core.h".to_owned(),
        BTreeSet::from(["@example//:core".to_owned()]),
    );
    let directory = Path::new("");
    assert!(include::dependencies(&mut sources, directory, &target, &[], &index).is_err());

    fs::write(&file, "#include <example/Core.h>\n")?;
    include::test_headers(&mut sources, directory, &target)?;
    fs::write(&file, "")?;
    let deps = include::dependencies(&mut sources, directory, &target, &[], &index)?;
    assert_eq!(deps, BTreeSet::from(["@example//:core".to_owned()]));

    let mut fresh = Sources::new(dir.path());
    assert!(include::dependencies(&mut fresh, directory, &target, &[], &index)?.is_empty());
    Ok(())
}
