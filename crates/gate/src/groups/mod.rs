//! One module per group of checks. Each exports `checks(&Ctx) -> Vec<Check>`
//! and a `GROUP` name; `main.rs` lists them and says which profiles run
//! which.

pub mod audio;
pub mod browser;
pub mod canvas;
pub mod conformance;
pub mod corpus;
pub mod ir;
pub mod leaks;
pub mod media;
pub mod rc;
pub mod reproducible;
pub mod runtime;
pub mod sanitize;
pub mod scripts;
pub mod site;
pub mod testrunner;
pub mod tsc;
pub mod tui;
pub mod types;
pub mod verify;
pub mod webgpu;
pub mod wasm;
