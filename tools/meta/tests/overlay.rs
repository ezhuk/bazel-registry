use meta::overlay;
use std::fs;
use tempfile::tempdir;

#[test]
fn indexes_libraries() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/io")).unwrap();

    fs::write(
        root.join("example/BUILD.bazel"),
        r#"
            cc_library(
                name = "core",
            )

            cc_binary(
                name = "tool",
            )

            cc_test(
                name = "core_test",
            )
        "#
        .lines()
        .map(str::trim)
        .collect::<Vec<_>>()
        .join("\n"),
    )
    .unwrap();

    fs::write(
        root.join("example/io/BUILD"),
        r#"cc_library(name = "async_socket")"#,
    )
    .unwrap();

    let index = overlay::index(root, "example").unwrap();

    assert_eq!(index.targets.len(), 2);

    assert!(index.targets["example_core"].contains("@example//example:core"));

    assert!(index.targets["example_io_async_socket"].contains("@example//example/io:async_socket"));
}

#[test]
fn preserves_ambiguous_names() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/io/async")).unwrap();

    fs::write(
        root.join("example/io/BUILD.bazel"),
        r#"cc_library(name = "async_socket")"#,
    )
    .unwrap();

    fs::write(
        root.join("example/io/async/BUILD.bazel"),
        r#"cc_library(name = "socket")"#,
    )
    .unwrap();

    let index = overlay::index(root, "example").unwrap();

    assert_eq!(index.targets.len(), 1);
    assert_eq!(index.targets["example_io_async_socket"].len(), 2);
}

#[test]
fn indexes_headers() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/io")).unwrap();

    fs::write(
        root.join("example/io/BUILD.bazel"),
        r#"
cc_library(
    name = "socket",
    hdrs = [
        "Socket.h",
        "detail/SocketImpl.h",
    ],
    textual_hdrs = ["Socket-inl.h"],
    include_prefix = "example/io",
)

cc_library(
    name = "transport",
    hdrs = ["Transport.h"],
    include_prefix = "example/transport",
)
"#,
    )
    .unwrap();

    let index = overlay::index(root, "example").unwrap();

    assert_eq!(index.targets.len(), 2);
    assert_eq!(index.headers.len(), 4);

    for header in [
        "example/io/Socket.h",
        "example/io/detail/SocketImpl.h",
        "example/io/Socket-inl.h",
    ] {
        assert!(index.headers[header].contains("@example//example/io:socket"));
    }

    assert!(
        index.headers["example/transport/Transport.h"].contains("@example//example/io:transport")
    );
}

#[test]
fn indexes_filegroups() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/test/resources")).unwrap();

    fs::write(
        root.join("example/test/resources/BUILD.bazel"),
        r#"
package(default_visibility = ["//visibility:public"])

filegroup(
    name = "certs",
    srcs = glob(["*.pem"]),
)

filegroup(
    name = "configs",
    srcs = glob(["*.json"]),
)
"#,
    )
    .unwrap();

    let index = overlay::index(root, "example").unwrap();

    assert!(index.targets.is_empty());
    assert!(index.headers.is_empty());
    assert_eq!(index.filegroups.len(), 1);

    let labels = &index.filegroups["example/test/resources"];

    assert_eq!(labels.len(), 2);
    assert!(labels.contains("@example//example/test/resources:certs"));
    assert!(labels.contains("@example//example/test/resources:configs"));
}

#[test]
fn indexes_qualified_names() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/io")).unwrap();

    fs::write(
        root.join("example/io/BUILD.bazel"),
        r#"cc_library(name = "example_io_socket")"#,
    )
    .unwrap();

    let index = overlay::index(root, "example").unwrap();

    assert!(index.targets["example_io_socket"].contains("@example//example/io:example_io_socket"));

    assert!(
        index.targets["example_io_example_io_socket"]
            .contains("@example//example/io:example_io_socket")
    );
}

#[test]
fn indexes_alternative_source_root() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("transport/api")).unwrap();

    fs::write(
        root.join("transport/api/BUILD.bazel"),
        r#"cc_library(name = "socket")"#,
    )
    .unwrap();

    fs::write(
        root.join("transport/BUILD.bazel"),
        r#"cc_library(name = "constants")"#,
    )
    .unwrap();

    let index = overlay::index(root, "example").unwrap();

    assert!(index.targets["example_api_socket"].contains("@example//transport/api:socket"));

    assert!(index.targets["transport_api_socket"].contains("@example//transport/api:socket"));

    assert!(index.targets["example_constants"].contains("@example//transport:constants"));
}

#[test]
fn preserves_ambiguous_source_roots() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    for directory in ["first/api", "second/api"] {
        fs::create_dir_all(root.join(directory)).unwrap();

        fs::write(
            root.join(directory).join("BUILD.bazel"),
            r#"cc_library(name = "socket")"#,
        )
        .unwrap();
    }

    let index = overlay::index(root, "example").unwrap();

    assert_eq!(index.targets["example_api_socket"].len(), 2);
}

#[test]
fn indexes_shortened_names() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("transport/client/handshake")).unwrap();
    fs::create_dir_all(root.join("transport/network_utils")).unwrap();

    fs::write(
        root.join("transport/client/handshake/BUILD.bazel"),
        r#"cc_library(name = "client_handshake")"#,
    )
    .unwrap();

    fs::write(
        root.join("transport/network_utils/BUILD.bazel"),
        r#"cc_library(name = "network_utils")"#,
    )
    .unwrap();

    let index = overlay::index(root, "example").unwrap();

    assert!(
        index.targets["example_client_handshake"]
            .contains("@example//transport/client/handshake:client_handshake")
    );

    assert!(
        index.targets["example_network_utils"]
            .contains("@example//transport/network_utils:network_utils")
    );

    assert!(
        index.targets["example_network_utils_network_utils"]
            .contains("@example//transport/network_utils:network_utils")
    );
}

#[test]
fn preserves_short_alias_names() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("transport/client")).unwrap();

    fs::write(
        root.join("transport/client/BUILD.bazel"),
        r#"cc_library(name = "client")"#,
    )
    .unwrap();

    let index = overlay::index(root, "example").unwrap();

    assert!(index.targets["example_client_client"].contains("@example//transport/client:client"));

    assert!(!index.targets.contains_key("example_client"));
}

#[test]
fn indexes_library_dependencies() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir_all(root.join("example/io")).unwrap();

    fs::write(
        root.join("example/io/BUILD.bazel"),
        r#"cc_library(
    name = "socket",
    deps = [
        ":transport",
        "//example:common",
        "@glog",
    ],
)
"#,
    )
    .unwrap();

    let index = meta::overlay::index(root, "example").unwrap();

    let deps = &index.dependencies["@example//example/io:socket"];

    assert_eq!(deps.len(), 3);
    assert!(deps.contains("@example//example/io:transport"));
    assert!(deps.contains("@example//example:common"));
    assert!(deps.contains("@glog"));
}
