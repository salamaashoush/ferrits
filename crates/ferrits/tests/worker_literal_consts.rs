use std::process::Command;

#[test]
fn literal_module_constants_are_not_loaded_in_a_worker_program() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/modules/worker_literal_consts/main.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--release", "--emit=llvm-ir"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    assert!(!ir.contains("load i64, ptr @g.QUOTE"), "a literal constant was read from its global");
    assert!(!ir.contains("load i64, ptr @g.BACKSLASH"), "a literal constant was read from its global");
}
