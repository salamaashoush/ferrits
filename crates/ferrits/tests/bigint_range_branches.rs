use std::process::Command;

#[test]
fn impossible_wide_branch_does_not_hide_the_native_return() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_range_branches.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--release", "--emit=llvm-ir"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    let body = ir.split("define i64 @ts.bounded.word.args(").nth(1)
        .expect("native bounded result").split("\n}").next().unwrap();
    assert!(!body.contains("@ts_bigint_mul("), "impossible wide branch survived");
    assert!(ir.contains("define ptr @ts.wideOrWord("), "unbounded implementation was narrowed");
}
