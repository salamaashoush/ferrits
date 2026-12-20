// `wasi_snapshot_preview1`, as the calls a compiled module makes.
//
// Every one takes the module's memory first. A WASI argument is an offset into
// linear memory and nothing in the signature says which memory, so the one the
// module owns is handed over rather than found; that is also what lets a
// program name two modules without the two sharing a file table by accident.
//
// The sandbox is the preopens table. A module is given a directory descriptor
// per entry and can reach nothing it cannot name from one, which is what
// `path_open` enforces: a path is resolved against the descriptor with
// `openat`, an absolute path is refused, and a `..` that would climb past the
// root is refused rather than followed.
#ifndef TS_WASI_H
#define TS_WASI_H

#include "collections.h"
#include "rt.h"
#include "wasm.h"

// What `new WASI({...})` was given. The object holds it until `start` runs the
// module, which is when the descriptors are opened: a program that builds one
// and never starts anything has opened nothing.
typedef struct TsWasi {
  int32_t rc;
  int32_t kind;
  TsArray *args;
  TsMap *env;
  TsMap *preopens;
  int32_t return_on_exit;
} TsWasi;

TsWasi *ts_wasi_new(TsArray *args, TsMap *env, TsMap *preopens, int32_t return_on_exit);
void ts_wasi_dup(TsWasi *w);
void ts_wasi_drop(TsWasi *w);
void ts_wasi_install(TsWasi *w);

int32_t ts_wasi_args_get(TsWasmMemory *m, int32_t argv, int32_t buf);
int32_t ts_wasi_args_sizes_get(TsWasmMemory *m, int32_t count_out, int32_t size_out);
int32_t ts_wasi_environ_get(TsWasmMemory *m, int32_t envp, int32_t buf);
int32_t ts_wasi_environ_sizes_get(TsWasmMemory *m, int32_t count_out, int32_t size_out);

int32_t ts_wasi_clock_res_get(TsWasmMemory *m, int32_t id, int32_t out);
int32_t ts_wasi_clock_time_get(TsWasmMemory *m, int32_t id, int64_t precision, int32_t out);

int32_t ts_wasi_fd_advise(TsWasmMemory *m, int32_t fd, int64_t off, int64_t len, int32_t advice);
int32_t ts_wasi_fd_allocate(TsWasmMemory *m, int32_t fd, int64_t off, int64_t len);
int32_t ts_wasi_fd_close(TsWasmMemory *m, int32_t fd);
int32_t ts_wasi_fd_datasync(TsWasmMemory *m, int32_t fd);
int32_t ts_wasi_fd_fdstat_get(TsWasmMemory *m, int32_t fd, int32_t out);
int32_t ts_wasi_fd_fdstat_set_flags(TsWasmMemory *m, int32_t fd, int32_t flags);
int32_t ts_wasi_fd_fdstat_set_rights(TsWasmMemory *m, int32_t fd, int64_t base, int64_t inheriting);
int32_t ts_wasi_fd_filestat_set_times(TsWasmMemory *m, int32_t fd, int64_t atim, int64_t mtim,
                                      int32_t flags);
int32_t ts_wasi_fd_filestat_get(TsWasmMemory *m, int32_t fd, int32_t out);
int32_t ts_wasi_fd_filestat_set_size(TsWasmMemory *m, int32_t fd, int64_t size);
int32_t ts_wasi_fd_pread(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int64_t off,
                         int32_t out);
int32_t ts_wasi_fd_prestat_get(TsWasmMemory *m, int32_t fd, int32_t out);
int32_t ts_wasi_fd_prestat_dir_name(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len);
int32_t ts_wasi_fd_pwrite(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int64_t off,
                          int32_t out);
int32_t ts_wasi_fd_read(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t out);
int32_t ts_wasi_fd_readdir(TsWasmMemory *m, int32_t fd, int32_t buf, int32_t len, int64_t cookie,
                           int32_t out);
int32_t ts_wasi_fd_renumber(TsWasmMemory *m, int32_t from, int32_t to);
int32_t ts_wasi_fd_seek(TsWasmMemory *m, int32_t fd, int64_t off, int32_t whence, int32_t out);
int32_t ts_wasi_fd_sync(TsWasmMemory *m, int32_t fd);
int32_t ts_wasi_fd_tell(TsWasmMemory *m, int32_t fd, int32_t out);
int32_t ts_wasi_fd_write(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t out);

