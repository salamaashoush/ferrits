//! tsllvm: TypeScript compiled to a native binary.
//!
//! The pipeline is `driver`, in the order a build goes through it, and the
//! command line in `main.rs` is a composition of its stages. Lower compiler
//! stages live in workspace crates (`tsllvm-support`, `tsllvm-runtime`,
//! `tsllvm-core`, `checker`, `llvm-backend`) and are re-exported here so
//! `gate` and integration tests see one cohesive compiler API.

pub mod abi;
pub mod driver;
pub mod emit;
#[cfg(tsllvm_has_llvm)]
pub mod emit_ir;
pub mod testrun;

pub use tsllvm_core::{
    api, build, compilation, coro, devirt, facts, features, fold, forward, generators, infer,
    inline, integer, intl, loader, mir, own, relation, rt, ty, verify, wasm,
};
pub use tsllvm_runtime::{browser, cpu, runtime, runtime_dir, toolchain};
pub use tsllvm_support::{cache, cache_root, config, fail, icu, options, regex, shard, target};
