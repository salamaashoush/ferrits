use std::process::Command;

#[test]
fn bounded_bigint_number_consumers_use_integer_division() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_number_division.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--release", "--emit=llvm-ir"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    assert!(ir.contains("sdiv i32"), "bounded shifted input did not lower to integer division");
    assert!(ir.contains("srem i32"), "bounded masked input did not lower to integer remainder");
}
