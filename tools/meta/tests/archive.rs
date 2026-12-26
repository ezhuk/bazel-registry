use meta::archive::Archive;
use meta::config::Config;

#[test]
#[ignore = "Downloads the upstream Folly release"]
fn download() {
    let config = Config::load("folly", None).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let archive = Archive::download(config.source.url("2026.11.23.00"), directory.path()).unwrap();

    assert_eq!(
        archive.integrity,
        "sha256-xGr3Eqv2BfVieOZWFGFOPKRLX5QCK5bcbgVScexwcFI="
    );

    assert_eq!(archive.strip_prefix, None);
    assert!(archive.source.join("LICENSE").is_file());
    assert!(archive.source.join("folly/BUCK").is_file());
    assert!(archive.source.join("cmake/folly-config.h.cmake").is_file());
}

#[test]
#[ignore = "Downloads the upstream mvfst tag archive"]
fn download_tag() {
    let config = Config::load("mvfst", None).unwrap();
    let directory = tempfile::tempdir().unwrap();
    let archive = Archive::download(config.source.url("2026.11.23.00"), directory.path()).unwrap();

    assert_eq!(archive.strip_prefix.as_deref(), Some("mvfst-2026.11.23.00"));

    assert!(archive.source.join("LICENSE").is_file());
    assert!(archive.source.join("quic/BUCK").is_file());
    assert!(archive.source.join("quic/CMakeLists.txt").is_file());
    assert!(
        archive
            .source
            .join("quic/quic-logging-config.h.in")
            .is_file()
    );
}
