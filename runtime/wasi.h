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
int32_t ts_wasi_proc_exit(TsWasmMemory *m, int32_t code);
int32_t ts_wasi_random_get(TsWasmMemory *m, int32_t buf, int32_t len);
int32_t ts_wasi_sched_yield(TsWasmMemory *m);
int32_t ts_wasi_proc_raise(TsWasmMemory *m, int32_t sig);
int32_t ts_wasi_sock_accept(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t out);
int32_t ts_wasi_sock_recv(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t flags,
                          int32_t got, int32_t oflags);
int32_t ts_wasi_sock_send(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t flags,
                          int32_t out);
int32_t ts_wasi_sock_shutdown(TsWasmMemory *m, int32_t fd, int32_t how);

#endif
