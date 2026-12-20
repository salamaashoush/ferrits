use std::process::Command;

#[test]
fn guarded_allocation_and_throw_bodies_inline() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/inline_throw_guards_codegen.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    for (caller, callee) in [("numberCaller", "checkedNumber"), ("bigintCaller", "checkedBigInt")] {
        let mut implementations = 0;
        for implementation in ir.split("\ndefine ").filter(|function| {
            function.lines().next().is_some_and(|line|
                line.contains(&format!("@ts.{caller}(")) || line.contains(&format!("@ts.{caller}.")))
        }) {
            implementations += 1;
            let implementation = implementation.split("\n}").next().unwrap();
            assert!(!implementation.contains(&format!("@ts.{callee}")), "{callee} guard was not inlined");
        }
        assert!(implementations > 0, "missing {caller} implementation");
    }
}
