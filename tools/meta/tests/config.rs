use meta::config::Config;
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
