use std::process::Command;

fn emit(strict: bool) -> String {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/number_return_ranges.ts");
    let mut command = Command::new(env!("CARGO_BIN_EXE_ferrits"));
    command.args(["build", "--emit=llvm-ir", "--release"]);
    if strict { command.arg("--strict-f64"); }
    let output = command.arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    String::from_utf8(output.stdout).unwrap()
}

fn header<'a>(ir: &'a str, name: &str) -> &'a str {
    ir.lines().find(|line| line.starts_with("define ") && line.contains(&format!("@{name}(")))
        .unwrap_or_else(|| panic!("missing definition for {name}"))
}

#[test]
fn bounded_number_returns_publish_complete_ranges() {
    let ir = emit(false);
    for (name, lower, upper) in [
        ("signedReturn", -2147483648i64, 2147483648i64),
        ("unsignedReturn", 0, 4294967296),
        ("mixedReturn", -4294967296, 4294967296),
        ("mutableReturn", -8589934592, 8589934592),
    ] {
        let definition = header(&ir, &format!("ts.{name}"));
        assert!(definition.starts_with(&format!("define range(i64 {lower}, {upper}) i64 ")),
            "incorrect return range: {definition}");
    }
    let captured = header(&ir, "ts.capturedReturn");
    assert!(captured.starts_with("define i64 "), "unproven return narrowed: {captured}");
    // The fixture also reaches this one through an array of functions, so
    // its number is whatever that caller has and what it answers is a
    // double: unproven, and with no range to publish either way.
    let unknown = header(&ir, "ts.unknownReturn");
    assert!(unknown.starts_with("define double "), "unproven return narrowed: {unknown}");
    for name in ["fractionalReturn", "exceptionalReturn"] {
        let definition = header(&ir, &format!("ts.{name}"));
        assert!(definition.starts_with("define double "), "floating return changed ABI: {definition}");
    }
    assert!(header(&ir, "main").starts_with("define i32 "), "entry return changed ABI");
}

#[test]
fn strict_f64_returns_do_not_get_integer_ranges() {
    let ir = emit(true);
    for name in ["signedReturn", "unsignedReturn", "mixedReturn", "mutableReturn",
        "unknownReturn", "capturedReturn", "fractionalReturn", "exceptionalReturn"] {
        let definition = header(&ir, &format!("ts.{name}"));
        assert!(definition.starts_with("define double "), "strict return changed ABI: {definition}");
    }
    assert!(header(&ir, "main").starts_with("define i32 "), "strict entry return changed ABI");
}
