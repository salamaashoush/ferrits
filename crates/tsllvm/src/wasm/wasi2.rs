//! WASI 0.2, as the runtime calls a component's lowered imports resolve to.
//!
//! The same shape as `wasi.rs` for preview 1 and for the same reason: every
//! function the `wasi:*` interfaces have is one line here carrying its
//! interface, its name, the runtime helper it lowers to and the flat core
//! signature the canonical ABI gives it, so a component asking for a call
//! this runtime does not host is told which by name, and one asking with a
//! signature the interface does not have is refused rather than miscompiled.
//! `component::link` computes the flat signature from the component's own
//! type section and holds it against the row.
//!
//! Every helper takes the module's memory first and the module's `realloc`
//! second. A string or a list arrives as an offset and a length into the
//! memory, a result wider than one word is written through a pointer the
//! guest passes last, and a list the host answers is allocated in the guest
//! through its `cabi_realloc`, which is what the second argument is for.
//!
//! The rows are the 137 imports wasi-libc's preview 2 bridge declares, which
//! is every call a program built by this compiler for `wasm32-wasip2` can
//! reach.

use super::ValTy;
use ValTy::{I32, I64};

pub struct Host {
    pub iface: &'static str,
    pub name: &'static str,
    pub symbol: &'static str,
    pub params: &'static [ValTy],
    pub results: &'static [ValTy],
    /// Whether the helper answers a list or a string, which it allocates in
    /// the guest through the lowering's `realloc`.
    pub realloc: bool,
    /// Declared and not built: a component reaching one is told which.
    pub todo: bool,
}

const fn h(
    iface: &'static str,
    name: &'static str,
    symbol: &'static str,
    params: &'static [ValTy],
    results: &'static [ValTy],
) -> Host {
    Host { iface, name, symbol, params, results, realloc: false, todo: false }
}

/// A row whose result the host allocates in the guest.
const fn a(
    iface: &'static str,
    name: &'static str,
    symbol: &'static str,
    params: &'static [ValTy],
) -> Host {
    Host { iface, name, symbol, params, results: &[], realloc: true, todo: false }
}

/// An `ip-socket-address` flattened: a discriminant and eleven words, the
/// wider of its two cases.
const ADDR: usize = 12;

/// `start-bind` and `start-connect`: the socket, the network, an address
/// and the result pointer.
const SOCK_NET_ADDR: &[ValTy] = &[I32; 3 + ADDR];
/// `udp-socket.stream`: the socket, an optional address, which is one more
/// discriminant in front, and the result pointer.
const SOCK_OPT_ADDR: &[ValTy] = &[I32; 3 + ADDR];

