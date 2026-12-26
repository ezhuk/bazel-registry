use meta::archive::Archive;
use meta::registry::Registry;
use serde_json::json;
use std::fs;
use std::path::PathBuf;
use tempfile::tempdir;

#[test]
fn writes_registry() {
    let dir = tempdir().unwrap();

    let archive = Archive {
        url: "https://example.com/example.tar.gz".to_owned(),
        integrity: "sha256-example".to_owned(),
        strip_prefix: None,
        source: PathBuf::new(),
    };

    let mut registry = Registry::new(dir.path().to_path_buf());

    registry.module("module()\n").unwrap();
    registry.overlay("BUILD.bazel", "").unwrap();
    registry.overlay("example/BUILD.bazel", "abc").unwrap();
    registry.finish(&archive).unwrap();

    assert_eq!(
        fs::read_to_string(dir.path().join("MODULE.bazel")).unwrap(),
        "module()\n"
    );

    assert_eq!(
        fs::read_to_string(dir.path().join("overlay/BUILD.bazel")).unwrap(),
        ""
    );

    assert_eq!(
        fs::read_to_string(dir.path().join("overlay/example/BUILD.bazel")).unwrap(),
        "abc"
    );

    let contents = fs::read_to_string(dir.path().join("source.json")).unwrap();
    let source: serde_json::Value = serde_json::from_str(&contents).unwrap();

    assert_eq!(
        source,
        json!({
            "url": "https://example.com/example.tar.gz",
            "integrity": "sha256-example",
            "overlay": {
                "BUILD.bazel": "sha256-47DEQpj8HBSa+/TImW+5JCeuQeRkm5NMpJWZG3hSuFU=",
                "example/BUILD.bazel": "sha256-ungWv48Bz+pBQUDeXa4iI7ADYaOWF3qctBD/YfIAFa0="
            }
        })
    );
}

#[test]
fn writes_strip_prefix() {
    let dir = tempdir().unwrap();

    let archive = Archive {
        url: "https://example.com/example.tar.gz".to_owned(),
        integrity: "sha256-example".to_owned(),
        strip_prefix: Some("example-1.0.0".to_owned()),
        source: PathBuf::new(),
    };

    let registry = Registry::new(dir.path().to_path_buf());

    registry.finish(&archive).unwrap();

    let contents = fs::read_to_string(dir.path().join("source.json")).unwrap();
    let source: serde_json::Value = serde_json::from_str(&contents).unwrap();

    assert_eq!(
        source,
        json!({
            "url": "https://example.com/example.tar.gz",
            "integrity": "sha256-example",
            "strip_prefix": "example-1.0.0",
            "overlay": {}
        })
    );
}
