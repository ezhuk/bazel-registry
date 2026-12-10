use std::process::Command;

#[test]
fn test() {
    let output = Command::new(env!("CARGO_BIN_EXE_meta"))
        .arg("folly")
        .output()
        .expect("Failed to execute meta");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"Module: Folly\n");
    assert!(output.stderr.is_empty());
}
