use meta::buck::{as_string, as_string_list, calls, named_arg, parse};
use std::collections::BTreeMap;
use std::path::Path;

#[test]
fn test_parse() {
    assert!(parse(Path::new("tests/fixtures/buck/valid/BUCK")).is_ok());
}

#[test]
fn test_parse_type_annotations() {
    assert!(parse(Path::new("tests/fixtures/buck/valid/defs.bzl")).is_ok());
}

#[test]
fn test_parse_invalid_syntax() {
    assert!(parse(Path::new("tests/fixtures/buck/invalid/BUCK")).is_err());
}

#[test]
fn test_parse_nonexistent_file() {
    assert!(parse(Path::new("tests/fixtures/buck/nonexistent/BUCK")).is_err());
}

#[test]
fn test_as_string() {
    let ast = parse(Path::new("tests/fixtures/buck/valid/BUCK")).unwrap();
    let calls = calls(&ast);
    let (_, args) = calls[0];

    assert_eq!(named_arg(args, "name").and_then(as_string), Some("example"));

    assert_eq!(named_arg(args, "srcs").and_then(as_string), None);
}

#[test]
fn test_as_string_list() {
    let ast = parse(Path::new("tests/fixtures/buck/valid/BUCK")).unwrap();
    let calls = calls(&ast);
    let (_, args) = calls[0];

    assert_eq!(
        named_arg(args, "srcs").and_then(as_string_list),
        Some(vec!["Example.cpp"])
    );

    assert_eq!(
        named_arg(args, "deps").and_then(as_string_list),
        Some(vec![":utility"])
    );

    assert_eq!(named_arg(args, "name").and_then(as_string_list), None);
}

#[test]
fn test_calls() {
    let ast = parse(Path::new("tests/fixtures/buck/valid/BUCK")).unwrap();
    let calls = calls(&ast);

    assert_eq!(calls.len(), 1);
    assert_eq!(calls[0].0, "cc_library");
    assert_eq!(calls[0].1.len(), 4);
}

#[test]
fn test_select() {
    let ast = parse(Path::new("tests/fixtures/buck/select/BUCK")).unwrap();
    let (_, args) = calls(&ast)[0];
    assert_eq!(
        named_arg(args, "deps").and_then(as_string_list),
        Some(vec![":base", ":default"])
    );
    assert_eq!(named_arg(args, "srcs").and_then(as_string_list), None);
    let attributes = BTreeMap::new();
    let target = meta::buck::targets(&ast, "example", &[], &attributes, false, |_, _| true)
        .pop()
        .unwrap();
    assert_eq!(target.srcs, ["Base.cpp"]);
    assert_eq!(
        named_arg(args, "compiler_flags").and_then(as_string_list),
        Some(vec!["-fno-omit-frame-pointer"])
    );
}

#[test]
fn test_parse_fb_only() {
    let ast = parse(Path::new("tests/fixtures/buck/fb-only/BUCK")).unwrap();
    let calls = calls(&ast);

    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0].0, "fb_dirsync_cpp_library");
    assert_eq!(calls[1].0, "fb_dirsync_rule");
    assert!(named_arg(calls[1].1, "fbcode_rule").is_some());
}

#[test]
fn test_variables() {
    let ast = parse(Path::new("tests/fixtures/buck/variables/BUCK")).unwrap();
    let attributes = BTreeMap::new();
    let targets = meta::buck::targets(&ast, "example", &[], &attributes, false, |_, _| true);

    assert_eq!(targets.len(), 1);
    assert_eq!(targets[0].deps, [":base", ":extra", ":utility"]);
}

#[test]
fn test_exclude_target() {
    let ast = parse(Path::new("tests/fixtures/buck/valid/BUCK")).unwrap();
    let attributes = BTreeMap::new();
    let targets = meta::buck::targets(&ast, "example", &[], &attributes, false, |_, name| {
        name != "example"
    });
    assert!(targets.is_empty());
}

#[test]
fn test_platform_selection() {
    let ast = parse(Path::new("tests/fixtures/buck/select/BUCK")).unwrap();

    let selectors = ["linux".to_owned()];
    let attributes = BTreeMap::new();
    let targets = meta::buck::targets(&ast, "example", &selectors, &attributes, false, |_, _| true);

    assert_eq!(targets[0].srcs, ["Base.cpp", "Linux.cpp"]);
    assert_eq!(targets[0].deps, [":base", ":linux"]);
}

#[test]
fn test_attribute_replacement() {
    let ast = parse(Path::new("tests/fixtures/buck/valid/BUCK")).unwrap();

    let attributes = BTreeMap::from([(
        "//example:example".to_owned(),
        BTreeMap::from([("deps".to_owned(), vec![":replacement".to_owned()])]),
    )]);

    let targets = meta::buck::targets(&ast, "example", &[], &attributes, false, |_, _| true);

    assert_eq!(targets[0].deps, [":replacement"]);
    assert_eq!(targets[0].srcs, ["Example.cpp"]);
}