pub static CALLS: &[Host] = &[
    a("cli/environment", "get-arguments", "ts_wasi2_environment_get_arguments", &[I32]),
    a("cli/environment", "get-environment", "ts_wasi2_environment_get_environment", &[I32]),
    a("cli/environment", "initial-cwd", "ts_wasi2_environment_initial_cwd", &[I32]),
    h("cli/exit", "exit", "ts_wasi2_exit_exit", &[I32], &[]),
    h("cli/exit", "exit-with-code", "ts_wasi2_exit_exit_with_code", &[I32], &[]),
    h("cli/stdin", "get-stdin", "ts_wasi2_stdin_get_stdin", &[], &[I32]),
    h("cli/stdout", "get-stdout", "ts_wasi2_stdout_get_stdout", &[], &[I32]),
    h("cli/stderr", "get-stderr", "ts_wasi2_stderr_get_stderr", &[], &[I32]),
    h("cli/terminal-input", "[resource-drop]terminal-input", "ts_wasi2_terminal_input_drop", &[I32], &[]),
    h("cli/terminal-output", "[resource-drop]terminal-output", "ts_wasi2_terminal_output_drop", &[I32], &[]),
    h("cli/terminal-stdin", "get-terminal-stdin", "ts_wasi2_terminal_stdin_get", &[I32], &[]),
    h("cli/terminal-stdout", "get-terminal-stdout", "ts_wasi2_terminal_stdout_get", &[I32], &[]),
    h("cli/terminal-stderr", "get-terminal-stderr", "ts_wasi2_terminal_stderr_get", &[I32], &[]),
    h("clocks/monotonic-clock", "now", "ts_wasi2_monotonic_clock_now", &[], &[I64]),
    h("clocks/monotonic-clock", "resolution", "ts_wasi2_monotonic_clock_resolution", &[], &[I64]),
    h("clocks/monotonic-clock", "subscribe-duration", "ts_wasi2_monotonic_clock_subscribe_duration", &[I64], &[I32]),
    h("clocks/monotonic-clock", "subscribe-instant", "ts_wasi2_monotonic_clock_subscribe_instant", &[I64], &[I32]),
    h("clocks/wall-clock", "now", "ts_wasi2_wall_clock_now", &[I32], &[]),
    h("clocks/wall-clock", "resolution", "ts_wasi2_wall_clock_resolution", &[I32], &[]),
    a("filesystem/preopens", "get-directories", "ts_wasi2_preopens_get_directories", &[I32]),
    h("filesystem/types", "filesystem-error-code", "ts_wasi2_fs_error_code", &[I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.advise", "ts_wasi2_fs_descriptor_advise", &[I32, I64, I64, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.append-via-stream", "ts_wasi2_fs_descriptor_append_via_stream", &[I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.create-directory-at", "ts_wasi2_fs_descriptor_create_directory_at", &[I32, I32, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.get-flags", "ts_wasi2_fs_descriptor_get_flags", &[I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.get-type", "ts_wasi2_fs_descriptor_get_type", &[I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.is-same-object", "ts_wasi2_fs_descriptor_is_same_object", &[I32, I32], &[I32]),
    h("filesystem/types", "[method]descriptor.link-at", "ts_wasi2_fs_descriptor_link_at", &[I32, I32, I32, I32, I32, I32, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.metadata-hash-at", "ts_wasi2_fs_descriptor_metadata_hash_at", &[I32, I32, I32, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.metadata-hash", "ts_wasi2_fs_descriptor_metadata_hash", &[I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.open-at", "ts_wasi2_fs_descriptor_open_at", &[I32, I32, I32, I32, I32, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.read-directory", "ts_wasi2_fs_descriptor_read_directory", &[I32, I32], &[]),
    a("filesystem/types", "[method]descriptor.readlink-at", "ts_wasi2_fs_descriptor_readlink_at", &[I32, I32, I32, I32]),
    h("filesystem/types", "[method]descriptor.read-via-stream", "ts_wasi2_fs_descriptor_read_via_stream", &[I32, I64, I32], &[]),
    a("filesystem/types", "[method]descriptor.read", "ts_wasi2_fs_descriptor_read", &[I32, I64, I64, I32]),
    h("filesystem/types", "[method]descriptor.remove-directory-at", "ts_wasi2_fs_descriptor_remove_directory_at", &[I32, I32, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.rename-at", "ts_wasi2_fs_descriptor_rename_at", &[I32, I32, I32, I32, I32, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.set-size", "ts_wasi2_fs_descriptor_set_size", &[I32, I64, I32], &[]),
    h("filesystem/types", "[method]descriptor.set-times-at", "ts_wasi2_fs_descriptor_set_times_at", &[I32, I32, I32, I32, I32, I64, I32, I32, I64, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.set-times", "ts_wasi2_fs_descriptor_set_times", &[I32, I32, I64, I32, I32, I64, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.stat-at", "ts_wasi2_fs_descriptor_stat_at", &[I32, I32, I32, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.stat", "ts_wasi2_fs_descriptor_stat", &[I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.symlink-at", "ts_wasi2_fs_descriptor_symlink_at", &[I32, I32, I32, I32, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.sync-data", "ts_wasi2_fs_descriptor_sync_data", &[I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.sync", "ts_wasi2_fs_descriptor_sync", &[I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.unlink-file-at", "ts_wasi2_fs_descriptor_unlink_file_at", &[I32, I32, I32, I32], &[]),
    h("filesystem/types", "[method]descriptor.write-via-stream", "ts_wasi2_fs_descriptor_write_via_stream", &[I32, I64, I32], &[]),
    h("filesystem/types", "[method]descriptor.write", "ts_wasi2_fs_descriptor_write", &[I32, I32, I32, I64, I32], &[]),
    a("filesystem/types", "[method]directory-entry-stream.read-directory-entry", "ts_wasi2_fs_directory_entry_stream_read_directory_entry", &[I32, I32]),
    h("filesystem/types", "[resource-drop]descriptor", "ts_wasi2_fs_descriptor_drop", &[I32], &[]),
    h("filesystem/types", "[resource-drop]directory-entry-stream", "ts_wasi2_fs_directory_entry_stream_drop", &[I32], &[]),
    a("io/error", "[method]error.to-debug-string", "ts_wasi2_error_to_debug_string", &[I32, I32]),
    h("io/error", "[resource-drop]error", "ts_wasi2_error_drop", &[I32], &[]),
    h("io/poll", "[method]pollable.block", "ts_wasi2_poll_pollable_block", &[I32], &[]),
    h("io/poll", "[method]pollable.ready", "ts_wasi2_poll_pollable_ready", &[I32], &[I32]),
    a("io/poll", "poll", "ts_wasi2_poll_poll", &[I32, I32, I32]),
    h("io/poll", "[resource-drop]pollable", "ts_wasi2_poll_pollable_drop", &[I32], &[]),
    a("io/streams", "[method]input-stream.blocking-read", "ts_wasi2_streams_input_stream_blocking_read", &[I32, I64, I32]),
    h("io/streams", "[method]input-stream.blocking-skip", "ts_wasi2_streams_input_stream_blocking_skip", &[I32, I64, I32], &[]),
    a("io/streams", "[method]input-stream.read", "ts_wasi2_streams_input_stream_read", &[I32, I64, I32]),
    h("io/streams", "[method]input-stream.skip", "ts_wasi2_streams_input_stream_skip", &[I32, I64, I32], &[]),
    h("io/streams", "[method]input-stream.subscribe", "ts_wasi2_streams_input_stream_subscribe", &[I32], &[I32]),
    h("io/streams", "[method]output-stream.blocking-flush", "ts_wasi2_streams_output_stream_blocking_flush", &[I32, I32], &[]),
    h("io/streams", "[method]output-stream.blocking-splice", "ts_wasi2_streams_output_stream_blocking_splice", &[I32, I32, I64, I32], &[]),
    h("io/streams", "[method]output-stream.blocking-write-and-flush", "ts_wasi2_streams_output_stream_blocking_write_and_flush", &[I32, I32, I32, I32], &[]),
    h("io/streams", "[method]output-stream.blocking-write-zeroes-and-flush", "ts_wasi2_streams_output_stream_blocking_write_zeroes_and_flush", &[I32, I64, I32], &[]),
    h("io/streams", "[method]output-stream.check-write", "ts_wasi2_streams_output_stream_check_write", &[I32, I32], &[]),
    h("io/streams", "[method]output-stream.flush", "ts_wasi2_streams_output_stream_flush", &[I32, I32], &[]),
    h("io/streams", "[method]output-stream.splice", "ts_wasi2_streams_output_stream_splice", &[I32, I32, I64, I32], &[]),
    h("io/streams", "[method]output-stream.subscribe", "ts_wasi2_streams_output_stream_subscribe", &[I32], &[I32]),
    h("io/streams", "[method]output-stream.write", "ts_wasi2_streams_output_stream_write", &[I32, I32, I32, I32], &[]),
    h("io/streams", "[method]output-stream.write-zeroes", "ts_wasi2_streams_output_stream_write_zeroes", &[I32, I64, I32], &[]),
    h("io/streams", "[resource-drop]input-stream", "ts_wasi2_streams_input_stream_drop", &[I32], &[]),
    h("io/streams", "[resource-drop]output-stream", "ts_wasi2_streams_output_stream_drop", &[I32], &[]),
    a("random/insecure", "get-insecure-random-bytes", "ts_wasi2_insecure_get_insecure_random_bytes", &[I64, I32]),
    h("random/insecure", "get-insecure-random-u64", "ts_wasi2_insecure_get_insecure_random_u64", &[], &[I64]),
    h("random/insecure-seed", "insecure-seed", "ts_wasi2_insecure_seed_insecure_seed", &[I32], &[]),
    a("random/random", "get-random-bytes", "ts_wasi2_random_get_random_bytes", &[I64, I32]),
    h("random/random", "get-random-u64", "ts_wasi2_random_get_random_u64", &[], &[I64]),
    h("sockets/instance-network", "instance-network", "ts_wasi2_instance_network_instance_network", &[], &[I32]),
    h("sockets/ip-name-lookup", "[method]resolve-address-stream.resolve-next-address", "ts_wasi2_ip_name_lookup_resolve_next_address", &[I32, I32], &[]),
    h("sockets/ip-name-lookup", "[method]resolve-address-stream.subscribe", "ts_wasi2_ip_name_lookup_subscribe", &[I32], &[I32]),
    h("sockets/ip-name-lookup", "resolve-addresses", "ts_wasi2_ip_name_lookup_resolve_addresses", &[I32, I32, I32, I32], &[]),
    h("sockets/ip-name-lookup", "[resource-drop]resolve-address-stream", "ts_wasi2_ip_name_lookup_resolve_address_stream_drop", &[I32], &[]),
    h("sockets/network", "[resource-drop]network", "ts_wasi2_network_drop", &[I32], &[]),
    h("sockets/tcp-create-socket", "create-tcp-socket", "ts_wasi2_tcp_create_socket", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.accept", "ts_wasi2_tcp_accept", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.address-family", "ts_wasi2_tcp_address_family", &[I32], &[I32]),
    h("sockets/tcp", "[method]tcp-socket.finish-bind", "ts_wasi2_tcp_finish_bind", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.finish-connect", "ts_wasi2_tcp_finish_connect", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.finish-listen", "ts_wasi2_tcp_finish_listen", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.hop-limit", "ts_wasi2_tcp_hop_limit", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.is-listening", "ts_wasi2_tcp_is_listening", &[I32], &[I32]),
    h("sockets/tcp", "[method]tcp-socket.keep-alive-count", "ts_wasi2_tcp_keep_alive_count", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.keep-alive-enabled", "ts_wasi2_tcp_keep_alive_enabled", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.keep-alive-idle-time", "ts_wasi2_tcp_keep_alive_idle_time", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.keep-alive-interval", "ts_wasi2_tcp_keep_alive_interval", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.local-address", "ts_wasi2_tcp_local_address", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.receive-buffer-size", "ts_wasi2_tcp_receive_buffer_size", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.remote-address", "ts_wasi2_tcp_remote_address", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.send-buffer-size", "ts_wasi2_tcp_send_buffer_size", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.set-hop-limit", "ts_wasi2_tcp_set_hop_limit", &[I32, I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.set-keep-alive-count", "ts_wasi2_tcp_set_keep_alive_count", &[I32, I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.set-keep-alive-enabled", "ts_wasi2_tcp_set_keep_alive_enabled", &[I32, I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.set-keep-alive-idle-time", "ts_wasi2_tcp_set_keep_alive_idle_time", &[I32, I64, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.set-keep-alive-interval", "ts_wasi2_tcp_set_keep_alive_interval", &[I32, I64, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.set-listen-backlog-size", "ts_wasi2_tcp_set_listen_backlog_size", &[I32, I64, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.set-receive-buffer-size", "ts_wasi2_tcp_set_receive_buffer_size", &[I32, I64, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.set-send-buffer-size", "ts_wasi2_tcp_set_send_buffer_size", &[I32, I64, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.shutdown", "ts_wasi2_tcp_shutdown", &[I32, I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.start-bind", "ts_wasi2_tcp_start_bind", SOCK_NET_ADDR, &[]),
    h("sockets/tcp", "[method]tcp-socket.start-connect", "ts_wasi2_tcp_start_connect", SOCK_NET_ADDR, &[]),
    h("sockets/tcp", "[method]tcp-socket.start-listen", "ts_wasi2_tcp_start_listen", &[I32, I32], &[]),
    h("sockets/tcp", "[method]tcp-socket.subscribe", "ts_wasi2_tcp_subscribe", &[I32], &[I32]),
    h("sockets/tcp", "[resource-drop]tcp-socket", "ts_wasi2_tcp_drop", &[I32], &[]),
    h("sockets/udp-create-socket", "create-udp-socket", "ts_wasi2_udp_create_socket", &[I32, I32], &[]),
    a("sockets/udp", "[method]incoming-datagram-stream.receive", "ts_wasi2_udp_incoming_datagram_stream_receive", &[I32, I64, I32]),
    h("sockets/udp", "[method]incoming-datagram-stream.subscribe", "ts_wasi2_udp_incoming_datagram_stream_subscribe", &[I32], &[I32]),
    h("sockets/udp", "[method]outgoing-datagram-stream.check-send", "ts_wasi2_udp_outgoing_datagram_stream_check_send", &[I32, I32], &[]),
    h("sockets/udp", "[method]outgoing-datagram-stream.send", "ts_wasi2_udp_outgoing_datagram_stream_send", &[I32, I32, I32, I32], &[]),
    h("sockets/udp", "[method]outgoing-datagram-stream.subscribe", "ts_wasi2_udp_outgoing_datagram_stream_subscribe", &[I32], &[I32]),
    h("sockets/udp", "[method]udp-socket.address-family", "ts_wasi2_udp_address_family", &[I32], &[I32]),
    h("sockets/udp", "[method]udp-socket.finish-bind", "ts_wasi2_udp_finish_bind", &[I32, I32], &[]),
    h("sockets/udp", "[method]udp-socket.local-address", "ts_wasi2_udp_local_address", &[I32, I32], &[]),
    h("sockets/udp", "[method]udp-socket.receive-buffer-size", "ts_wasi2_udp_receive_buffer_size", &[I32, I32], &[]),
    h("sockets/udp", "[method]udp-socket.remote-address", "ts_wasi2_udp_remote_address", &[I32, I32], &[]),
    h("sockets/udp", "[method]udp-socket.send-buffer-size", "ts_wasi2_udp_send_buffer_size", &[I32, I32], &[]),
    h("sockets/udp", "[method]udp-socket.set-receive-buffer-size", "ts_wasi2_udp_set_receive_buffer_size", &[I32, I64, I32], &[]),
    h("sockets/udp", "[method]udp-socket.set-send-buffer-size", "ts_wasi2_udp_set_send_buffer_size", &[I32, I64, I32], &[]),
    h("sockets/udp", "[method]udp-socket.set-unicast-hop-limit", "ts_wasi2_udp_set_unicast_hop_limit", &[I32, I32, I32], &[]),
    h("sockets/udp", "[method]udp-socket.start-bind", "ts_wasi2_udp_start_bind", SOCK_NET_ADDR, &[]),
    h("sockets/udp", "[method]udp-socket.stream", "ts_wasi2_udp_stream", SOCK_OPT_ADDR, &[]),
    h("sockets/udp", "[method]udp-socket.subscribe", "ts_wasi2_udp_subscribe", &[I32], &[I32]),
    h("sockets/udp", "[method]udp-socket.unicast-hop-limit", "ts_wasi2_udp_unicast_hop_limit", &[I32, I32], &[]),
    h("sockets/udp", "[resource-drop]incoming-datagram-stream", "ts_wasi2_udp_incoming_datagram_stream_drop", &[I32], &[]),
    h("sockets/udp", "[resource-drop]outgoing-datagram-stream", "ts_wasi2_udp_outgoing_datagram_stream_drop", &[I32], &[]),
    h("sockets/udp", "[resource-drop]udp-socket", "ts_wasi2_udp_drop", &[I32], &[]),
];

/// The row for a call, by the interface without its `wasi:` prefix and
/// version, and the function's name as the interface spells it.
pub fn find(iface: &str, name: &str) -> Option<&'static Host> {
    CALLS.iter().find(|c| c.iface == iface && c.name == name)
}
