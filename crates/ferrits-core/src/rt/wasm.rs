//! WebAssembly: a module's linear memory, and the trap.
//!
//! A wasm module's code is written as IR by `src/wasm/emit.rs`, so almost
//! nothing here is called from a body. What is left is the memory, which is an
//! `ArrayBuffer` with an object in front of it because `memory.grow` replaces
//! the buffer, and the trap, which is an ordinary throw a `try` can take.

use super::{Flag, Rt, rt, f};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_wasm_mem_new", "ptr", &["i64", "i64"], Flag::NOUNWIND),
    rt("ts_wasm_mem_new_shared", "ptr", &["i64", "i64"], Flag::NOUNWIND),
    rt("ts_wasm_mem_bind", "void", &["ptr", "i64", "i64"], Flag::NONE),
    rt("ts_wasm_mem_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasm_mem_drop", "void", &["ptr"], Flag::NOUNWIND),
    // `.buffer`, which is a question rather than a field: a grow detaches the
    // one that was there and answers a new one, exactly as node does.
    rt("ts_wasm_mem_buffer", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasm_mem_size", "i64", &["ptr"], Flag::NOUNWIND),
    // Answers the page count before the growth, or -1 where it cannot grow,
    // which is what the instruction answers and what node answers too.
    rt("ts_wasm_mem_grow", "i64", &["ptr", "i64"], Flag::NOUNWIND),
    rt("ts_wasm_mem_to_fixed_length_buffer", "ptr", &["ptr"], Flag::NONE),
    rt("ts_wasm_mem_to_resizable_buffer", "ptr", &["ptr"], Flag::NONE),
    rt("ts_wasm_table_reserve", "i32", &["ptr", "i64"], Flag::NOUNWIND),
    // `WebAssembly.RuntimeError`, by the name node gives it and with the
    // message node writes. A trap is catchable, so this is a throw and not an
    // abort.
    rt("ts_wasm_trap", "void", &["ptr"], f(Flag::NORETURN, Flag::COLD)),
    // The threads proposal: a wait on an address in linear memory, the
    // notify that wakes it, and `wasi.thread-spawn` as a `pthread` running
    // the module's own thread entry.
    rt("ts_wasm_atomic_wait", "i32", &["ptr", "i64", "i64", "i32"], Flag::NOUNWIND),
    rt("ts_wasm_atomic_notify", "i32", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_thread_spawn", "i32", &["ptr", "ptr", "i32"], Flag::NOUNWIND),

    // A wasm exception, which travels through the unwinder a TypeScript
    // `throw` uses. `ts_wasm_exn_tag` is what tells one from a trap, because
    // `try_table` catches the first and not the second.
    rt("ts_wasm_exn_new", "ptr", &["i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasm_exn_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasm_exn_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasm_exn_vals", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasm_exn_tag", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasm_throw", "void", &["ptr"], f(Flag::NORETURN, Flag::COLD)),
    rt("ts_wasm_exn_take", "ptr", &[], Flag::NOUNWIND),
    rt("ts_wasm_resume", "void", &[], f(Flag::NORETURN, Flag::COLD)),
    rt("ts_wasm_exn_escape", "void", &[], f(Flag::NORETURN, Flag::COLD)),
];
