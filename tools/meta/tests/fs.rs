use meta::fs::find_files;
use std::collections::BTreeSet;
use std::fs;
use std::path::PathBuf;

#[test]
fn matching_files() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();

    fs::create_dir_all(root.join("example/detail")).unwrap();

    fs::write(root.join("BUILD.bazel"), "").unwrap();
    fs::write(root.join("example/BUILD"), "").unwrap();
    fs::write(root.join("example/BUCK"), "").unwrap();
    fs::write(root.join("example/detail/BUILD.bazel"), "").unwrap();

    let files = find_files(root, &BTreeSet::new(), |path| {
        matches!(
            path.file_name().and_then(|name| name.to_str()),
            Some("BUILD" | "BUILD.bazel")
        )
    })
    .unwrap();

    assert_eq!(
        files,
        [
            root.join("BUILD.bazel"),
            root.join("example/BUILD"),
            root.join("example/detail/BUILD.bazel"),
        ]
    );
}

#[test]
fn excluded_directories() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();

    fs::create_dir_all(root.join("example/python/test")).unwrap();

    fs::write(root.join("example/BUCK"), "").unwrap();
    fs::write(root.join("example/python/BUCK"), "").unwrap();
    fs::write(root.join("example/python/test/BUCK"), "").unwrap();

    let exclude = BTreeSet::from([PathBuf::from("example/python")]);

    let files = find_files(root, &exclude, |_| true).unwrap();

    assert_eq!(files, [root.join("example/BUCK")]);
}

#[test]
fn all_files() {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path();

    fs::write(root.join("BUILD.bazel"), "").unwrap();
    fs::write(root.join("LICENSE"), "").unwrap();

    let files = find_files(root, &BTreeSet::new(), |_| true).unwrap();

    assert_eq!(files, [root.join("BUILD.bazel"), root.join("LICENSE")]);
}
