//! The WASI host, as the reader's three ABIs reach it.
//!
//! Every function a version of WASI has is one row here carrying its
//! interface, its name and the runtime helper it lowers to, which is the
//! same shape `src/api/` uses and for the same reason: the surface is an
//! inventory of what the version has rather than of what happens to work,
//! so a module asking for a call this runtime does not host is told which
//! by name, and one asking with a signature the interface does not give it
//! is refused rather than miscompiled. The signature a call is held to is
//! read off the helper's row in `src/rt/wasi.rs`, so it is written once.
//!
//! Three ABIs, one host. A preview 1 call takes the module's memory in
//! front of its arguments, because a WASI argument is an offset into it and
//! nothing in the signature says which. A 0.2 or 0.3 call takes the memory
//! and the module's `cabi_realloc`, then the flat arguments the canonical
//! ABI gives it; a list or a string the host answers is allocated in the
//! guest through the realloc. `runtime/wasi_host.h` is the host's own
//! design.
//!
//! The 0.2 rows are the 137 imports wasi-libc's preview 2 bridge declares,
//! which is every call a program built by this compiler for `wasm32-wasip2`
//! can reach.

use super::ValTy;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Abi {
    P1,
    P2,
    P3,
}

#[derive(Debug)]
pub struct Host {
    pub abi: Abi,
    /// `wasi_snapshot_preview1`, or a `wasi:*` interface without its
    /// package prefix and version: `cli/stdin`.
    pub iface: &'static str,
    pub name: &'static str,
    pub symbol: &'static str,
    /// Whether the helper answers a list or a string, which it allocates in
    /// the guest through the lowering's `realloc`.
    pub realloc: bool,
}

const fn p1(name: &'static str, symbol: &'static str) -> Host {
    Host { abi: Abi::P1, iface: "wasi_snapshot_preview1", name, symbol, realloc: false }
}

const fn h(iface: &'static str, name: &'static str, symbol: &'static str) -> Host {
    Host { abi: Abi::P2, iface, name, symbol, realloc: false }
}

/// A 0.2 row whose result the host allocates in the guest.
const fn a(iface: &'static str, name: &'static str, symbol: &'static str) -> Host {
    Host { abi: Abi::P2, iface, name, symbol, realloc: true }
}

