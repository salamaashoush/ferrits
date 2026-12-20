use std::process::Command;

#[test]
fn guarded_chains_expose_native_bounded_arithmetic() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/inline_transitive.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    let mut found = false;
    let mut native_multiply = false;
    for function in ir.split("\ndefine ").filter(|function| {
        function.lines().next().is_some_and(|line|
            line.contains("@ts.bounded(") || line.contains("@ts.bounded."))
    }) {
        found = true;
        let function = function.split("\n}").next().unwrap();
        for callee in ["first", "second", "third", "guarded"] {
            assert!(!function.contains(&format!("@ts.{callee}")), "bounded caller still calls {callee}");
        }
        assert!(!function.contains("@ts_bigint_mul("), "bounded product remained boxed");
        native_multiply |= function.contains("mul i64") || function.contains("mul i128");
    }
    assert!(found && native_multiply, "missing bounded native product");
}
