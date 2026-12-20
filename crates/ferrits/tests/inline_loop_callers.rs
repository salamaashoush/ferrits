use std::process::Command;

#[test]
fn callers_do_not_copy_stale_loop_bodies() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/inline_loop_callers.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--release", "--emit=llvm-ir"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    assert!(!ir.lines().any(|line| line.contains("@ts.Accumulator.append(")
        && (line.contains("call ") || line.contains("invoke "))),
        "an outer caller copied the loop before its inner arithmetic was expanded");
}