pub static HOSTS: &[Host] = &[
    // Preview 1, in the order the specification lists it.
    p1("args_get", "ts_wasi_args_get"),
    p1("args_sizes_get", "ts_wasi_args_sizes_get"),
    p1("environ_get", "ts_wasi_environ_get"),
    p1("environ_sizes_get", "ts_wasi_environ_sizes_get"),
    p1("clock_res_get", "ts_wasi_clock_res_get"),
    p1("clock_time_get", "ts_wasi_clock_time_get"),
    p1("fd_advise", "ts_wasi_fd_advise"),
    p1("fd_allocate", "ts_wasi_fd_allocate"),
    p1("fd_close", "ts_wasi_fd_close"),
    p1("fd_datasync", "ts_wasi_fd_datasync"),
    p1("fd_fdstat_get", "ts_wasi_fd_fdstat_get"),
    p1("fd_fdstat_set_flags", "ts_wasi_fd_fdstat_set_flags"),
    p1("fd_fdstat_set_rights", "ts_wasi_fd_fdstat_set_rights"),
    p1("fd_filestat_get", "ts_wasi_fd_filestat_get"),
    p1("fd_filestat_set_size", "ts_wasi_fd_filestat_set_size"),
    p1("fd_filestat_set_times", "ts_wasi_fd_filestat_set_times"),
    p1("fd_pread", "ts_wasi_fd_pread"),
    p1("fd_prestat_get", "ts_wasi_fd_prestat_get"),
    p1("fd_prestat_dir_name", "ts_wasi_fd_prestat_dir_name"),
    p1("fd_pwrite", "ts_wasi_fd_pwrite"),
    p1("fd_read", "ts_wasi_fd_read"),
    p1("fd_readdir", "ts_wasi_fd_readdir"),
    p1("fd_renumber", "ts_wasi_fd_renumber"),
    p1("fd_seek", "ts_wasi_fd_seek"),
    p1("fd_sync", "ts_wasi_fd_sync"),
    p1("fd_tell", "ts_wasi_fd_tell"),
    p1("fd_write", "ts_wasi_fd_write"),
    p1("path_create_directory", "ts_wasi_path_create_directory"),
    p1("path_filestat_get", "ts_wasi_path_filestat_get"),
    p1("path_filestat_set_times", "ts_wasi_path_filestat_set_times"),
    p1("path_link", "ts_wasi_path_link"),
    p1("path_open", "ts_wasi_path_open"),
    p1("path_readlink", "ts_wasi_path_readlink"),
    p1("path_remove_directory", "ts_wasi_path_remove_directory"),
    p1("path_rename", "ts_wasi_path_rename"),
    p1("path_symlink", "ts_wasi_path_symlink"),
    p1("path_unlink_file", "ts_wasi_path_unlink_file"),
    p1("poll_oneoff", "ts_wasi_poll_oneoff"),
    p1("proc_exit", "ts_wasi_proc_exit"),
    p1("proc_raise", "ts_wasi_proc_raise"),
    p1("random_get", "ts_wasi_random_get"),
    p1("sched_yield", "ts_wasi_sched_yield"),
    p1("sock_accept", "ts_wasi_sock_accept"),
    p1("sock_recv", "ts_wasi_sock_recv"),
    p1("sock_send", "ts_wasi_sock_send"),
    p1("sock_shutdown", "ts_wasi_sock_shutdown"),
    // WASI 0.2, by interface.
    a("cli/environment", "get-arguments", "ts_wasi2_environment_get_arguments"),
    a("cli/environment", "get-environment", "ts_wasi2_environment_get_environment"),
    a("cli/environment", "initial-cwd", "ts_wasi2_environment_initial_cwd"),
    h("cli/exit", "exit", "ts_wasi2_exit_exit"),
    h("cli/exit", "exit-with-code", "ts_wasi2_exit_exit_with_code"),
    h("cli/stdin", "get-stdin", "ts_wasi2_stdin_get_stdin"),
    h("cli/stdout", "get-stdout", "ts_wasi2_stdout_get_stdout"),
    h("cli/stderr", "get-stderr", "ts_wasi2_stderr_get_stderr"),
    h("cli/terminal-input", "[resource-drop]terminal-input", "ts_wasi2_terminal_input_drop"),
    h("cli/terminal-output", "[resource-drop]terminal-output", "ts_wasi2_terminal_output_drop"),
    h("cli/terminal-stdin", "get-terminal-stdin", "ts_wasi2_terminal_stdin_get"),
    h("cli/terminal-stdout", "get-terminal-stdout", "ts_wasi2_terminal_stdout_get"),
    h("cli/terminal-stderr", "get-terminal-stderr", "ts_wasi2_terminal_stderr_get"),
    h("clocks/monotonic-clock", "now", "ts_wasi2_monotonic_clock_now"),
    h("clocks/monotonic-clock", "resolution", "ts_wasi2_monotonic_clock_resolution"),
    h("clocks/monotonic-clock", "subscribe-duration", "ts_wasi2_monotonic_clock_subscribe_duration"),
    h("clocks/monotonic-clock", "subscribe-instant", "ts_wasi2_monotonic_clock_subscribe_instant"),
    h("clocks/wall-clock", "now", "ts_wasi2_wall_clock_now"),
    h("clocks/wall-clock", "resolution", "ts_wasi2_wall_clock_resolution"),
    a("filesystem/preopens", "get-directories", "ts_wasi2_preopens_get_directories"),
    h("filesystem/types", "filesystem-error-code", "ts_wasi2_fs_error_code"),
    h("filesystem/types", "[method]descriptor.advise", "ts_wasi2_fs_descriptor_advise"),
    h("filesystem/types", "[method]descriptor.append-via-stream", "ts_wasi2_fs_descriptor_append_via_stream"),
    h("filesystem/types", "[method]descriptor.create-directory-at", "ts_wasi2_fs_descriptor_create_directory_at"),
    h("filesystem/types", "[method]descriptor.get-flags", "ts_wasi2_fs_descriptor_get_flags"),
    h("filesystem/types", "[method]descriptor.get-type", "ts_wasi2_fs_descriptor_get_type"),
    h("filesystem/types", "[method]descriptor.is-same-object", "ts_wasi2_fs_descriptor_is_same_object"),
    h("filesystem/types", "[method]descriptor.link-at", "ts_wasi2_fs_descriptor_link_at"),
    h("filesystem/types", "[method]descriptor.metadata-hash-at", "ts_wasi2_fs_descriptor_metadata_hash_at"),
    h("filesystem/types", "[method]descriptor.metadata-hash", "ts_wasi2_fs_descriptor_metadata_hash"),
    h("filesystem/types", "[method]descriptor.open-at", "ts_wasi2_fs_descriptor_open_at"),
    h("filesystem/types", "[method]descriptor.read-directory", "ts_wasi2_fs_descriptor_read_directory"),
    a("filesystem/types", "[method]descriptor.readlink-at", "ts_wasi2_fs_descriptor_readlink_at"),
    h("filesystem/types", "[method]descriptor.read-via-stream", "ts_wasi2_fs_descriptor_read_via_stream"),
    a("filesystem/types", "[method]descriptor.read", "ts_wasi2_fs_descriptor_read"),
    h("filesystem/types", "[method]descriptor.remove-directory-at", "ts_wasi2_fs_descriptor_remove_directory_at"),
    h("filesystem/types", "[method]descriptor.rename-at", "ts_wasi2_fs_descriptor_rename_at"),
    h("filesystem/types", "[method]descriptor.set-size", "ts_wasi2_fs_descriptor_set_size"),
    h("filesystem/types", "[method]descriptor.set-times-at", "ts_wasi2_fs_descriptor_set_times_at"),
    h("filesystem/types", "[method]descriptor.set-times", "ts_wasi2_fs_descriptor_set_times"),
    h("filesystem/types", "[method]descriptor.stat-at", "ts_wasi2_fs_descriptor_stat_at"),
    h("filesystem/types", "[method]descriptor.stat", "ts_wasi2_fs_descriptor_stat"),
    h("filesystem/types", "[method]descriptor.symlink-at", "ts_wasi2_fs_descriptor_symlink_at"),
    h("filesystem/types", "[method]descriptor.sync-data", "ts_wasi2_fs_descriptor_sync_data"),
    h("filesystem/types", "[method]descriptor.sync", "ts_wasi2_fs_descriptor_sync"),
    h("filesystem/types", "[method]descriptor.unlink-file-at", "ts_wasi2_fs_descriptor_unlink_file_at"),
    h("filesystem/types", "[method]descriptor.write-via-stream", "ts_wasi2_fs_descriptor_write_via_stream"),
    h("filesystem/types", "[method]descriptor.write", "ts_wasi2_fs_descriptor_write"),
    a("filesystem/types", "[method]directory-entry-stream.read-directory-entry", "ts_wasi2_fs_directory_entry_stream_read_directory_entry"),
    h("filesystem/types", "[resource-drop]descriptor", "ts_wasi2_fs_descriptor_drop"),
    h("filesystem/types", "[resource-drop]directory-entry-stream", "ts_wasi2_fs_directory_entry_stream_drop"),
    a("io/error", "[method]error.to-debug-string", "ts_wasi2_error_to_debug_string"),
    h("io/error", "[resource-drop]error", "ts_wasi2_error_drop"),
    h("io/poll", "[method]pollable.block", "ts_wasi2_poll_pollable_block"),
    h("io/poll", "[method]pollable.ready", "ts_wasi2_poll_pollable_ready"),
    a("io/poll", "poll", "ts_wasi2_poll_poll"),
    h("io/poll", "[resource-drop]pollable", "ts_wasi2_poll_pollable_drop"),
    a("io/streams", "[method]input-stream.blocking-read", "ts_wasi2_streams_input_stream_blocking_read"),
    h("io/streams", "[method]input-stream.blocking-skip", "ts_wasi2_streams_input_stream_blocking_skip"),
    a("io/streams", "[method]input-stream.read", "ts_wasi2_streams_input_stream_read"),
    h("io/streams", "[method]input-stream.skip", "ts_wasi2_streams_input_stream_skip"),
    h("io/streams", "[method]input-stream.subscribe", "ts_wasi2_streams_input_stream_subscribe"),
    h("io/streams", "[method]output-stream.blocking-flush", "ts_wasi2_streams_output_stream_blocking_flush"),
    h("io/streams", "[method]output-stream.blocking-splice", "ts_wasi2_streams_output_stream_blocking_splice"),
    h("io/streams", "[method]output-stream.blocking-write-and-flush", "ts_wasi2_streams_output_stream_blocking_write_and_flush"),
    h("io/streams", "[method]output-stream.blocking-write-zeroes-and-flush", "ts_wasi2_streams_output_stream_blocking_write_zeroes_and_flush"),
    h("io/streams", "[method]output-stream.check-write", "ts_wasi2_streams_output_stream_check_write"),
    h("io/streams", "[method]output-stream.flush", "ts_wasi2_streams_output_stream_flush"),
    h("io/streams", "[method]output-stream.splice", "ts_wasi2_streams_output_stream_splice"),
    h("io/streams", "[method]output-stream.subscribe", "ts_wasi2_streams_output_stream_subscribe"),
    h("io/streams", "[method]output-stream.write", "ts_wasi2_streams_output_stream_write"),
    h("io/streams", "[method]output-stream.write-zeroes", "ts_wasi2_streams_output_stream_write_zeroes"),
    h("io/streams", "[resource-drop]input-stream", "ts_wasi2_streams_input_stream_drop"),
    h("io/streams", "[resource-drop]output-stream", "ts_wasi2_streams_output_stream_drop"),
    a("random/insecure", "get-insecure-random-bytes", "ts_wasi2_insecure_get_insecure_random_bytes"),
    h("random/insecure", "get-insecure-random-u64", "ts_wasi2_insecure_get_insecure_random_u64"),
    h("random/insecure-seed", "insecure-seed", "ts_wasi2_insecure_seed_insecure_seed"),
    a("random/random", "get-random-bytes", "ts_wasi2_random_get_random_bytes"),
    h("random/random", "get-random-u64", "ts_wasi2_random_get_random_u64"),
    h("sockets/instance-network", "instance-network", "ts_wasi2_instance_network_instance_network"),
    h("sockets/ip-name-lookup", "[method]resolve-address-stream.resolve-next-address", "ts_wasi2_ip_name_lookup_resolve_next_address"),
    h("sockets/ip-name-lookup", "[method]resolve-address-stream.subscribe", "ts_wasi2_ip_name_lookup_subscribe"),
    h("sockets/ip-name-lookup", "resolve-addresses", "ts_wasi2_ip_name_lookup_resolve_addresses"),
    h("sockets/ip-name-lookup", "[resource-drop]resolve-address-stream", "ts_wasi2_ip_name_lookup_resolve_address_stream_drop"),
    h("sockets/network", "[resource-drop]network", "ts_wasi2_network_drop"),
    h("sockets/tcp-create-socket", "create-tcp-socket", "ts_wasi2_tcp_create_socket"),
    h("sockets/tcp", "[method]tcp-socket.accept", "ts_wasi2_tcp_accept"),
    h("sockets/tcp", "[method]tcp-socket.address-family", "ts_wasi2_tcp_address_family"),
    h("sockets/tcp", "[method]tcp-socket.finish-bind", "ts_wasi2_tcp_finish_bind"),
    h("sockets/tcp", "[method]tcp-socket.finish-connect", "ts_wasi2_tcp_finish_connect"),
    h("sockets/tcp", "[method]tcp-socket.finish-listen", "ts_wasi2_tcp_finish_listen"),
    h("sockets/tcp", "[method]tcp-socket.hop-limit", "ts_wasi2_tcp_hop_limit"),
    h("sockets/tcp", "[method]tcp-socket.is-listening", "ts_wasi2_tcp_is_listening"),
    h("sockets/tcp", "[method]tcp-socket.keep-alive-count", "ts_wasi2_tcp_keep_alive_count"),
    h("sockets/tcp", "[method]tcp-socket.keep-alive-enabled", "ts_wasi2_tcp_keep_alive_enabled"),
    h("sockets/tcp", "[method]tcp-socket.keep-alive-idle-time", "ts_wasi2_tcp_keep_alive_idle_time"),
    h("sockets/tcp", "[method]tcp-socket.keep-alive-interval", "ts_wasi2_tcp_keep_alive_interval"),
    h("sockets/tcp", "[method]tcp-socket.local-address", "ts_wasi2_tcp_local_address"),
    h("sockets/tcp", "[method]tcp-socket.receive-buffer-size", "ts_wasi2_tcp_receive_buffer_size"),
    h("sockets/tcp", "[method]tcp-socket.remote-address", "ts_wasi2_tcp_remote_address"),
    h("sockets/tcp", "[method]tcp-socket.send-buffer-size", "ts_wasi2_tcp_send_buffer_size"),
    h("sockets/tcp", "[method]tcp-socket.set-hop-limit", "ts_wasi2_tcp_set_hop_limit"),
    h("sockets/tcp", "[method]tcp-socket.set-keep-alive-count", "ts_wasi2_tcp_set_keep_alive_count"),
    h("sockets/tcp", "[method]tcp-socket.set-keep-alive-enabled", "ts_wasi2_tcp_set_keep_alive_enabled"),
    h("sockets/tcp", "[method]tcp-socket.set-keep-alive-idle-time", "ts_wasi2_tcp_set_keep_alive_idle_time"),
    h("sockets/tcp", "[method]tcp-socket.set-keep-alive-interval", "ts_wasi2_tcp_set_keep_alive_interval"),
    h("sockets/tcp", "[method]tcp-socket.set-listen-backlog-size", "ts_wasi2_tcp_set_listen_backlog_size"),
    h("sockets/tcp", "[method]tcp-socket.set-receive-buffer-size", "ts_wasi2_tcp_set_receive_buffer_size"),
    h("sockets/tcp", "[method]tcp-socket.set-send-buffer-size", "ts_wasi2_tcp_set_send_buffer_size"),
    h("sockets/tcp", "[method]tcp-socket.shutdown", "ts_wasi2_tcp_shutdown"),
    h("sockets/tcp", "[method]tcp-socket.start-bind", "ts_wasi2_tcp_start_bind"),
    h("sockets/tcp", "[method]tcp-socket.start-connect", "ts_wasi2_tcp_start_connect"),
    h("sockets/tcp", "[method]tcp-socket.start-listen", "ts_wasi2_tcp_start_listen"),
    h("sockets/tcp", "[method]tcp-socket.subscribe", "ts_wasi2_tcp_subscribe"),
    h("sockets/tcp", "[resource-drop]tcp-socket", "ts_wasi2_tcp_drop"),
    h("sockets/udp-create-socket", "create-udp-socket", "ts_wasi2_udp_create_socket"),
    a("sockets/udp", "[method]incoming-datagram-stream.receive", "ts_wasi2_udp_incoming_datagram_stream_receive"),
    h("sockets/udp", "[method]incoming-datagram-stream.subscribe", "ts_wasi2_udp_incoming_datagram_stream_subscribe"),
    h("sockets/udp", "[method]outgoing-datagram-stream.check-send", "ts_wasi2_udp_outgoing_datagram_stream_check_send"),
    h("sockets/udp", "[method]outgoing-datagram-stream.send", "ts_wasi2_udp_outgoing_datagram_stream_send"),
    h("sockets/udp", "[method]outgoing-datagram-stream.subscribe", "ts_wasi2_udp_outgoing_datagram_stream_subscribe"),
    h("sockets/udp", "[method]udp-socket.address-family", "ts_wasi2_udp_address_family"),
    h("sockets/udp", "[method]udp-socket.finish-bind", "ts_wasi2_udp_finish_bind"),
    h("sockets/udp", "[method]udp-socket.local-address", "ts_wasi2_udp_local_address"),
    h("sockets/udp", "[method]udp-socket.receive-buffer-size", "ts_wasi2_udp_receive_buffer_size"),
    h("sockets/udp", "[method]udp-socket.remote-address", "ts_wasi2_udp_remote_address"),
    h("sockets/udp", "[method]udp-socket.send-buffer-size", "ts_wasi2_udp_send_buffer_size"),
    h("sockets/udp", "[method]udp-socket.set-receive-buffer-size", "ts_wasi2_udp_set_receive_buffer_size"),
    h("sockets/udp", "[method]udp-socket.set-send-buffer-size", "ts_wasi2_udp_set_send_buffer_size"),
    h("sockets/udp", "[method]udp-socket.set-unicast-hop-limit", "ts_wasi2_udp_set_unicast_hop_limit"),
    h("sockets/udp", "[method]udp-socket.start-bind", "ts_wasi2_udp_start_bind"),
    h("sockets/udp", "[method]udp-socket.stream", "ts_wasi2_udp_stream"),
    h("sockets/udp", "[method]udp-socket.subscribe", "ts_wasi2_udp_subscribe"),
    h("sockets/udp", "[method]udp-socket.unicast-hop-limit", "ts_wasi2_udp_unicast_hop_limit"),
    h("sockets/udp", "[resource-drop]incoming-datagram-stream", "ts_wasi2_udp_incoming_datagram_stream_drop"),
    h("sockets/udp", "[resource-drop]outgoing-datagram-stream", "ts_wasi2_udp_outgoing_datagram_stream_drop"),
    h("sockets/udp", "[resource-drop]udp-socket", "ts_wasi2_udp_drop"),
];

