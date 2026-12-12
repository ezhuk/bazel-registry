use meta::fs::find_files;
use std::fs;
use tempfile::tempdir;

#[test]
fn test_find_files() {
    let dir = tempdir().unwrap();
    let root = dir.path();

    fs::create_dir(root.join("nested")).unwrap();
    for name in ["BUCK", "nested/BUCK", "nested/defs.bzl", "README.md"] {
        fs::write(root.join(name), "").unwrap();
    }

    assert_eq!(
        find_files(root, |path| {
            path.file_name().is_some_and(|name| name == "BUCK")
                || path.extension().is_some_and(|ext| ext == "bzl")
        })
        .unwrap(),
        [
            root.join("BUCK"),
            root.join("nested/BUCK"),
            root.join("nested/defs.bzl")
        ]
    );
}

#[test]
fn test_find_files_empty_directory() {
    assert!(
        find_files(tempdir().unwrap().path(), |_| true)
            .unwrap()
            .is_empty()
    );
}

#[test]
fn test_find_files_invalid_directory() {
    assert!(
        find_files(
            &tempdir().unwrap().path().join("nonexistent_directory"),
            |_| true
        )
        .is_err()
    );
}
