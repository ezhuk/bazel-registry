use std::process::Command;

#[test]
fn test() {
    let output = Command::new(env!("CARGO_BIN_EXE_meta"))
        .output()
        .expect("Failed to execute meta");

    assert_eq!(output.status.code(), Some(2));
    assert!(output.stdout.is_empty());
    assert!(!output.stderr.is_empty());
}