/// `wasi_unstable` is preview 1 under the name it shipped with, and node
/// answers both from one implementation.
pub fn is_preview1(module: &str) -> bool {
    module == "wasi_snapshot_preview1" || module == "wasi_unstable"
}

/// The row for a call: by the module name for preview 1, and by the
/// interface without its `wasi:` prefix and version for the rest.
pub fn find(abi: Abi, iface: &str, name: &str) -> Option<&'static Host> {
    let iface = if abi == Abi::P1 && is_preview1(iface) { "wasi_snapshot_preview1" } else { iface };
    HOSTS.iter().find(|c| c.abi == abi && c.iface == iface && c.name == name)
}

impl Host {
    /// The flat signature a module is held to, off the helper's row: what
    /// follows the memory, and for the canonical ABIs the realloc.
    pub fn signature(&self) -> (Vec<ValTy>, Vec<ValTy>) {
        let rt = crate::rt::find(self.symbol).unwrap_or_else(|| panic!("{} has no runtime row", self.symbol));
        let skip = if self.abi == Abi::P1 { 1 } else { 2 };
        let params = rt.params[skip..].iter().map(|t| val_ty(t)).collect();
        let results = if rt.ret == "void" { Vec::new() } else { vec![val_ty(rt.ret)] };
        (params, results)
    }
}

fn val_ty(t: &str) -> ValTy {
    match t {
        "i32" => ValTy::I32,
        "i64" => ValTy::I64,
        "float" => ValTy::F32,
        "double" => ValTy::F64,
        other => panic!("a WASI helper with a `{other}` in its signature, which no wasm value type is"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_row_has_a_helper_the_runtime_declares() {
        for h in HOSTS {
            assert!(crate::rt::find(h.symbol).is_some(), "{} has no runtime row", h.symbol);
            let _ = h.signature();
        }
    }
}
