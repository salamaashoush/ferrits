//! `tsllvm wasm`: a `.wasm` module printed as text.
//!
//! A fixture checked in as bytes is otherwise unreadable, and a refusal names
//! a byte offset, which is only useful next to the instruction at it.

use crate::{fail, wasm};

pub fn run(path: &str) {
    let bytes = match std::fs::read(path) {
        Ok(b) => b,
        Err(e) => fail(&format!("{path}: {e}")),
    };
    match wasm::parse(&bytes) {
        Ok(m) => print!("{}", wasm::text(&m)),
        Err(r) => fail(&format!("{path}: {r}")),
    }
}
