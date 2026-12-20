use std::process::Command;

#[test]
fn low_limb_demand_projects_only_observed_arguments() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_word_arguments.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture).output().unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    for (name, params) in [
        ("lowWord.word.args", "i64 %arg0"),
        ("lowEqual.args", "i64 %arg0, i64 %arg1"),
        ("partial.args", "i64 %arg0, ptr %arg1"),
    ] {
        let signature = format!("@ts.{name}({params})");
        assert!(ir.lines().any(|line| line.starts_with("define ") && line.contains(&signature)),
            "missing projected signature {signature}");
    }
    assert!(ir.contains("define ptr @ts.lowWord(ptr %arg0)"), "indirect pointer entry disappeared");
    assert!(ir.contains("call ptr @ts.lowWord("), "function reference bypassed pointer entry");
    assert!(!ir.contains("@ts.observed.args("), "whole-value use lost high limbs");
    assert!(!ir.contains("@ts.captured.args("), "capture lost high limbs");
    assert!(!ir.contains("@ts.Replaced.ctor.args("), "constructor identity lost its field lifetime rules");
}
