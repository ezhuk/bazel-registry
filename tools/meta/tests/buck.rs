use meta::buck::parse;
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
