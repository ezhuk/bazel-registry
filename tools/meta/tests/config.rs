use meta::config::{Config, Dependency};
use std::path::PathBuf;

#[test]
fn folly() {
    let config = Config::load("folly", None).unwrap();

    assert_eq!(
        config.source.url("2026.11.23.00"),
        "https://github.com/meta/folly/releases/download/v2026.11.23.00/folly-v2026.11.23.00.tar.gz"
    );
    assert_eq!(config.license.kinds, ["Apache-2.0"]);
    assert_eq!(config.license.text, PathBuf::from("LICENSE"));
}

#[test]
fn missing_field() {
    let result = serde_json::from_str::<Config>(
        r#"{
            "source": {
                "url": "https://example.com/{release}.tar.gz"
            }
        }"#,
    );

    assert!(result.is_err());
}

#[test]
fn unknown_field() {
    let result = serde_json::from_str::<Config>(
        r#"{
            "source": {
                "url": "https://example.com/{release}.tar.gz"
            },
            "license": {
                "kinds": ["MIT"],
                "text": "LICENSE"
            },
            "unknown": true
        }"#,
    );

    assert!(result.is_err());
}

#[test]
fn dependencies() {
    let simple: Dependency = serde_json::from_str(r#""1.2.3""#).unwrap();

    assert_eq!(simple.version(), "1.2.3");
    assert_eq!(simple.target("example"), None);

    let detailed: Dependency = serde_json::from_str(
        r#"{
            "version": "1.2.3",
            "targets": {
                "example": "example_core"
            }
        }"#,
    )
    .unwrap();

    assert_eq!(detailed.version(), "1.2.3");
    assert_eq!(detailed.target("example"), Some("example_core"));
    assert_eq!(detailed.target("other"), None);
}
