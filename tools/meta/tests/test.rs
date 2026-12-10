use std::process::Command;

#[test]
fn test() {
    let output = Command::new(env!("CARGO_BIN_EXE_meta"))
        .output()
        .expect("Failed to execute meta");

    assert!(output.status.success());
    assert_eq!(output.stdout, b"OK\n");
    assert!(output.stderr.is_empty());
}
