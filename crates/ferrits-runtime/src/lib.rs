//! Runtime packaging, modular archive compilation, `rustc`-style sysroot
//! discovery/building, toolchain probing, CPU feature resolution, and browser
//! host execution.

pub mod browser;
pub mod cpu;
pub mod runtime;
pub mod toolchain;

pub use runtime::pack::runtime_dir;

pub(crate) use ferrits_support::{cache, config, fail, icu, options, target};
