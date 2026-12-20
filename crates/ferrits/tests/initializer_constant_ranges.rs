use std::process::Command;

#[test]
fn local_table_initialization_does_not_hide_later_scalar_constants() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/initializer_constant_ranges.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--release", "--emit=llvm-ir"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    let body = ir.split("define i64 @ts.positiveQuotient.word.args(").nth(1)
        .expect("native bounded quotient").split("\n}").next().unwrap();
    assert!(!body.contains("load ptr, ptr @g.ZERO"));
    assert!(!body.contains("load ptr, ptr @g.THREE"));
    assert!(!body.contains("@ts_bigint_div("));
    assert!(body.contains("udiv i64"), "positive branch lost its unsigned range");
}
