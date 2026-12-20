use std::process::Command;

#[test]
fn independent_divisions_remain_available_to_vectorization() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_division_loops.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release", "--target", "x86_64-linux-gnu"])
        .arg(fixture)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    let function = |name: &str| ir.split(&format!("@ts.{name}.word.args(")).find_map(|part| {
        part.starts_with("i64 %arg0,").then(|| part.split("\n}").next().unwrap())
    }).expect("native function");
    let independent = function("independent");
    assert!(independent.contains("udiv i128"), "independent loop lost wide division");
    assert!(!independent.contains("@ts.udivmod.word("), "independent loop was scalarized");
    assert!(function("recurrent").contains("@ts.udivmod.word("), "recurrence lost scalar division lowering");
}
