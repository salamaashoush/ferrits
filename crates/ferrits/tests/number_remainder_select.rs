use std::process::Command;

#[test]
fn integer_remainders_keep_exceptional_divisors_out_of_the_divider() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/number_remainder_select.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--release", "--emit=mir"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let mir = String::from_utf8(output.stdout).unwrap();
    for name in ["remainder", "wideRemainder.args"] {
        let body = mir.split(&format!("fn ts.{name}()")).nth(1).expect("remainder body")
            .split("\n}\n").next().unwrap();
        assert!(body.contains("Binary(Rem"), "missing integer remainder in {name}");
        assert!(!body.contains("    if "), "exceptional divisor still branches in {name}");
    }
}
