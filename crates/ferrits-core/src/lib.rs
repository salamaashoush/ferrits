//! Core compiler front-end and middle-end stages (zero LLVM dependency):
//! module loading, type checking integration, layout inference, API/runtime
//! surface tables, MIR construction, ownership/RC analysis, and MIR passes.

pub mod api;
pub mod build;
pub mod compact;
pub mod compilation;
pub mod coro;
pub mod devirt;
pub mod facts;
pub mod features;
pub mod fold;
pub mod forward;
pub mod generators;
pub mod infer;
pub mod inline;
pub mod integer;
pub mod intl;
pub mod loader;
pub mod mir;
pub mod own;
pub mod relation;
pub mod rt;
pub mod specialize;
pub mod ty;
pub mod verify;
pub mod wasm;

pub(crate) use ferrits_runtime::{cpu, runtime, runtime_dir};
pub(crate) use ferrits_support::{config, fail, icu, native_config, options, regex, target};