int32_t ts_wasi_path_create_directory(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len);
int32_t ts_wasi_path_filestat_get(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t path,
                                  int32_t len, int32_t out);
int32_t ts_wasi_path_open(TsWasmMemory *m, int32_t fd, int32_t dirflags, int32_t path,
                          int32_t path_len, int32_t oflags, int64_t rights, int64_t inheriting,
                          int32_t fdflags, int32_t out);
int32_t ts_wasi_path_readlink(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len, int32_t buf,
                              int32_t buf_len, int32_t out);
int32_t ts_wasi_path_remove_directory(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len);
int32_t ts_wasi_path_rename(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len, int32_t to_fd,
                            int32_t to_path, int32_t to_len);
int32_t ts_wasi_path_unlink_file(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len);
int32_t ts_wasi_path_filestat_set_times(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t path,
                                        int32_t len, int64_t atim, int64_t mtim, int32_t fst);
int32_t ts_wasi_path_link(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t path, int32_t len,
                          int32_t to_fd, int32_t to_path, int32_t to_len);
int32_t ts_wasi_path_symlink(TsWasmMemory *m, int32_t target, int32_t target_len, int32_t fd,
                             int32_t path, int32_t len);

int32_t ts_wasi_poll_oneoff(TsWasmMemory *m, int32_t in, int32_t out, int32_t n, int32_t got);
[[noreturn]] void ts_wasi_proc_exit(TsWasmMemory *m, int32_t code);
int32_t ts_wasi_random_get(TsWasmMemory *m, int32_t buf, int32_t len);
int32_t ts_wasi_sched_yield(TsWasmMemory *m);
int32_t ts_wasi_proc_raise(TsWasmMemory *m, int32_t sig);
int32_t ts_wasi_sock_accept(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t out);
int32_t ts_wasi_sock_recv(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t flags,
                          int32_t got, int32_t oflags);
int32_t ts_wasi_sock_send(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t flags,
                          int32_t out);
int32_t ts_wasi_sock_shutdown(TsWasmMemory *m, int32_t fd, int32_t how);

// WASI 0.2, as a component's lowered imports call it.
//
// Every call takes the module's memory and its `cabi_realloc`, then the flat
// arguments the canonical ABI gives it: a string or a list is an offset and a
// length, a result wider than one word is written through a pointer passed
// last, and a list the host answers is allocated in the guest through the
// realloc. Handles are indices into one table of resources this unit keeps,
// starting at one, and a call naming a handle of the wrong kind traps.
// `crates/ferrits/src/rt/wasi.rs` carries the same signatures and `abi-check`
// holds the two together.
typedef int32_t (*TsWasiRealloc)(int32_t old_ptr, int32_t old_size, int32_t align, int32_t new_size);

