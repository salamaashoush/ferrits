//! Low-level compiler support utilities with zero LLVM or AST dependencies:
//! target descriptions, content-addressed cache primitives, `ferrits.toml`
//! configuration, build options, ICU data slicing, IR module sharding, and
//! static regular expression compilation.

pub mod cache;
pub mod config;
pub mod icu;
pub mod native_config;
pub mod options;
pub mod regex;
pub mod shard;
pub mod target;

pub use cache::cache_root;
pub use options::{Lto, Options};

/// A sentence on stderr and exit status 1. Every path that cannot go on ends
/// here, which is why nothing in the compiler unwinds: `fail` exits and the
/// scratch directories it leaves are swept by age.
pub fn fail(msg: &str) -> ! {
    eprintln!("ferrits: {msg}");
    std::process::exit(1);
}
