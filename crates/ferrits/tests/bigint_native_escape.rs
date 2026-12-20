use std::process::Command;

#[test]
fn boxed_consumers_keep_native_bounded_arithmetic() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_native_escape.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    for name in ["product", "consume"] {
        let mut found = false;
        let mut native = false;
        for function in ir.split("\ndefine ").filter(|function| {
            function.lines().next().is_some_and(|line|
                line.contains(&format!("@ts.{name}(")) || line.contains(&format!("@ts.{name}.")))
        }) {
            found = true;
            let function = function.split("\n}").next().unwrap();
            assert!(!function.contains("@ts_bigint_mul("), "{name} product stayed boxed");
            native |= function.contains("mul i64") || function.contains("mul i128");
        }
        assert!(found && native, "missing native arithmetic in {name}");
    }
    let wide = ir.split("\ndefine ").find(|function| function.lines().next()
        .is_some_and(|line| line.contains("@ts.wideProduct("))).expect("arbitrary-width implementation");
    assert!(wide.split("\n}").next().unwrap().contains("@ts_bigint_mul("));
}
