use meta::cmake;
use meta::config::Config;
use std::collections::BTreeSet;
use std::fs;
use std::path::Path;
use tempfile::tempdir;

fn config() -> Config {
    serde_json::from_str(
        r#"{
            "source": {
                "url": "https://example.com/v{release}.tar.gz"
            },
            "license": {
                "kinds": ["Apache-2.0"],
                "text": "LICENSE"
            },
            "defines": [
                "HAVE_FEATURE"
            ]
        }"#,
    )
    .unwrap()
}

#[test]
fn discovers_configuration_headers() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir(source.join("cmake")).unwrap();

    fs::write(
        source.join("CMakeLists.txt"),
        r#"
configure_file(
    ${CMAKE_CURRENT_SOURCE_DIR}/cmake/config.h.cmake
    ${CMAKE_CURRENT_BINARY_DIR}/example/config.h
)

configure_file(
    example.pc.in
    example.pc
    @ONLY
)
"#,
    )
    .unwrap();

    fs::write(
        source.join("cmake/config.h.cmake"),
        r#"
#pragma once

#cmakedefine HAVE_FEATURE 1
#cmakedefine01 HAVE_OTHER_FEATURE
#define VERSION 100
"#,
    )
    .unwrap();

    let headers = cmake::discover(source, &config()).unwrap();

    assert_eq!(headers.len(), 1);

    let header = &headers[0];

    assert_eq!(header.template, Path::new("cmake/config.h.cmake"));
    assert_eq!(header.output, Path::new("example/config.h"));
    assert_eq!(header.defines, BTreeSet::from(["HAVE_FEATURE".to_owned()]));
    assert_eq!(
        header.undefines,
        BTreeSet::from(["HAVE_OTHER_FEATURE".to_owned()])
    );
}

#[test]
fn resolves_relative_paths() {
    let dir = tempdir().unwrap();
    let source = dir.path();
    let package = source.join("example");

    fs::create_dir(&package).unwrap();

    fs::write(
        package.join("CMakeLists.txt"),
        r#"configure_file("config.h.in" "config.h")"#,
    )
    .unwrap();

    fs::write(package.join("config.h.in"), "#cmakedefine HAVE_FEATURE 1\n").unwrap();

    let headers = cmake::discover(source, &config()).unwrap();

    assert_eq!(headers.len(), 1);
    assert_eq!(headers[0].template, Path::new("example/config.h.in"));
    assert_eq!(headers[0].output, Path::new("example/config.h"));
}

#[test]
fn rejects_missing_template() {
    let dir = tempdir().unwrap();

    fs::write(
        dir.path().join("CMakeLists.txt"),
        "configure_file(missing.h.in config.h)",
    )
    .unwrap();

    assert!(cmake::discover(dir.path(), &config()).is_err());
}

#[test]
fn discovers_generated_configuration_header() {
    let dir = tempdir().unwrap();
    let source = dir.path();

    fs::create_dir(source.join("example")).unwrap();

    fs::write(
        source.join("example/CMakeLists.txt"),
        r#"
configure_file(
    example-config.h.in
    ${CMAKE_CURRENT_BINARY_DIR}/generated/example/example-config.h
)
"#,
    )
    .unwrap();

    fs::write(
        source.join("example/example-config.h.in"),
        r#"
#pragma once

#cmakedefine01 HAVE_FEATURE
#cmakedefine01 HAVE_OTHER_FEATURE
#define LOGGING_@LOGGING_BACKEND@ 1
"#,
    )
    .unwrap();

    let mut config = config();
    config.defines.insert("LOGGING_BACKEND=XLOG".to_owned());

    let headers = cmake::discover(source, &config).unwrap();

    assert_eq!(headers.len(), 1);

    let header = &headers[0];

    assert_eq!(header.template, Path::new("example/example-config.h.in"));

    assert_eq!(header.output, Path::new("example/example-config.h"));

    assert_eq!(
        header.defines,
        BTreeSet::from(["HAVE_FEATURE".to_owned(), "LOGGING_BACKEND=XLOG".to_owned(),])
    );

    assert_eq!(
        header.undefines,
        BTreeSet::from(["HAVE_OTHER_FEATURE".to_owned()])
    );
}
