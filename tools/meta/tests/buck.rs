use meta::buck::{as_string, as_string_list, calls, named_arg, parse};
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
