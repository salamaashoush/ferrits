use std::process::Command;

#[test]
fn branch_only_element_reads_borrow_the_container() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/array_branch_borrow.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--release", "--emit=mir"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let mir = String::from_utf8(output.stdout).unwrap();
    let body = mir.split("fn ts.readBranches()").nth(1).expect("branch reader")
        .split("\n}\n").next().unwrap();
    assert!(!body.contains("    dup "), "read-only array element still retained");
    assert!(!body.contains("    drop "), "read-only array element still released");
}