void ts_wasi2_environment_get_arguments(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_environment_get_environment(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_environment_initial_cwd(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
[[noreturn]] void ts_wasi2_exit_exit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
[[noreturn]] void ts_wasi2_exit_exit_with_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi2_stdin_get_stdin(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int32_t ts_wasi2_stdout_get_stdout(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int32_t ts_wasi2_stderr_get_stderr(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi2_terminal_input_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_terminal_output_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_terminal_stdin_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_terminal_stdout_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_terminal_stderr_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int64_t ts_wasi2_monotonic_clock_now(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int64_t ts_wasi2_monotonic_clock_resolution(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int32_t ts_wasi2_monotonic_clock_subscribe_duration(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t a0);
int32_t ts_wasi2_monotonic_clock_subscribe_instant(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t a0);
void ts_wasi2_wall_clock_now(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_wall_clock_resolution(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_preopens_get_directories(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_fs_error_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_advise(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int64_t a2, int32_t a3, int32_t a4);
void ts_wasi2_fs_descriptor_append_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_create_directory_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi2_fs_descriptor_get_flags(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_get_type(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi2_fs_descriptor_is_same_object(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_link_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7);
void ts_wasi2_fs_descriptor_metadata_hash_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4);
void ts_wasi2_fs_descriptor_metadata_hash(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_open_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6);
void ts_wasi2_fs_descriptor_read_directory(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_readlink_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi2_fs_descriptor_read_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_fs_descriptor_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int64_t a2, int32_t a3);
void ts_wasi2_fs_descriptor_remove_directory_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi2_fs_descriptor_rename_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6);
void ts_wasi2_fs_descriptor_set_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_fs_descriptor_set_times_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int64_t a5, int32_t a6, int32_t a7, int64_t a8, int32_t a9, int32_t a10);
void ts_wasi2_fs_descriptor_set_times(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int64_t a2, int32_t a3, int32_t a4, int64_t a5, int32_t a6, int32_t a7);
void ts_wasi2_fs_descriptor_stat_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4);
void ts_wasi2_fs_descriptor_stat(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_symlink_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5);
void ts_wasi2_fs_descriptor_sync_data(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_sync(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_unlink_file_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi2_fs_descriptor_write_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_fs_descriptor_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int64_t a3, int32_t a4);
void ts_wasi2_fs_directory_entry_stream_read_directory_entry(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_fs_descriptor_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_fs_directory_entry_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_error_to_debug_string(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_error_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_poll_pollable_block(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi2_poll_pollable_ready(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_poll_poll(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi2_poll_pollable_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_streams_input_stream_blocking_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_streams_input_stream_blocking_skip(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_streams_input_stream_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_streams_input_stream_skip(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
int32_t ts_wasi2_streams_input_stream_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_streams_output_stream_blocking_flush(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_streams_output_stream_blocking_splice(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int64_t a2, int32_t a3);
void ts_wasi2_streams_output_stream_blocking_write_and_flush(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi2_streams_output_stream_blocking_write_zeroes_and_flush(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_streams_output_stream_check_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_streams_output_stream_flush(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_streams_output_stream_splice(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int64_t a2, int32_t a3);
int32_t ts_wasi2_streams_output_stream_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_streams_output_stream_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi2_streams_output_stream_write_zeroes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_streams_input_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_streams_output_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_insecure_get_insecure_random_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t a0, int32_t a1);
int64_t ts_wasi2_insecure_get_insecure_random_u64(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi2_insecure_seed_insecure_seed(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_random_get_random_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t a0, int32_t a1);
int64_t ts_wasi2_random_get_random_u64(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int32_t ts_wasi2_instance_network_instance_network(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi2_ip_name_lookup_resolve_next_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi2_ip_name_lookup_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_ip_name_lookup_resolve_addresses(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi2_ip_name_lookup_resolve_address_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_network_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_tcp_create_socket(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_accept(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi2_tcp_address_family(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_tcp_finish_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_finish_connect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_finish_listen(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi2_tcp_is_listening(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_tcp_keep_alive_count(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_keep_alive_enabled(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_keep_alive_idle_time(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_keep_alive_interval(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_local_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_remote_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_tcp_set_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi2_tcp_set_keep_alive_count(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi2_tcp_set_keep_alive_enabled(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi2_tcp_set_keep_alive_idle_time(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_tcp_set_keep_alive_interval(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_tcp_set_listen_backlog_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_tcp_set_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_tcp_set_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_tcp_shutdown(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi2_tcp_start_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t a12, int32_t a13, int32_t a14);
void ts_wasi2_tcp_start_connect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t a12, int32_t a13, int32_t a14);
void ts_wasi2_tcp_start_listen(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi2_tcp_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_tcp_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_udp_create_socket(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_udp_incoming_datagram_stream_receive(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
int32_t ts_wasi2_udp_incoming_datagram_stream_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_udp_outgoing_datagram_stream_check_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_udp_outgoing_datagram_stream_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
int32_t ts_wasi2_udp_outgoing_datagram_stream_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi2_udp_address_family(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_udp_finish_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_udp_local_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_udp_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_udp_remote_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_udp_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_udp_set_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_udp_set_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi2_udp_set_unicast_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi2_udp_start_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t a12, int32_t a13, int32_t a14);
void ts_wasi2_udp_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t a12, int32_t a13, int32_t a14);
int32_t ts_wasi2_udp_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_udp_unicast_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi2_udp_incoming_datagram_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_udp_outgoing_datagram_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi2_udp_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);

// WASI 0.3: the asynchronous canonical ABI, over the same host. A call takes
// the memory and the `cabi_realloc` first, then the flat arguments of the
// synchronous lowering; a call of an `async func` whose result is written
// through the pointer passed last answers the packed subtask status instead,
// `RETURNED` where it finished now. The built-ins take the memory and the
// realloc of the option list they were defined with. `crates/ferrits/src/rt/wasi.rs`
// carries the same signatures and `abi-check` holds the two together.

void ts_wasi3_environment_get_environment(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_environment_get_arguments(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_environment_get_initial_cwd(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
[[noreturn]] void ts_wasi3_exit_exit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
[[noreturn]] void ts_wasi3_exit_exit_with_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_stdin_read_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi3_stdout_write_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi3_stderr_write_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_terminal_stdin_get_terminal_stdin(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_terminal_stdout_get_terminal_stdout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_terminal_stderr_get_terminal_stderr(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int64_t ts_wasi3_monotonic_clock_now(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int64_t ts_wasi3_monotonic_clock_get_resolution(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int32_t ts_wasi3_monotonic_clock_wait_until(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t a0);
int32_t ts_wasi3_monotonic_clock_wait_for(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t a0);
void ts_wasi3_system_clock_now(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int64_t ts_wasi3_system_clock_get_resolution(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi3_fs_descriptor_read_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
int32_t ts_wasi3_fs_descriptor_write_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int64_t a2);
int32_t ts_wasi3_fs_descriptor_append_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_fs_descriptor_advise(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int64_t a2, int32_t a3, int32_t a4);
void ts_wasi3_fs_descriptor_sync_data(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_fs_descriptor_get_flags(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_fs_descriptor_get_type(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_fs_descriptor_set_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi3_fs_descriptor_set_times(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int64_t a2, int32_t a3, int32_t a4, int64_t a5, int32_t a6, int32_t a7);
void ts_wasi3_fs_descriptor_read_directory(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_fs_descriptor_sync(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_fs_descriptor_create_directory_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi3_fs_descriptor_stat(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_fs_descriptor_stat_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4);
void ts_wasi3_fs_descriptor_set_times_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int64_t a5, int32_t a6, int32_t a7, int64_t a8, int32_t a9, int32_t a10);
void ts_wasi3_fs_descriptor_link_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7);
void ts_wasi3_fs_descriptor_open_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6);
void ts_wasi3_fs_descriptor_readlink_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi3_fs_descriptor_remove_directory_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi3_fs_descriptor_rename_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6);
void ts_wasi3_fs_descriptor_symlink_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5);
void ts_wasi3_fs_descriptor_unlink_file_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
int32_t ts_wasi3_fs_descriptor_is_same_object(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_fs_descriptor_metadata_hash(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_fs_descriptor_metadata_hash_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4);
void ts_wasi3_preopens_get_directories(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_tcp_create(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t a12, int32_t a13);
int32_t ts_wasi3_tcp_connect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t a12, int32_t a13);
void ts_wasi3_tcp_listen(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_tcp_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_receive(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_get_local_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_get_remote_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_tcp_get_is_listening(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi3_tcp_get_address_family(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_tcp_set_listen_backlog_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi3_tcp_get_keep_alive_enabled(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_set_keep_alive_enabled(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi3_tcp_get_keep_alive_idle_time(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_set_keep_alive_idle_time(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi3_tcp_get_keep_alive_interval(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_set_keep_alive_interval(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi3_tcp_get_keep_alive_count(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_set_keep_alive_count(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi3_tcp_get_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_set_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi3_tcp_get_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_set_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi3_tcp_get_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_tcp_set_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi3_udp_create(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_udp_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t a12, int32_t a13);
void ts_wasi3_udp_connect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t a12, int32_t a13);
void ts_wasi3_udp_disconnect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_udp_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t a12, int32_t a13, int32_t a14, int32_t a15, int32_t a16);
int32_t ts_wasi3_udp_receive(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_udp_get_local_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_udp_get_remote_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_udp_get_address_family(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_udp_get_unicast_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_udp_set_unicast_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi3_udp_get_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_udp_set_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi3_udp_get_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_udp_set_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
void ts_wasi3_ip_name_lookup_resolve_addresses(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi3_random_get_random_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t a0, int32_t a1);
int64_t ts_wasi3_random_get_random_u64(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi3_insecure_get_insecure_random_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t a0, int32_t a1);
int64_t ts_wasi3_insecure_get_insecure_random_u64(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi3_insecure_seed_get_insecure_seed(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_terminal_input_terminal_input_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_terminal_output_terminal_output_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_fs_descriptor_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_tcp_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_udp_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);

int64_t ts_wasi3_stream_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_stream_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5);
int32_t ts_wasi3_stream_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5);
int32_t ts_wasi3_stream_cancel_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_stream_cancel_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_stream_drop_readable(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_stream_drop_writable(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int64_t ts_wasi3_future_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_future_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4);
int32_t ts_wasi3_future_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4);
int32_t ts_wasi3_future_cancel_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_future_cancel_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_future_drop_readable(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_future_drop_writable(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi3_waitable_set_new(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int32_t ts_wasi3_waitable_set_wait(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_waitable_set_poll(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_waitable_set_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_waitable_join(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_subtask_cancel(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_subtask_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi3_context_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_context_set(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_backpressure_inc(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi3_backpressure_dec(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi3_task_return(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, void * a1);
[[noreturn]] void ts_wasi3_task_cancel(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int32_t ts_wasi3_thread_yield(TsWasmMemory *m, TsWasiRealloc realloc_fn);
int32_t ts_wasi3_error_context_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_error_context_debug_message(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_error_context_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_block(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void * ts_wasi3_args(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_store(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int64_t a1, int32_t a2);
int32_t ts_wasi3_callback_event(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, void * a1);
int32_t ts_wasi3_task_result(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi3_task_enter(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi3_task_leave(TsWasmMemory *m, TsWasiRealloc realloc_fn);

// `wasi:http` 0.3, `runtime/wasi3_http.c` and `runtime/wasi3_send.c`.
int32_t ts_wasi3_http_fields_new(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi3_http_fields_from_list(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi3_http_fields_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
int32_t ts_wasi3_http_fields_has(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi3_http_fields_set(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5);
void ts_wasi3_http_fields_delete(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi3_http_fields_get_and_delete(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi3_http_fields_append(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5);
void ts_wasi3_http_fields_copy_all(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_http_fields_clone(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_http_fields_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_http_request_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6);
void ts_wasi3_http_request_get_method(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_http_request_set_method(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi3_http_request_get_path_with_query(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_http_request_set_path_with_query(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi3_http_request_get_scheme(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_http_request_set_scheme(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4);
void ts_wasi3_http_request_get_authority(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_http_request_set_authority(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3);
void ts_wasi3_http_request_get_options(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_http_request_get_headers(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_http_request_consume_body(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi3_http_request_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi3_http_request_options_new(TsWasmMemory *m, TsWasiRealloc realloc_fn);
void ts_wasi3_http_request_options_get_connect_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_http_request_options_set_connect_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int64_t a2, int32_t a3);
void ts_wasi3_http_request_options_get_first_byte_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_http_request_options_set_first_byte_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int64_t a2, int32_t a3);
void ts_wasi3_http_request_options_get_between_bytes_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
void ts_wasi3_http_request_options_set_between_bytes_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int64_t a2, int32_t a3);
int32_t ts_wasi3_http_request_options_clone(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_http_request_options_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_http_response_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4);
int32_t ts_wasi3_http_response_get_status_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi3_http_response_set_status_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
int32_t ts_wasi3_http_response_get_headers(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
void ts_wasi3_http_response_consume_body(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1, int32_t a2);
void ts_wasi3_http_response_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0);
int32_t ts_wasi3_http_client_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a0, int32_t a1);
// Around a component's `handle`: the program's `Request` as the resource
// the export takes, and what it answered as a promise of a `Response`.
int32_t ts_wasi3_http_begin(TsWasmMemory *m, TsWasiRealloc realloc_fn, void *req);
void *ts_wasi3_http_end(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t sync, int32_t result);

#endif
