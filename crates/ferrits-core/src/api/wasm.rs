//! `WebAssembly.Memory`, which is what a module's memory export answers.
//!
//! The bytes are an `ArrayBuffer` and everything a program does with them goes
//! through the views that already exist. What this type adds is the one thing
//! an `ArrayBuffer` cannot be: `grow` answers a *different* buffer and detaches
//! the one that was there, so `buffer` is a question asked rather than a value
//! held. Node's shape, and for node's reason.

use super::*;

members! {
    "WebAssembly.Memory.prototype" {
        prop buffer() -> ArrayBuffer = Lower::Rt("ts_wasm_mem_buffer", &[Recv]);
        // In pages, which is what the instruction answers and what node
        // answers. `-1` where the module's own maximum forbids it.
        fn grow(Num) -> Num = Lower::Rt("ts_wasm_mem_grow", &[Recv, At(0)]);
        fn toFixedLengthBuffer() -> ArrayBuffer =
            Lower::Rt("ts_wasm_mem_to_fixed_length_buffer", &[Recv]);
        fn toResizableBuffer() -> ArrayBuffer =
            Lower::Rt("ts_wasm_mem_to_resizable_buffer", &[Recv]);
    }
}
