use std::process::Command;

#[test]
fn function_thunks_preserve_callee_unwinding() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/conformance");
    for (fixture, throwing, pure) in [
        ("bigint_word_return_throw.ts", "quotient", None),
        ("function_reference_unwind.ts", "checked", Some("pure")),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
            .args(["build", "--emit=llvm-ir", "-O0"])
            .arg(root.join(fixture)).output().unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let ir = String::from_utf8(output.stdout).unwrap();
        let declaration = |name: &str| ir.lines().find(|line| {
            line.starts_with("define internal ") && line.contains(&format!("@ts.{name}.thunk("))
        }).expect("function reference thunk");
        assert!(declaration(throwing).contains("#1"), "throwing thunk declared nounwind");
        if let Some(pure) = pure {
            assert!(declaration(pure).contains("#0"), "nonthrowing thunk lost nounwind proof");
        }
        let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
            .args(["run", "-O0"]).arg(root.join(fixture)).output().unwrap();
        assert!(output.status.success(), "{fixture}: {}", String::from_utf8_lossy(&output.stderr));
    }
}
