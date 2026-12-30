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

    let mut registry = Registry::new(dir.path().to_path_buf()).unwrap();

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

    let registry = Registry::new(dir.path().to_path_buf()).unwrap();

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

fn archive() -> Archive {
    Archive {
        url: "https://example.com/release.tar.gz".into(),
        integrity: "sha256-example".into(),
        strip_prefix: None,
        source: PathBuf::new(),
    }
}

#[test]
fn regenerates_without_stale_packages() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let root = dir.path().join("example/1");
    let mut initial = Registry::new(root.clone())?;
    initial.module("old")?;
    initial.overlay("old/BUILD.bazel", "old")?;
    initial.finish(&archive())?;
    fs::write(root.join("notes.txt"), "keep")?;
    fs::write(root.join("overlay/local.txt"), "local")?;

    let generate = || -> anyhow::Result<Vec<u8>> {
        let mut registry = Registry::new(root.clone())?;
        registry.module("new")?;
        registry.overlay("new/BUILD.bazel", "new")?;
        registry.finish(&archive())?;
        Ok(fs::read(root.join("source.json"))?)
    };

    let manifest = generate()?;
    assert_eq!(manifest, generate()?);
    assert!(!root.join("overlay/old").exists());
    assert_eq!(fs::read_to_string(root.join("MODULE.bazel"))?, "new");
    assert_eq!(
        fs::read_to_string(root.join("overlay/new/BUILD.bazel"))?,
        "new"
    );
    assert_eq!(fs::read_to_string(root.join("notes.txt"))?, "keep");
    assert_eq!(fs::read_to_string(root.join("overlay/local.txt"))?, "local");
    let source: serde_json::Value = serde_json::from_slice(&manifest)?;
    assert_eq!(source["overlay"].as_object().unwrap().len(), 1);
    assert!(source["overlay"]["new/BUILD.bazel"].is_string());
    Ok(())
}

#[test]
fn failed_publish_preserves_previous_release() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let root = dir.path().join("release");
    let mut initial = Registry::new(root.clone())?;
    initial.module("old")?;
    initial.overlay("old/BUILD.bazel", "old")?;
    initial.finish(&archive())?;
    let manifest = fs::read(root.join("source.json"))?;
    let edited = root.join("overlay/old/BUILD.bazel");
    fs::write(&edited, "local edit")?;

    let mut next = Registry::new(root.clone())?;
    next.module("new")?;
    next.overlay("new/BUILD.bazel", "new")?;
    assert!(next.finish(&archive()).is_err());

    assert_eq!(fs::read(root.join("source.json"))?, manifest);
    assert_eq!(fs::read_to_string(root.join("MODULE.bazel"))?, "old");
    assert_eq!(fs::read_to_string(edited)?, "local edit");
    assert!(!root.join("overlay/new").exists());
    assert_eq!(fs::read_dir(dir.path())?.count(), 1);
    Ok(())
}

#[test]
fn rejects_invalid_output_without_publishing() -> anyhow::Result<()> {
    let dir = tempdir()?;
    let root = dir.path().join("release");
    let mut next = Registry::new(root.clone())?;
    next.module("new")?;
    next.overlay("BUILD.bazel", "new")?;
    for path in ["", "../other", "/absolute", "BUILD.bazel"] {
        assert!(next.overlay(path, "invalid").is_err());
    }
    drop(next);
    assert!(!root.exists());
    assert_eq!(fs::read_dir(dir.path())?.count(), 0);
    Ok(())
}
