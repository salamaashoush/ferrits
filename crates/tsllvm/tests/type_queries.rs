use std::path::Path;
use std::process::Command;

#[test]
fn qualified_api_queries_preserve_types_and_diagnostics() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    for fixture in [
        "tests/conformance/typeof_namespace_members.ts",
        "tests/types/t_typeof_surface_member.ts",
        "tests/types/t_typeof_const_below.ts",
        "tests/types/t_typeof_base_statics.ts",
        "tests/types/t_builtin_result_typeof.ts",
        "tests/types/u_returntype.ts",
        "tests/types/u_awaited.ts",
        "tests/types/g_returntype_generic.ts",
        "tests/window/platform.ts",
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tsllvm"))
            .current_dir(&root).args(["check", fixture]).output().unwrap();
        assert!(output.status.success(), "{fixture}: {}", String::from_utf8_lossy(&output.stderr));
    }
    for (fixture, diagnostic) in [
        ("t_typeof_namespace_return_reject.ts", "expected `number`, found `string`"),
        ("t_typeof_namespace_missing_reject.ts", "`path` has no member `salamaMissing`"),
        ("t_typeof_namespace_parameters_reject.ts", "expected `string`, found `number`"),
        ("t_typeof_fixed_parameters_reject.ts", "expected 2 tuple element(s), got 3"),
        ("t_typeof_call_dependent_return.ts", "needs a declared result type"),
        ("t_typeof_prototype_receiver.ts", "needs a resolved namespace or receiver type"),
    ] {
        let output = Command::new(env!("CARGO_BIN_EXE_tsllvm"))
            .current_dir(&root).arg("check").arg(format!("tests/types/{fixture}"))
            .output().unwrap();
        assert_eq!(output.status.code(), Some(1), "{fixture}");
        assert!(String::from_utf8_lossy(&output.stderr).contains(diagnostic),
            "{fixture}: {}", String::from_utf8_lossy(&output.stderr));
    }
}
