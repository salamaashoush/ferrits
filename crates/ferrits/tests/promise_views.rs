use std::process::Command;

#[test]
fn dynamic_promise_views_check_payloads_before_narrowing() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/promise-any-boolean.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["run", "--rc-check"]).arg(fixture).output().unwrap();
    assert_eq!(output.status.code(), Some(1), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stdout.is_empty(), "dynamic payload was coerced instead of checked");
    assert!(String::from_utf8_lossy(&output.stderr).contains("this value is not the type the assertion named"));
}
