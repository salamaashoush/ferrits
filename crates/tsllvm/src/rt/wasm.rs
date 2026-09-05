//! WebAssembly: a module's linear memory, and the trap.
//!
//! A wasm module's code is written as IR by `src/wasm/emit.rs`, so almost
//! nothing here is called from a body. What is left is the memory, which is an
//! `ArrayBuffer` with an object in front of it because `memory.grow` replaces
//! the buffer, and the trap, which is an ordinary throw a `try` can take.

use super::{Flag, Rt, rt, f};

pub(super) static MEMBERS: &[Rt] = &[
    rt("ts_wasm_mem_new", "ptr", &["i64", "i64"], Flag::NOUNWIND),
    rt("ts_wasm_mem_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasm_mem_drop", "void", &["ptr"], Flag::NOUNWIND),
    // `.buffer`, which is a question rather than a field: a grow detaches the
    // one that was there and answers a new one, exactly as node does.
    rt("ts_wasm_mem_buffer", "ptr", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasm_mem_size", "i64", &["ptr"], Flag::NOUNWIND),
    // Answers the page count before the growth, or -1 where it cannot grow,
    // which is what the instruction answers and what node answers too.
    rt("ts_wasm_mem_grow", "i64", &["ptr", "i64"], Flag::NOUNWIND),
    // `WebAssembly.RuntimeError`, by the name node gives it and with the
    // message node writes. A trap is catchable, so this is a throw and not an
    // abort.
    rt("ts_wasm_trap", "void", &["ptr"], f(Flag::NORETURN, Flag::COLD)),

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

    // `new WASI({...})`, and the state it settles. The object carries nothing
    // at run time: what it decided is this process's, because the descriptors
    // it opened are.
    rt("ts_wasi_new", "ptr", &["ptr", "ptr", "ptr", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_dup", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasi_drop", "void", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasi_install", "void", &["ptr"], Flag::NOUNWIND),

    // `wasi_snapshot_preview1`. Every one takes the module's memory first,
    // because a WASI argument is an offset into linear memory and the
    // signature does not say which. `src/wasm/wasi.rs` is the other half:
    // what preview 1 declares, and which of it is built.
    rt("ts_wasi_args_get", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_args_sizes_get", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_environ_get", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_environ_sizes_get", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_clock_res_get", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_clock_time_get", "i32", &["ptr", "i32", "i64", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_advise", "i32", &["ptr", "i32", "i64", "i64", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_allocate", "i32", &["ptr", "i32", "i64", "i64"], Flag::NOUNWIND),
    rt("ts_wasi_fd_close", "i32", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_datasync", "i32", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_fdstat_get", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_fdstat_set_flags", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_fdstat_set_rights", "i32", &["ptr", "i32", "i64", "i64"], Flag::NOUNWIND),
    rt("ts_wasi_fd_filestat_set_times", "i32", &["ptr", "i32", "i64", "i64", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_filestat_get", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_filestat_set_size", "i32", &["ptr", "i32", "i64"], Flag::NOUNWIND),
    rt("ts_wasi_fd_pread", "i32", &["ptr", "i32", "i32", "i32", "i64", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_prestat_get", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_prestat_dir_name", "i32", &["ptr", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_pwrite", "i32", &["ptr", "i32", "i32", "i32", "i64", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_read", "i32", &["ptr", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_readdir", "i32", &["ptr", "i32", "i32", "i32", "i64", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_renumber", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_seek", "i32", &["ptr", "i32", "i64", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_sync", "i32", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_tell", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_fd_write", "i32", &["ptr", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_create_directory", "i32", &["ptr", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_filestat_get", "i32", &["ptr", "i32", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_open", "i32",
       &["ptr", "i32", "i32", "i32", "i32", "i32", "i64", "i64", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_readlink", "i32", &["ptr", "i32", "i32", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_remove_directory", "i32", &["ptr", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_rename", "i32", &["ptr", "i32", "i32", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_unlink_file", "i32", &["ptr", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_filestat_set_times", "i32",
       &["ptr", "i32", "i32", "i32", "i32", "i64", "i64", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_link", "i32", &["ptr", "i32", "i32", "i32", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_path_symlink", "i32", &["ptr", "i32", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_poll_oneoff", "i32", &["ptr", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    // The one that does not come back.
    rt("ts_wasi_proc_exit", "i32", &["ptr", "i32"], f(Flag::NORETURN, Flag::COLD)),
    rt("ts_wasi_random_get", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_sched_yield", "i32", &["ptr"], Flag::NOUNWIND),
    rt("ts_wasi_proc_raise", "i32", &["ptr", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_sock_accept", "i32", &["ptr", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_sock_recv", "i32", &["ptr", "i32", "i32", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_sock_send", "i32", &["ptr", "i32", "i32", "i32", "i32", "i32"], Flag::NOUNWIND),
    rt("ts_wasi_sock_shutdown", "i32", &["ptr", "i32", "i32"], Flag::NOUNWIND),
];
