//! tsllvm: TypeScript compiled to a native binary.
//!
//! The pipeline is `driver`, in the order a build goes through it, and the
//! command line in `main.rs` is a composition of its stages. Everything below
//! `driver` is the compiler proper: the loader, the checker, the mid-level
//! representation and its passes, the emitter, and the runtime it links.

pub mod abi;
pub mod browser;
pub mod api;
pub mod build;
pub mod cache;
pub mod config;
pub mod compilation;
pub mod cpu;
pub mod features;
mod fold;
mod generators;
pub mod coro;
pub mod cycle;
pub mod devirt;
pub mod driver;
pub mod effects;
pub mod forward;
pub mod emit;
pub mod icu;
pub mod infer;
mod inline;
mod integer;
pub mod intl;
pub mod loader;
pub mod mir;
mod plan;
pub mod own;
pub mod rc;
pub mod regex;
mod relation;
pub mod rt;
pub mod runtime;
pub mod shard;
pub mod target;
pub mod testrun;
pub mod toolchain;
pub mod ty;
pub mod verify;
pub mod wasm;

pub use cache::cache_root;
pub use runtime::pack::runtime_dir;

/// A sentence on stderr and exit status 1. Every path that cannot go on ends
/// here, which is why nothing in the compiler unwinds: `fail` exits and the
/// scratch directories it leaves are swept by age.
pub fn fail(msg: &str) -> ! {
    eprintln!("tsllvm: {msg}");
    std::process::exit(1);
}
