use meta::cmake::{Configure, undefines, variables};
use std::collections::BTreeSet;
use std::fs;
use tempfile::tempdir;

#[test]
fn test_variables() {
    let template = r#"
#pragma once

#cmakedefine01 FEATURE_A
#cmakedefine FEATURE_B 1
#define FEATURE_C 1
#cmakedefine01 FEATURE_A
"#;

    assert_eq!(
        variables(template),
        BTreeSet::from(["FEATURE_A", "FEATURE_B"])
    );
}

#[test]
fn test_undefines() {
    let dir = tempdir().unwrap();

    fs::write(
        dir.path().join("config.h.cmake"),
        "#cmakedefine01 FEATURE_A\n#cmakedefine FEATURE_B 1\n",
    )
    .unwrap();

    let config = Configure {
        src: "config.h.cmake".into(),
        out: "config.h".into(),
        defines: BTreeSet::from(["FEATURE_A".to_owned()]),
    };

    assert_eq!(undefines(dir.path(), &config).unwrap(), ["FEATURE_B"]);
}

#[test]
fn test_unknown_variable() {
    let dir = tempdir().unwrap();

    fs::write(
        dir.path().join("config.h.cmake"),
        "#cmakedefine01 FEATURE_A\n",
    )
    .unwrap();

    let config = Configure {
        src: "config.h.cmake".into(),
        out: "config.h".into(),
        defines: BTreeSet::from(["UNKNOWN".to_owned()]),
    };

    assert!(undefines(dir.path(), &config).is_err());
}
