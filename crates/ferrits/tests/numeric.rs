use std::process::Command;

#[test]
fn bounded_bigint_returns_keep_the_indirect_pointer_abi() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_word_return.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    for name in ["signedWord", "unsignedWord"] {
        assert!(ir.contains(&format!("define i64 @ts.{name}.word.args(")), "missing native return for {name}");
        let wrapper = ir.split(&format!("define ptr @ts.{name}(")).nth(1).expect("pointer wrapper")
            .split("\n}").next().unwrap();
        assert!(wrapper.contains(&format!("call i64 @ts.{name}.word.args(")), "wrapper bypasses native body");
        let constructor = if name == "signedWord" { "ts_bigint_from_i64" } else { "ts_bigint_from_u64" };
        assert!(wrapper.contains(constructor), "wrapper changed signedness");
        assert!(ir.contains(&format!("call ptr @ts.{name}(")), "indirect thunk lost pointer ABI");
    }
    assert!(ir.contains("define ptr @ts.mixedWord.args("), "unproven return changed ABI");
    // A function answering its own argument has a void twin its callers read
    // the argument around, and the pointer thunk only where a value names it.
    assert!(
        ir.contains("define ptr @ts.identity(") || ir.contains("define void @ts.identity.void("),
        "unproven return changed ABI"
    );
    for name in ["mixedWord", "identity"] {
        assert!(!ir.contains(&format!("@ts.{name}.word(")), "unproven return was narrowed");
    }
}

#[test]
fn invariant_number_bounds_leave_the_loop_header() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/number_invariant_loop.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=mir", "--release"])
        .arg(fixture)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let mir = String::from_utf8(output.stdout).unwrap();
    let stable = mir.split("fn ts.ascending(").nth(1).expect("stable loop")
        .split("\n}").next().unwrap();
    assert!(!stable.contains(" BitOr "), "invariant condition still combined in the loop");
    let mutable = mir.split("fn ts.mutated(").nth(1).expect("mutable loop")
        .split("\n}").next().unwrap();
    assert!(mutable.contains(" BitOr "), "changing bound was treated as invariant");
}

#[test]
fn inlining_preserves_immutable_field_borrows() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_inline_field_borrow.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    let frozen = ir.split("define ptr @ts.frozenRead(").nth(1).expect("frozen reader")
        .split("\n}").next().unwrap();
    assert!(!frozen.contains("@ts_bigint_dup("), "immutable field load retained");
    assert!(!frozen.contains("@ts_bigint_drop("), "immutable field load released");
    let mutable = ir.split("define ptr @ts.mutableRead(").nth(1).expect("mutable reader")
        .split("\n}").next().unwrap();
    assert!(mutable.contains("@ts_bigint_dup("), "mutable field lost its owning snapshot");
}

#[test]
fn nested_leaf_calls_expose_scalar_arithmetic() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_nested_inline.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    let body = ir.split("define i64 @ts.nested.word(").nth(1).expect("native nested function")
        .split("\n}").next().unwrap();
    for callee in ["difference", "product", "total", "Pair.ctor"] {
        assert!(!body.contains(&format!("@ts.{callee}(")), "nested leaf {callee} was not inlined");
    }
    assert!(body.contains("mul i64"), "nested product did not become native arithmetic");
}

#[test]
fn wide_division_uses_the_output_architecture() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_word_divisor.ts");
    for target in ["x86_64-linux-gnu", "aarch64-linux-gnu", "wasm32-browser"] {
        let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
            .args(["build", "--emit=llvm-ir", "--release", "--target", target])
            .arg(&fixture)
            .output()
            .unwrap();
        assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
        let ir = String::from_utf8(output.stdout).unwrap();
        assert_eq!(ir.contains("asm \"divq"), target.starts_with("x86_64"), "wrong division lowering for {target}");
    }
}

#[test]
fn initialized_global_constants_preserve_branch_ranges() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_global_constants.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    assert!(ir.contains("udiv i128"), "constant zero did not preserve the positive branch range");
    assert!(ir.contains("load ptr, ptr @g.tail"), "a constant after user code lost its initialization barrier");
    assert!(ir.contains("load ptr, ptr @g.divisor"), "a mutable global was replaced");
}

#[test]
fn number_return_widths_bound_bigint_products() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_number_return_width.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    assert!(!ir.contains("@ts_bigint_mul("), "bounded product still uses boxed multiplication");
}

#[test]
fn unsigned_bigint_division_retains_its_machine_width() {
    let fixture = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../tests/conformance/bigint_unsigned_division.ts");
    let output = Command::new(env!("CARGO_BIN_EXE_ferrits"))
        .args(["build", "--emit=llvm-ir", "--release"])
        .arg(fixture)
        .output()
        .unwrap();
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    let ir = String::from_utf8(output.stdout).unwrap();
    for (function, width) in [("divide", 64), ("wideDenominator", 128)] {
        let body = ir.split(&format!("define void @ts.{function}.args(")).nth(1).expect("division function")
            .split("\n}").next().unwrap();
        for op in ["udiv", "urem"] {
            assert!(body.contains(&format!("{op} i{width}")), "missing {op} i{width} in {function}");
        }
    }
}
