//! Forwards `tsllvm_has_llvm` from `llvm-backend` so `emit_ir` and in-process
//! codegen paths compile only when LLVM headers/libraries are linked.

fn main() {
    println!("cargo:rustc-check-cfg=cfg(tsllvm_has_llvm)");
    if std::env::var_os("DEP_TSLLVM_LLVM_HAS_LLVM").is_some() {
        println!("cargo:rustc-cfg=tsllvm_has_llvm");
    }
}
