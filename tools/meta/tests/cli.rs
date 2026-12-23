use clap::{CommandFactory, Parser};
use meta::cli::Args;
use std::path::PathBuf;

#[test]
fn command() {
    Args::command().debug_assert();
}

#[test]
fn defaults() {
    let args = Args::try_parse_from(["meta", "example", "2026.11.23.00"]).unwrap();

    assert_eq!(args.module, "example");
    assert_eq!(args.release, "2026.11.23.00");
    assert_eq!(args.config, None);
    assert_eq!(args.output, PathBuf::from("../../modules"));
    assert!(!args.verbose);
}

#[test]
fn options() {
    let args = Args::try_parse_from([
        "meta",
        "example",
        "2026.11.23.00",
        "--config",
        "config/example.json",
        "--output",
        "/tmp/bazel-registry",
        "--verbose",
    ])
    .unwrap();

    assert_eq!(args.module, "example");
    assert_eq!(args.release, "2026.11.23.00");
    assert_eq!(args.config, Some(PathBuf::from("config/example.json")));
    assert_eq!(args.output, PathBuf::from("/tmp/bazel-registry"));
    assert!(args.verbose);
}
