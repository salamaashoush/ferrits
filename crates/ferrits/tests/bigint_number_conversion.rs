use std::process::Command;

#[test]
fn bounded_bigint_number_consumers_use_signed_native_conversion() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_number_conversion.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    let body = |name: &str| {
        let suffix = if matches!(name, "signed64" | "unsigned63" | "unsigned64" | "shifted") { ".args" } else { "" };
        ir.split(&format!("define double @ts.{name}{suffix}(")).nth(1).unwrap_or_else(|| panic!("missing {name}"))
            .split("\n}").next().unwrap()
    };
    for name in ["signed64", "unsigned63", "shifted", "masked"] {
        let body = body(name);
        assert!(body.contains("sitofp i64"), "missing native conversion in {name}");
        assert!(!body.contains("@ts_bigint_to_f64("), "boxed conversion remains in {name}");
        assert!(!body.contains("@ts_bigint_shr("), "boxed shift remains in {name}");
    }
    for name in ["unsigned64", "signed128", "arbitrary"] {
        assert!(body(name).contains("@ts_bigint_to_f64("), "unproven signed conversion in {name}");
    }
}
