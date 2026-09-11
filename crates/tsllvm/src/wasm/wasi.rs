//! `wasi_snapshot_preview1`, as the runtime calls a module reaches for.
//!
//! Every call is one line here carrying its wasm signature, the runtime helper
//! it lowers to and whether that helper exists, which is the same shape
//! `src/api/` uses and for the same reason: the surface is an inventory of
//! what preview 1 has rather than of what happens to work, so a module asking
//! for a call this compiler does not build is told which call by name.
//!
//! Every helper takes the module's memory first. A WASI argument is an offset
//! into linear memory and nothing in the signature says which memory, so the
//! one the module owns is passed explicitly rather than found.

use super::{ExternTy, Module, ValTy};
use ValTy::{I32, I64};

#[derive(Debug)]
pub struct Call {
    pub name: &'static str,
    pub symbol: &'static str,
    pub params: &'static [ValTy],
    pub results: &'static [ValTy],
    /// Declared here so the surface is one list, and not implemented. A
    /// module reaching one gets an error naming it, which is the contract.
    /// Every call preview 1 has is built today; the flag stays because the
    /// next snapshot will add some that are not.
    pub todo: bool,
}

const fn c(
    name: &'static str,
    symbol: &'static str,
    params: &'static [ValTy],
    results: &'static [ValTy],
) -> Call {
    Call { name, symbol, params, results, todo: false }
}

const fn todo(name: &'static str, params: &'static [ValTy], results: &'static [ValTy]) -> Call {
    Call { name, symbol: "", params, results, todo: true }
}

/// Preview 1, in the order the specification lists it.
pub static CALLS: &[Call] = &[
    c("args_get", "ts_wasi_args_get", &[I32, I32], &[I32]),
    c("args_sizes_get", "ts_wasi_args_sizes_get", &[I32, I32], &[I32]),
    c("environ_get", "ts_wasi_environ_get", &[I32, I32], &[I32]),
    c("environ_sizes_get", "ts_wasi_environ_sizes_get", &[I32, I32], &[I32]),
    c("clock_res_get", "ts_wasi_clock_res_get", &[I32, I32], &[I32]),
    c("clock_time_get", "ts_wasi_clock_time_get", &[I32, I64, I32], &[I32]),
    c("fd_advise", "ts_wasi_fd_advise", &[I32, I64, I64, I32], &[I32]),
    c("fd_allocate", "ts_wasi_fd_allocate", &[I32, I64, I64], &[I32]),
    c("fd_close", "ts_wasi_fd_close", &[I32], &[I32]),
    c("fd_datasync", "ts_wasi_fd_datasync", &[I32], &[I32]),
    c("fd_fdstat_get", "ts_wasi_fd_fdstat_get", &[I32, I32], &[I32]),
    c("fd_fdstat_set_flags", "ts_wasi_fd_fdstat_set_flags", &[I32, I32], &[I32]),
    c("fd_fdstat_set_rights", "ts_wasi_fd_fdstat_set_rights", &[I32, I64, I64], &[I32]),
    c("fd_filestat_get", "ts_wasi_fd_filestat_get", &[I32, I32], &[I32]),
    c("fd_filestat_set_size", "ts_wasi_fd_filestat_set_size", &[I32, I64], &[I32]),
    c("fd_filestat_set_times", "ts_wasi_fd_filestat_set_times", &[I32, I64, I64, I32], &[I32]),
    c("fd_pread", "ts_wasi_fd_pread", &[I32, I32, I32, I64, I32], &[I32]),
    c("fd_prestat_get", "ts_wasi_fd_prestat_get", &[I32, I32], &[I32]),
    c("fd_prestat_dir_name", "ts_wasi_fd_prestat_dir_name", &[I32, I32, I32], &[I32]),
    c("fd_pwrite", "ts_wasi_fd_pwrite", &[I32, I32, I32, I64, I32], &[I32]),
    c("fd_read", "ts_wasi_fd_read", &[I32, I32, I32, I32], &[I32]),
    c("fd_readdir", "ts_wasi_fd_readdir", &[I32, I32, I32, I64, I32], &[I32]),
    c("fd_renumber", "ts_wasi_fd_renumber", &[I32, I32], &[I32]),
    c("fd_seek", "ts_wasi_fd_seek", &[I32, I64, I32, I32], &[I32]),
    c("fd_sync", "ts_wasi_fd_sync", &[I32], &[I32]),
    c("fd_tell", "ts_wasi_fd_tell", &[I32, I32], &[I32]),
    c("fd_write", "ts_wasi_fd_write", &[I32, I32, I32, I32], &[I32]),
    c("path_create_directory", "ts_wasi_path_create_directory", &[I32, I32, I32], &[I32]),
    c("path_filestat_get", "ts_wasi_path_filestat_get", &[I32, I32, I32, I32, I32], &[I32]),
    c("path_filestat_set_times", "ts_wasi_path_filestat_set_times", &[I32, I32, I32, I32, I64, I64, I32], &[I32]),
    c("path_link", "ts_wasi_path_link", &[I32, I32, I32, I32, I32, I32, I32], &[I32]),
    c("path_open", "ts_wasi_path_open", &[I32, I32, I32, I32, I32, I64, I64, I32, I32], &[I32]),
    c("path_readlink", "ts_wasi_path_readlink", &[I32, I32, I32, I32, I32, I32], &[I32]),
    c("path_remove_directory", "ts_wasi_path_remove_directory", &[I32, I32, I32], &[I32]),
    c("path_rename", "ts_wasi_path_rename", &[I32, I32, I32, I32, I32, I32], &[I32]),
    c("path_symlink", "ts_wasi_path_symlink", &[I32, I32, I32, I32, I32], &[I32]),
    c("path_unlink_file", "ts_wasi_path_unlink_file", &[I32, I32, I32], &[I32]),
    c("poll_oneoff", "ts_wasi_poll_oneoff", &[I32, I32, I32, I32], &[I32]),
    c("proc_exit", "ts_wasi_proc_exit", &[I32], &[]),
    c("proc_raise", "ts_wasi_proc_raise", &[I32], &[I32]),
    c("random_get", "ts_wasi_random_get", &[I32, I32], &[I32]),
    c("sched_yield", "ts_wasi_sched_yield", &[], &[I32]),
    c("sock_accept", "ts_wasi_sock_accept", &[I32, I32, I32], &[I32]),
    c("sock_recv", "ts_wasi_sock_recv", &[I32, I32, I32, I32, I32, I32], &[I32]),
    c("sock_send", "ts_wasi_sock_send", &[I32, I32, I32, I32, I32], &[I32]),
    c("sock_shutdown", "ts_wasi_sock_shutdown", &[I32, I32], &[I32]),
];

/// `wasi_unstable` is preview 1 under the name it shipped with, and node
/// answers both from one implementation.
pub fn is_wasi(module: &str) -> bool {
    module == "wasi_snapshot_preview1" || module == "wasi_unstable"
}

pub fn find(module: &str, name: &str) -> Option<&'static Call> {
    if !is_wasi(module) {
        return None;
    }
    CALLS.iter().find(|c| c.name == name)
}

/// The helper an imported function index lowers to.
pub fn helper_name(m: &Module, f: u32) -> Option<&'static str> {
    let imp = m.imports.iter().filter(|i| matches!(i.ty, ExternTy::Func(_))).nth(f as usize)?;
    let call = find(&imp.module, &imp.name)?;
    if call.todo {
        return None;
    }
    Some(call.symbol)
}
