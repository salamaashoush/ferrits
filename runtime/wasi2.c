// WASI 0.2: the canonical ABI with resources and pollables, over the host in
// `wasi.c`. `wasi_host.h` has the design.
//
// Every call takes the module's memory and its `cabi_realloc` first, then
// the flat arguments the canonical ABI gives it. A result wider than a word
// is written through the pointer the guest passes last, at the offsets the
// ABI fixes for its type, which are the offsets wasi-libc's generated
// bindings read: a result's discriminant is at zero and its payload at the
// payload's alignment, an option and a variant likewise, and a list or a
// string the host answers is bytes the guest's own `cabi_realloc` allocated.
//
// Two things there are worth knowing. `read-directory` leaves out the two
// entries a directory names itself by, as wasmtime leaves them out, because
// the guest's libc puts them back. And a socket's `subscribe` answers a
// pollable whose readiness is the socket's state when it is polled, a
// connecting socket waiting to write and a listening one waiting to read,
// since wasi-libc asks for the pollable once and blocks on it through every
// state.
#include "wasi_host.h"

#include "fds.h"

#include <errno.h>
#include <fcntl.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <unistd.h>

// A `result<_, error-code>` and its kin: the discriminant at zero and the
// error's byte at the payload's alignment.
static void fail_at(TsWasmMemory *m, int32_t ret, int64_t size, int64_t at, int32_t code) {
  char *p = tsi_wasi_area(m, ret, size);
  memset(p, 0, (size_t)size);
  p[0] = 1;
  p[at] = (char)code;
}

static void ok_unit(TsWasmMemory *m, int32_t ret) {
  char *p = tsi_wasi_area(m, ret, 2);
  p[0] = 0;
  p[1] = 0;
}

// An `error` resource holding an errno, which `to-debug-string` and the
// two `*-error-code` functions read back.
static int32_t error_new(int e) {
  int32_t h = tsi_wasi_handle_new(TSI_WASI_H_ERROR);
  tsi_wasi_handle_at(h)->u.err = e;
  return h;
}

// A `result<T, stream-error>` that failed: `closed` where the stream is
// simply over, `last-operation-failed` carrying an error otherwise.
static void stream_fail(TsWasmMemory *m, int32_t ret, int64_t size, int64_t at, int e) {
  int32_t err = e ? error_new(e) : 0;
  char *p = tsi_wasi_area(m, ret, size);
  memset(p, 0, (size_t)size);
  p[0] = 1;
  if (e) {
    p[at] = 0;
    tsi_wasi_put_u32(p + at + 4, (uint32_t)err);
  } else {
    p[at] = 1;
  }
}

// ------------------------------------------------------------ addresses

// An `ip-socket-address` as the flat twelve words a parameter passes it in:


void ts_wasi2_environment_get_arguments(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  tsi_wasi_host();
  int n = tsi_wasi_host()->argc;
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)n * 8);
  for (int i = 0; i < n; i++) tsi_wasi_put_str(m, realloc_fn, list + i * 8, tsi_wasi_host()->argv[i]);
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)list);
  tsi_wasi_put_u32(p + 4, (uint32_t)n);
}

void ts_wasi2_environment_get_environment(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  tsi_wasi_host();
  int n = tsi_wasi_host()->envc;
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)n * 16);
  for (int i = 0; i < n; i++) {
    const char *kv = tsi_wasi_host()->envp[i];
    const char *eq = strchr(kv, '=');
    size_t kn = eq ? (size_t)(eq - kv) : strlen(kv);
    tsi_wasi_put_bytes(m, realloc_fn, list + i * 16, kv, (int64_t)kn);
    tsi_wasi_put_str(m, realloc_fn, list + i * 16 + 8, eq ? eq + 1 : "");
  }
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)list);
  tsi_wasi_put_u32(p + 4, (uint32_t)n);
}

// `none`: what wasmtime answers a component too, and what leaves the guest
// libc's working directory at its root.
void ts_wasi2_environment_initial_cwd(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  char *p = tsi_wasi_area(m, ret, 12);
  memset(p, 0, 12);
}

void ts_wasi2_exit_exit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t status) {
  (void)m;
  (void)realloc_fn;
  tsi_log_flush();
  exit(status ? 1 : 0);
}

void ts_wasi2_exit_exit_with_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t code) {
  (void)m;
  (void)realloc_fn;
  tsi_log_flush();
  exit(code & 0xff);
}

static int32_t stdio_stream(int kind, int fd) {
  int32_t h = tsi_wasi_handle_new(kind);
  TsWasiStream *s = &tsi_wasi_handle_at(h)->u.stream;
  s->fd = fd;
  s->owns = 0;
  return h;
}

int32_t ts_wasi2_stdin_get_stdin(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return stdio_stream(TSI_WASI_H_IN, 0);
}

int32_t ts_wasi2_stdout_get_stdout(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return stdio_stream(TSI_WASI_H_OUT, 1);
}

int32_t ts_wasi2_stderr_get_stderr(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return stdio_stream(TSI_WASI_H_OUT, 2);
}

void ts_wasi2_terminal_input_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_handle(h, TSI_WASI_H_TERM_IN);
  tsi_wasi_handle_free(h);
}

void ts_wasi2_terminal_output_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_handle(h, TSI_WASI_H_TERM_OUT);
  tsi_wasi_handle_free(h);
}

// `option<terminal-*>`: some where the descriptor is a terminal.
static void terminal_get(TsWasmMemory *m, int32_t ret, int fd, int kind) {
  char *p = tsi_wasi_area(m, ret, 8);
  memset(p, 0, 8);
  if (isatty(fd)) {
    int32_t h = tsi_wasi_handle_new(kind);
    p = tsi_wasi_area(m, ret, 8);
    p[0] = 1;
    tsi_wasi_put_u32(p + 4, (uint32_t)h);
  }
}

void ts_wasi2_terminal_stdin_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  terminal_get(m, ret, 0, TSI_WASI_H_TERM_IN);
}

void ts_wasi2_terminal_stdout_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  terminal_get(m, ret, 1, TSI_WASI_H_TERM_OUT);
}

void ts_wasi2_terminal_stderr_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  terminal_get(m, ret, 2, TSI_WASI_H_TERM_OUT);
}

// ---------------------------------------------------------------- clocks

int64_t ts_wasi2_monotonic_clock_now(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_now(CLOCK_MONOTONIC);
}

int64_t ts_wasi2_monotonic_clock_resolution(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  struct timespec ts;
  clock_getres(CLOCK_MONOTONIC, &ts);
  return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

int32_t ts_wasi2_monotonic_clock_subscribe_duration(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t d) {
  (void)m;
  (void)realloc_fn;
  int64_t now = tsi_wasi_now(CLOCK_MONOTONIC);
  return tsi_wasi_pollable_clock(d > INT64_MAX - now ? INT64_MAX : now + d);
}

int32_t ts_wasi2_monotonic_clock_subscribe_instant(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t when) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_pollable_clock(when);
}

void ts_wasi2_wall_clock_now(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  struct timespec ts;
  clock_gettime(CLOCK_REALTIME, &ts);
  tsi_wasi_instant_write(tsi_wasi_area(m, ret, 16), &ts);
}

void ts_wasi2_wall_clock_resolution(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  struct timespec ts;
  clock_getres(CLOCK_REALTIME, &ts);
  tsi_wasi_instant_write(tsi_wasi_area(m, ret, 16), &ts);
}

// ---------------------------------------------------------------- random

static void random_list(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t len, int32_t ret) {
  if (len < 0 || len > (1 << 26)) ts_wasm_trap("a request for more random bytes than the guest can hold");
  int32_t p = tsi_wasi_galloc(m, realloc_fn, 1, len);
  if (len) tsi_random_bytes(tsi_wasi_area(m, p, len), (size_t)len);
  char *r = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(r, (uint32_t)p);
  tsi_wasi_put_u32(r + 4, (uint32_t)len);
}

void ts_wasi2_random_get_random_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t len, int32_t ret) {
  random_list(m, realloc_fn, len, ret);
}

void ts_wasi2_insecure_get_insecure_random_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int64_t len, int32_t ret) {
  random_list(m, realloc_fn, len, ret);
}

int64_t ts_wasi2_random_get_random_u64(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_random_u64();
}

int64_t ts_wasi2_insecure_get_insecure_random_u64(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_random_u64();
}

void ts_wasi2_insecure_seed_insecure_seed(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  char *p = tsi_wasi_area(m, ret, 16);
  tsi_wasi_put_u64(p, (uint64_t)tsi_wasi_random_u64());
  tsi_wasi_put_u64(p + 8, (uint64_t)tsi_wasi_random_u64());
}

// ---------------------------------------------------------------- errors

void ts_wasi2_error_to_debug_string(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_ERROR);
  const char *text = strerror(r->u.err);
  tsi_wasi_put_str(m, realloc_fn, ret, text);
}

void ts_wasi2_error_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_handle(h, TSI_WASI_H_ERROR);
  tsi_wasi_handle_free(h);
}

// `option<error-code>` from an `error` a filesystem stream raised.
void ts_wasi2_fs_error_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_ERROR);
  char *p = tsi_wasi_area(m, ret, 2);
  p[0] = 1;
  p[1] = (char)tsi_wasi_fs_code(r->u.err);
}

// ------------------------------------------------------------------ poll

void ts_wasi2_poll_poll(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t in, int32_t n, int32_t ret) {
  if (n <= 0) ts_wasm_trap("`poll` over an empty list");
  int32_t *handles = malloc((size_t)n * sizeof *handles);
  int32_t *ready = malloc((size_t)n * sizeof *ready);
  if (!handles || !ready) trap("out of memory polling");
  const char *src = tsi_wasi_area(m, in, (int64_t)n * 4);
  for (int32_t i = 0; i < n; i++) handles[i] = (int32_t)tsi_wasi_get_u32(src + (size_t)i * 4);
  int32_t count = tsi_wasi_poll_many(handles, n, ready, 1);
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)count * 4);
  char *dst = tsi_wasi_area(m, list, (int64_t)count * 4);
  for (int32_t i = 0; i < count; i++) tsi_wasi_put_u32(dst + (size_t)i * 4, (uint32_t)ready[i]);
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)list);
  tsi_wasi_put_u32(p + 4, (uint32_t)count);
  free(handles);
  free(ready);
}

void ts_wasi2_poll_pollable_block(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  int32_t ready;
  tsi_wasi_poll_many(&h, 1, &ready, 1);
}

int32_t ts_wasi2_poll_pollable_ready(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  int32_t ready;
  return tsi_wasi_poll_many(&h, 1, &ready, 0) > 0;
}

void ts_wasi2_poll_pollable_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_POLLABLE);
  if (r->u.poll.what == TSI_WASI_P_SOCK) tsi_wasi_sock_unref(r->u.poll.sock);
  tsi_wasi_handle_free(h);
}

// --------------------------------------------------------------- streams


// `result<list<u8>, stream-error>`: the discriminant, then the list at four.
static void input_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t len, int32_t ret, int block) {
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_IN);
  TsWasiStream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 12, 4, 0);
    return;
  }
  int err = 0;
  char *buf = tsi_wasi_scratch();
  int64_t got = tsi_wasi_stream_read(s, buf, len, block, &err);
  if (got == -1) {
    s->closed = 1;
    stream_fail(m, ret, 12, 4, 0);
    return;
  }
  if (got == -2) {
    s->closed = 1;
    stream_fail(m, ret, 12, 4, err);
    return;
  }
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 1, got);
  if (got) memcpy(tsi_wasi_area(m, list, got), buf, (size_t)got);
  char *p = tsi_wasi_area(m, ret, 12);
  p[0] = 0;
  tsi_wasi_put_u32(p + 4, (uint32_t)list);
  tsi_wasi_put_u32(p + 8, (uint32_t)got);
}

void ts_wasi2_streams_input_stream_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  input_read(m, realloc_fn, h, len, ret, 0);
}

void ts_wasi2_streams_input_stream_blocking_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  input_read(m, realloc_fn, h, len, ret, 1);
}

// `result<u64, stream-error>`: the discriminant, then the count at eight.
static void input_skip(TsWasmMemory *m, int32_t h, int64_t len, int32_t ret, int block) {
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_IN);
  TsWasiStream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 16, 8, 0);
    return;
  }
  int err = 0;
  int64_t got = tsi_wasi_stream_read(s, tsi_wasi_scratch(), len, block, &err);
  if (got == -1) {
    s->closed = 1;
    stream_fail(m, ret, 16, 8, 0);
    return;
  }
  if (got == -2) {
    s->closed = 1;
    stream_fail(m, ret, 16, 8, err);
    return;
  }
  char *p = tsi_wasi_area(m, ret, 16);
  memset(p, 0, 16);
  tsi_wasi_put_u64(p + 8, (uint64_t)got);
}

void ts_wasi2_streams_input_stream_skip(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  (void)realloc_fn;
  input_skip(m, h, len, ret, 0);
}

void ts_wasi2_streams_input_stream_blocking_skip(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  (void)realloc_fn;
  input_skip(m, h, len, ret, 1);
}

int32_t ts_wasi2_streams_input_stream_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_IN);
  TsWasiStream *s = &r->u.stream;
  if (s->positional || s->closed) {
    int32_t p = tsi_wasi_handle_new(TSI_WASI_H_POLLABLE);
    tsi_wasi_handle_at(p)->u.poll.what = TSI_WASI_P_READY;
    return p;
  }
  return tsi_wasi_pollable_fd(TSI_WASI_P_FD_IN, s->fd);
}

void ts_wasi2_streams_input_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_stream_drop(h, TSI_WASI_H_IN);
}

// What `check-write` permits: a file takes a megabyte, a socket or a pipe
// what wasmtime's own stream budgets.
static int64_t output_permit(TsWasiStream *s) {
  if (s->positional || s->append) return 1024 * 1024;
  if (!tsi_wasi_fd_ready(s->fd, POLLOUT, 0)) return 0;
  return s->sock ? TSI_WASI_STREAM_CHUNK : 8192;
}

void ts_wasi2_streams_output_stream_check_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_OUT);
  TsWasiStream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 16, 8, 0);
    return;
  }
  int64_t permit = output_permit(s);
  char *p = tsi_wasi_area(m, ret, 16);
  memset(p, 0, 16);
  tsi_wasi_put_u64(p + 8, (uint64_t)permit);
}

// `result<_, stream-error>`: the discriminant, then the error at four.
static void output_write(TsWasmMemory *m, int32_t h, int32_t buf, int32_t len, int32_t ret) {
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_OUT);
  TsWasiStream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 12, 4, 0);
    return;
  }
  const char *p = tsi_wasi_area(m, buf, len);
  // The runtime's own console line, if one is waiting, goes out first, so
  // what the host printed before starting the module stays before what the
  // module prints.
  if (s->fd == 1 || s->fd == 2) tsi_log_flush();
  int e = tsi_wasi_stream_write(s, p, len);
  if (e) {
    s->closed = 1;
    stream_fail(m, ret, 12, 4, e == EPIPE ? 0 : e);
    return;
  }
  char *o = tsi_wasi_area(m, ret, 12);
  memset(o, 0, 12);
}

void ts_wasi2_streams_output_stream_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t buf, int32_t len, int32_t ret) {
  (void)realloc_fn;
  output_write(m, h, buf, len, ret);
}

void ts_wasi2_streams_output_stream_blocking_write_and_flush(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t buf, int32_t len, int32_t ret) {
  (void)realloc_fn;
  output_write(m, h, buf, len, ret);
}

static void output_zeroes(TsWasmMemory *m, int32_t h, int64_t len, int32_t ret) {
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_OUT);
  TsWasiStream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 12, 4, 0);
    return;
  }
  char *z = tsi_wasi_scratch();
  memset(z, 0, TSI_WASI_STREAM_CHUNK);
  while (len > 0) {
    int64_t n = len > TSI_WASI_STREAM_CHUNK ? TSI_WASI_STREAM_CHUNK : len;
    int e = tsi_wasi_stream_write(s, z, n);
    if (e) {
      s->closed = 1;
      stream_fail(m, ret, 12, 4, e == EPIPE ? 0 : e);
      return;
    }
    len -= n;
  }
  char *o = tsi_wasi_area(m, ret, 12);
  memset(o, 0, 12);
}

void ts_wasi2_streams_output_stream_write_zeroes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  (void)realloc_fn;
  output_zeroes(m, h, len, ret);
}

void ts_wasi2_streams_output_stream_blocking_write_zeroes_and_flush(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  (void)realloc_fn;
  output_zeroes(m, h, len, ret);
}

// Nothing here buffers, so a flush has nothing to do but say whether the
// stream is still open.
static void output_flush(TsWasmMemory *m, int32_t h, int32_t ret) {
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_OUT);
  if (r->u.stream.closed) {
    stream_fail(m, ret, 12, 4, 0);
    return;
  }
  char *o = tsi_wasi_area(m, ret, 12);
  memset(o, 0, 12);
}

void ts_wasi2_streams_output_stream_flush(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  output_flush(m, h, ret);
}

void ts_wasi2_streams_output_stream_blocking_flush(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  output_flush(m, h, ret);
}

// `result<u64, stream-error>` at sixteen: as many bytes moved from `src`
// as one read gives and the destination accepts.
static void output_splice(TsWasmMemory *m, int32_t h, int32_t src, int64_t len, int32_t ret, int block) {
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_OUT);
  TsWasiHandle *in = tsi_wasi_handle(src, TSI_WASI_H_IN);
  TsWasiStream *out = &r->u.stream;
  TsWasiStream *from = &in->u.stream;
  if (out->closed || from->closed) {
    stream_fail(m, ret, 16, 8, 0);
    return;
  }
  int64_t permit = output_permit(out);
  if (permit == 0 && block) {
    tsi_wasi_fd_ready(out->fd, POLLOUT, -1);
    permit = TSI_WASI_STREAM_CHUNK;
  }
  if (len > permit) len = permit;
  int err = 0;
  char *buf = tsi_wasi_scratch();
  int64_t got = tsi_wasi_stream_read(from, buf, len, block, &err);
  if (got == -1) {
    from->closed = 1;
    stream_fail(m, ret, 16, 8, 0);
    return;
  }
  if (got == -2) {
    from->closed = 1;
    stream_fail(m, ret, 16, 8, err);
    return;
  }
  int e = tsi_wasi_stream_write(out, buf, got);
  if (e) {
    out->closed = 1;
    stream_fail(m, ret, 16, 8, e == EPIPE ? 0 : e);
    return;
  }
  char *p = tsi_wasi_area(m, ret, 16);
  memset(p, 0, 16);
  tsi_wasi_put_u64(p + 8, (uint64_t)got);
}

void ts_wasi2_streams_output_stream_splice(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t src, int64_t len, int32_t ret) {
  (void)realloc_fn;
  output_splice(m, h, src, len, ret, 0);
}

void ts_wasi2_streams_output_stream_blocking_splice(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t src, int64_t len, int32_t ret) {
  (void)realloc_fn;
  output_splice(m, h, src, len, ret, 1);
}

int32_t ts_wasi2_streams_output_stream_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_OUT);
  TsWasiStream *s = &r->u.stream;
  if (s->positional || s->append || s->closed) {
    int32_t p = tsi_wasi_handle_new(TSI_WASI_H_POLLABLE);
    tsi_wasi_handle_at(p)->u.poll.what = TSI_WASI_P_READY;
    return p;
  }
  return tsi_wasi_pollable_fd(TSI_WASI_P_FD_OUT, s->fd);
}

void ts_wasi2_streams_output_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_stream_drop(h, TSI_WASI_H_OUT);
}

// ------------------------------------------------------------ filesystem

static TsWasiDesc *desc(int32_t h) { return &tsi_wasi_handle(h, TSI_WASI_H_DESC)->u.desc; }

void ts_wasi2_preopens_get_directories(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret) {
  tsi_wasi_host();
  int n = 0;
  for (int i = 0; i < tsi_wasi_host()->nfds; i++) n += tsi_wasi_host()->fds[i].used && tsi_wasi_host()->fds[i].is_preopen;
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)n * 12);
  int k = 0;
  for (int i = 0; i < tsi_wasi_host()->nfds; i++) {
    if (!tsi_wasi_host()->fds[i].used || !tsi_wasi_host()->fds[i].is_preopen) continue;
    int host = dup(tsi_wasi_host()->fds[i].host);
    int32_t h = tsi_wasi_desc_new(host, 1);
    TsWasiDesc *f = &tsi_wasi_handle_at(h)->u.desc;
    f->is_preopen = 1;
    f->guest_name = tsi_wasi_strdup(tsi_wasi_host()->fds[i].guest_name);
    f->real_root = tsi_wasi_strdup(tsi_wasi_host()->fds[i].real_root);
    tsi_wasi_put_str(m, realloc_fn, list + k * 12 + 4, tsi_wasi_host()->fds[i].guest_name);
    tsi_wasi_put_u32(tsi_wasi_area(m, list + k * 12, 4), (uint32_t)h);
    k++;
  }
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)list);
  tsi_wasi_put_u32(p + 4, (uint32_t)n);
}

// `result<own<stream>, error-code>` at eight: the handle at four.
static void handle_result(TsWasmMemory *m, int32_t ret, int32_t h) {
  char *p = tsi_wasi_area(m, ret, 8);
  p[0] = 0;
  p[1] = 0;
  p[2] = 0;
  p[3] = 0;
  tsi_wasi_put_u32(p + 4, (uint32_t)h);
}

void ts_wasi2_fs_descriptor_read_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t offset, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  if (f->is_dir) {
    fail_at(m, ret, 8, 4, tsi_wasi_fs_code(EISDIR));
    return;
  }
  handle_result(m, ret, tsi_wasi_stream_new(TSI_WASI_H_IN, f->host, 0, 1, offset, 0, NULL));
}

void ts_wasi2_fs_descriptor_write_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t offset, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  if (f->is_dir) {
    fail_at(m, ret, 8, 4, tsi_wasi_fs_code(EISDIR));
    return;
  }
  handle_result(m, ret, tsi_wasi_stream_new(TSI_WASI_H_OUT, f->host, 0, 1, offset, 0, NULL));
}

void ts_wasi2_fs_descriptor_append_via_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  if (f->is_dir) {
    fail_at(m, ret, 8, 4, tsi_wasi_fs_code(EISDIR));
    return;
  }
  handle_result(m, ret, tsi_wasi_stream_new(TSI_WASI_H_OUT, f->host, 0, 0, 0, 1, NULL));
}

void ts_wasi2_fs_descriptor_advise(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t offset, int64_t len, int32_t advice, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  int a;
  switch (advice) {
    case 1: a = POSIX_FADV_SEQUENTIAL; break;
    case 2: a = POSIX_FADV_RANDOM; break;
    case 3: a = POSIX_FADV_WILLNEED; break;
    case 4: a = POSIX_FADV_DONTNEED; break;
    case 5: a = POSIX_FADV_NOREUSE; break;
    default: a = POSIX_FADV_NORMAL; break;
  }
  int e = posix_fadvise(f->host, (off_t)offset, (off_t)len, a);
  if (e) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_sync_data(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
#if defined(__APPLE__)
  int rc = fsync(f->host);
#else
  int rc = fdatasync(f->host);
#endif
  if (rc != 0 && errno != EINVAL) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(errno));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_sync(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  if (fsync(f->host) != 0 && errno != EINVAL) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(errno));
    return;
  }
  ok_unit(m, ret);
}

// `result<descriptor-flags, error-code>`: two bytes, the flags at one.
void ts_wasi2_fs_descriptor_get_flags(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  int fl = fcntl(f->host, F_GETFL);
  if (fl < 0) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(errno));
    return;
  }
  int flags = 0;
  int acc = fl & O_ACCMODE;
  if (acc == O_RDONLY || acc == O_RDWR) flags |= 1;
  if (acc == O_WRONLY || acc == O_RDWR) flags |= 2;
#ifdef O_SYNC
  if ((fl & O_SYNC) == O_SYNC) flags |= 4;
#endif
#ifdef O_DSYNC
  if (fl & O_DSYNC) flags |= 8;
#endif
  if (f->is_dir) flags = 1 | 32;
  char *p = tsi_wasi_area(m, ret, 2);
  p[0] = 0;
  p[1] = (char)flags;
}

void ts_wasi2_fs_descriptor_get_type(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  struct stat st;
  if (fstat(f->host, &st) != 0) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(errno));
    return;
  }
  char *p = tsi_wasi_area(m, ret, 2);
  p[0] = 0;
  p[1] = (char)tsi_wasi_fs_type(st.st_mode);
}

void ts_wasi2_fs_descriptor_set_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t size, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  if (ftruncate(f->host, (off_t)size) != 0) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(errno));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_set_times(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t at, int64_t as, int32_t an, int32_t mt, int64_t ms, int32_t mn, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  struct timespec ts[2];
  tsi_wasi_new_timestamp(&ts[0], at, as, an);
  tsi_wasi_new_timestamp(&ts[1], mt, ms, mn);
  if (futimens(f->host, ts) != 0) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(errno));
    return;
  }
  ok_unit(m, ret);
}

// `result<tuple<list<u8>, bool>, error-code>`, sixteen bytes: the list at
// four and the end-of-file flag at twelve.
void ts_wasi2_fs_descriptor_read(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t len, int64_t offset, int32_t ret) {
  TsWasiDesc *f = desc(h);
  if (f->is_dir) {
    fail_at(m, ret, 16, 4, tsi_wasi_fs_code(EISDIR));
    return;
  }
  if (len > TSI_WASI_STREAM_CHUNK) len = TSI_WASI_STREAM_CHUNK;
  char *buf = tsi_wasi_scratch();
  ssize_t got;
  do { got = pread(f->host, buf, (size_t)len, (off_t)offset); } while (got < 0 && errno == EINTR);
  if (got < 0) {
    fail_at(m, ret, 16, 4, tsi_wasi_fs_code(errno));
    return;
  }
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 1, got);
  if (got) memcpy(tsi_wasi_area(m, list, got), buf, (size_t)got);
  char *p = tsi_wasi_area(m, ret, 16);
  memset(p, 0, 16);
  tsi_wasi_put_u32(p + 4, (uint32_t)list);
  tsi_wasi_put_u32(p + 8, (uint32_t)got);
  p[12] = got == 0 && len > 0;
}

void ts_wasi2_fs_descriptor_write(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t buf, int32_t len, int64_t offset, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  const char *p = tsi_wasi_area(m, buf, len);
  ssize_t put;
  do { put = pwrite(f->host, p, (size_t)len, (off_t)offset); } while (put < 0 && errno == EINTR);
  if (put < 0) {
    fail_at(m, ret, 16, 8, tsi_wasi_fs_code(errno));
    return;
  }
  char *o = tsi_wasi_area(m, ret, 16);
  memset(o, 0, 16);
  tsi_wasi_put_u64(o + 8, (uint64_t)put);
}

void ts_wasi2_fs_descriptor_read_directory(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  int fd = dup(f->host);
  if (fd < 0) {
    fail_at(m, ret, 8, 4, tsi_wasi_fs_code(errno));
    return;
  }
  DIR *d = fdopendir(fd);
  if (!d) {
    int e = errno;
    close(fd);
    fail_at(m, ret, 8, 4, tsi_wasi_fs_code(e));
    return;
  }
  rewinddir(d);
  int32_t s = tsi_wasi_handle_new(TSI_WASI_H_DIRSTREAM);
  tsi_wasi_handle_at(s)->u.dir = d;
  handle_result(m, ret, s);
}

// `result<option<directory-entry>, error-code>`, twenty bytes: the option
// at four, the type at eight and the name at twelve. The two entries a
// directory names itself by are left out, as wasmtime leaves them out; the
// guest's libc puts them back.
void ts_wasi2_fs_directory_entry_stream_read_directory_entry(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_DIRSTREAM);
  struct dirent *e;
  for (;;) {
    errno = 0;
    e = readdir(r->u.dir);
    if (!e) {
      if (errno) {
        fail_at(m, ret, 20, 4, tsi_wasi_fs_code(errno));
        return;
      }
      char *p = tsi_wasi_area(m, ret, 20);
      memset(p, 0, 20);
      return;
    }
    if (strcmp(e->d_name, ".") != 0 && strcmp(e->d_name, "..") != 0) break;
  }
  int t = 0;
#ifdef DT_REG
  switch (e->d_type) {
    case DT_BLK: t = 1; break;
    case DT_CHR: t = 2; break;
    case DT_DIR: t = 3; break;
    case DT_FIFO: t = 4; break;
    case DT_LNK: t = 5; break;
    case DT_REG: t = 6; break;
    case DT_SOCK: t = 7; break;
    default: t = 0; break;
  }
#endif
  if (t == 0) {
    struct stat st;
    if (fstatat(dirfd(r->u.dir), e->d_name, &st, AT_SYMLINK_NOFOLLOW) == 0) t = tsi_wasi_fs_type(st.st_mode);
  }
  char name[256];
  size_t nl = strlen(e->d_name);
  if (nl >= sizeof name) nl = sizeof name - 1;
  memcpy(name, e->d_name, nl);
  name[nl] = 0;
  tsi_wasi_put_bytes(m, realloc_fn, ret + 12, name, (int64_t)nl);
  char *p = tsi_wasi_area(m, ret, 20);
  p[0] = 0;
  p[4] = 1;
  p[8] = (char)t;
}

void ts_wasi2_fs_directory_entry_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_DIRSTREAM);
  closedir(r->u.dir);
  tsi_wasi_handle_free(h);
}

void ts_wasi2_fs_descriptor_create_directory_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  if (!e && mkdirat(dir->host, rel, 0755) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

// `result<descriptor-stat, error-code>`, 104 bytes: the stat at eight, which
// is the type at zero, the link count at eight, the size at sixteen and
// three optional datetimes at twenty-four, forty-eight and seventy-two.
static void stat_write(TsWasmMemory *m, int32_t ret, const struct stat *st) {
  char *p = tsi_wasi_area(m, ret, 104);
  memset(p, 0, 104);
  char *s = p + 8;
  s[0] = (char)tsi_wasi_fs_type(st->st_mode);
  tsi_wasi_put_u64(s + 8, (uint64_t)st->st_nlink);
  tsi_wasi_put_u64(s + 16, (uint64_t)st->st_size);
#if defined(__APPLE__)
  struct timespec a = st->st_atimespec, mt = st->st_mtimespec, c = st->st_ctimespec;
#else
  struct timespec a = st->st_atim, mt = st->st_mtim, c = st->st_ctim;
#endif
  s[24] = 1;
  tsi_wasi_instant_write(s + 32, &a);
  s[48] = 1;
  tsi_wasi_instant_write(s + 56, &mt);
  s[72] = 1;
  tsi_wasi_instant_write(s + 80, &c);
}

void ts_wasi2_fs_descriptor_stat(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  struct stat st;
  if (fstat(f->host, &st) != 0) {
    fail_at(m, ret, 104, 8, tsi_wasi_fs_code(errno));
    return;
  }
  stat_write(m, ret, &st);
}

void ts_wasi2_fs_descriptor_stat_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t flags, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  struct stat st;
  if (!e && fstatat(dir->host, rel, &st, (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 104, 8, tsi_wasi_fs_code(e));
    return;
  }
  stat_write(m, ret, &st);
}

void ts_wasi2_fs_descriptor_set_times_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t flags, int32_t path, int32_t len, int32_t at, int64_t as, int32_t an, int32_t mt, int64_t ms, int32_t mn, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  struct timespec ts[2];
  tsi_wasi_new_timestamp(&ts[0], at, as, an);
  tsi_wasi_new_timestamp(&ts[1], mt, ms, mn);
  if (!e && utimensat(dir->host, rel, ts, (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_link_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t flags, int32_t old_path, int32_t old_len, int32_t to, int32_t new_path, int32_t new_len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *a = desc(h);
  TsWasiDesc *b = desc(to);
  char from[TSI_WASI_PATH_MAX];
  char dest[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, a, old_path, old_len, from, sizeof from);
  if (!e) e = tsi_wasi_desc_path(m, b, new_path, new_len, dest, sizeof dest);
  if (!e && linkat(a->host, from, b->host, dest, (flags & 1) ? AT_SYMLINK_FOLLOW : 0) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

// The open flags and the descriptor flags, as the two flag words carry
// them: create, directory, exclusive and truncate in the first; read,
// write and the three sync flags in the second.
void ts_wasi2_fs_descriptor_open_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path_flags, int32_t path, int32_t len, int32_t oflags, int32_t dflags, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  if (e) {
    fail_at(m, ret, 8, 4, tsi_wasi_fs_code(e));
    return;
  }
  TsWasiOpen want = {
    .create = (oflags & 1) != 0, .directory = (oflags & 2) != 0, .exclusive = (oflags & 4) != 0,
    .truncate = (oflags & 8) != 0, .follow = (path_flags & 1) != 0,
    .read = (dflags & 1) != 0, .write = (dflags & 2) != 0,
    .dsync = (dflags & 8) != 0, .sync = (dflags & 20) != 0,
  };
  int host = openat(dir->host, rel, tsi_wasi_open_flags(&want), 0644);
  if (host < 0) {
    fail_at(m, ret, 8, 4, tsi_wasi_fs_code(errno));
    return;
  }
  struct stat st;
  int is_dir = fstat(host, &st) == 0 && S_ISDIR(st.st_mode);
  handle_result(m, ret, tsi_wasi_desc_new(host, is_dir));
}

void ts_wasi2_fs_descriptor_readlink_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  TsWasiDesc *dir = desc(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  char target[TSI_WASI_PATH_MAX];
  ssize_t got = -1;
  if (!e) {
    got = readlinkat(dir->host, rel, target, sizeof target - 1);
    if (got < 0) e = errno;
  }
  if (e) {
    fail_at(m, ret, 12, 4, tsi_wasi_fs_code(e));
    return;
  }
  tsi_wasi_put_bytes(m, realloc_fn, ret + 4, target, got);
  char *p = tsi_wasi_area(m, ret, 12);
  p[0] = 0;
}

void ts_wasi2_fs_descriptor_remove_directory_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  if (!e && unlinkat(dir->host, rel, AT_REMOVEDIR) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_rename_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t old_path, int32_t old_len, int32_t to, int32_t new_path, int32_t new_len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *a = desc(h);
  TsWasiDesc *b = desc(to);
  char from[TSI_WASI_PATH_MAX];
  char dest[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, a, old_path, old_len, from, sizeof from);
  if (!e) e = tsi_wasi_desc_path(m, b, new_path, new_len, dest, sizeof dest);
  if (!e && renameat(a->host, from, b->host, dest) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_symlink_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t old_path, int32_t old_len, int32_t new_path, int32_t new_len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, new_path, new_len, rel, sizeof rel);
  const char *t = tsi_wasi_area(m, old_path, old_len);
  char target[TSI_WASI_PATH_MAX];
  if (!e && (size_t)old_len + 1 > sizeof target) e = ENAMETOOLONG;
  if (!e) {
    memcpy(target, t, (size_t)old_len);
    target[old_len] = 0;
    // An absolute target is refused, as the preview 1 sandbox refuses it:
    // following it would leave the directory the descriptor names.
    if (target[0] == '/') e = EPERM;
    else if (symlinkat(target, dir->host, rel) != 0) e = errno;
  }
  if (e) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_unlink_file_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  if (!e && unlinkat(dir->host, rel, 0) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, tsi_wasi_fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

int32_t ts_wasi2_fs_descriptor_is_same_object(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t a, int32_t b) {
  (void)m;
  (void)realloc_fn;
  TsWasiDesc *x = desc(a);
  TsWasiDesc *y = desc(b);
  struct stat sa, sb;
  if (fstat(x->host, &sa) != 0 || fstat(y->host, &sb) != 0) return 0;
  return sa.st_dev == sb.st_dev && sa.st_ino == sb.st_ino;
}

// `result<metadata-hash-value, error-code>`, twenty-four bytes: the two
// words at eight and sixteen. The inode is the lower word, which is what
// the guest's libc reports as `st_ino`, and the device the upper.
static void hash_write(TsWasmMemory *m, int32_t ret, const struct stat *st) {
  char *p = tsi_wasi_area(m, ret, 24);
  memset(p, 0, 24);
  tsi_wasi_put_u64(p + 8, (uint64_t)st->st_ino);
  tsi_wasi_put_u64(p + 16, (uint64_t)st->st_dev);
}

void ts_wasi2_fs_descriptor_metadata_hash(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  struct stat st;
  if (fstat(f->host, &st) != 0) {
    fail_at(m, ret, 24, 8, tsi_wasi_fs_code(errno));
    return;
  }
  hash_write(m, ret, &st);
}

void ts_wasi2_fs_descriptor_metadata_hash_at(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t flags, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  TsWasiDesc *dir = desc(h);
  char rel[TSI_WASI_PATH_MAX];
  int e = tsi_wasi_desc_path(m, dir, path, len, rel, sizeof rel);
  struct stat st;
  if (!e && fstatat(dir->host, rel, &st, (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 24, 8, tsi_wasi_fs_code(e));
    return;
  }
  hash_write(m, ret, &st);
}

void ts_wasi2_fs_descriptor_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  TsWasiDesc *f = desc(h);
  if (f->dir) closedir(f->dir);
  else if (f->host >= 0) close(f->host);
  free(f->guest_name);
  free(f->real_root);
  tsi_wasi_handle_free(h);
}

// --------------------------------------------------------------- sockets

int32_t ts_wasi2_instance_network_instance_network(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_handle_new(TSI_WASI_H_NETWORK);
}

void ts_wasi2_network_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_handle(h, TSI_WASI_H_NETWORK);
  tsi_wasi_handle_free(h);
}

static TsWasiSock *tcp(int32_t h) { return tsi_wasi_handle(h, TSI_WASI_H_TCP)->u.sock; }
static TsWasiSock *udp(int32_t h) { return tsi_wasi_handle(h, TSI_WASI_H_UDP)->u.sock; }

// `result<own<socket>, error-code>` at eight.
static void create_socket(TsWasmMemory *m, int32_t family, int type, int kind, int32_t ret) {
  int fd = -1;
  int32_t e = tsi_wasi_socket_open(family, type, &fd);
  if (e) {
    fail_at(m, ret, 8, 4, e);
    return;
  }
  int32_t h = tsi_wasi_handle_new(kind);
  tsi_wasi_handle_at(h)->u.sock = tsi_wasi_sock_new(fd, family == 1 ? AF_INET6 : AF_INET);
  handle_result(m, ret, h);
}

void ts_wasi2_tcp_create_socket(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t family, int32_t ret) {
  (void)realloc_fn;
  create_socket(m, family, SOCK_STREAM, TSI_WASI_H_TCP, ret);
}

void ts_wasi2_udp_create_socket(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t family, int32_t ret) {
  (void)realloc_fn;
  create_socket(m, family, SOCK_DGRAM, TSI_WASI_H_UDP, ret);
}

// `start-bind` for either kind: the address must be the socket's family.
static void start_bind(TsWasmMemory *m, TsWasiSock *s, int32_t net, const int32_t *a, int32_t ret) {
  tsi_wasi_handle(net, TSI_WASI_H_NETWORK);
  TsSockAddr sa;
  socklen_t len;
  int32_t e = tsi_wasi_addr_from_flat(a, &sa, &len) < 0 ? TSI_WASI_NET_INVALID : tsi_wasi_sock_bind(s, &sa, len);
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  ok_unit(m, ret);
}

static void finish_op(TsWasmMemory *m, TsWasiSock *s, int op, int32_t ret) {
  if (s->op != op) {
    fail_at(m, ret, 2, 1, TSI_WASI_NET_NOT_IN_PROGRESS);
    return;
  }
  s->op = TSI_WASI_OP_NONE;
  ok_unit(m, ret);
}

void ts_wasi2_tcp_start_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t net, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  start_bind(m, tcp(h), net, a, ret);
}

void ts_wasi2_tcp_finish_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  finish_op(m, tcp(h), TSI_WASI_OP_BIND, ret);
}

void ts_wasi2_tcp_start_connect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t net, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = tcp(h);
  tsi_wasi_handle(net, TSI_WASI_H_NETWORK);
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  TsSockAddr sa;
  socklen_t len;
  int32_t e = tsi_wasi_addr_from_flat(a, &sa, &len) < 0 ? TSI_WASI_NET_INVALID : tsi_wasi_sock_connect(s, &sa, len);
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  ok_unit(m, ret);
}

// `result<tuple<own<input-stream>, own<output-stream>>, error-code>`, twelve
// bytes: the two handles at four and eight.
static void streams_of(TsWasmMemory *m, int32_t ret, TsWasiSock *s) {
  int32_t in = tsi_wasi_stream_new(TSI_WASI_H_IN, s->fd, 0, 0, 0, 0, s);
  int32_t out = tsi_wasi_stream_new(TSI_WASI_H_OUT, s->fd, 0, 0, 0, 0, s);
  char *p = tsi_wasi_area(m, ret, 12);
  memset(p, 0, 12);
  tsi_wasi_put_u32(p + 4, (uint32_t)in);
  tsi_wasi_put_u32(p + 8, (uint32_t)out);
}

void ts_wasi2_tcp_finish_connect(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = tcp(h);
  if (s->op != TSI_WASI_OP_CONNECT) {
    fail_at(m, ret, 12, 4, TSI_WASI_NET_NOT_IN_PROGRESS);
    return;
  }
  if (!tsi_wasi_fd_ready(s->fd, POLLOUT, 0)) {
    fail_at(m, ret, 12, 4, TSI_WASI_NET_WOULD_BLOCK);
    return;
  }
  int32_t e = tsi_wasi_sock_connect_result(s);
  if (e) {
    fail_at(m, ret, 12, 4, e);
    return;
  }
  streams_of(m, ret, s);
}

void ts_wasi2_tcp_start_listen(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  int32_t e = tsi_wasi_sock_listen(tcp(h));
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_tcp_finish_listen(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  finish_op(m, tcp(h), TSI_WASI_OP_LISTEN, ret);
}

// `result<tuple<own<tcp-socket>, own<input-stream>, own<output-stream>>,
// error-code>`, sixteen bytes: the three handles at four, eight and twelve.
void ts_wasi2_tcp_accept(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *c = NULL;
  int32_t e = tsi_wasi_sock_accept(tcp(h), &c);
  if (e) {
    fail_at(m, ret, 16, 4, e);
    return;
  }
  int32_t ch = tsi_wasi_handle_new(TSI_WASI_H_TCP);
  tsi_wasi_handle_at(ch)->u.sock = c;
  int32_t in = tsi_wasi_stream_new(TSI_WASI_H_IN, c->fd, 0, 0, 0, 0, c);
  int32_t out = tsi_wasi_stream_new(TSI_WASI_H_OUT, c->fd, 0, 0, 0, 0, c);
  char *p = tsi_wasi_area(m, ret, 16);
  memset(p, 0, 16);
  tsi_wasi_put_u32(p + 4, (uint32_t)ch);
  tsi_wasi_put_u32(p + 8, (uint32_t)in);
  tsi_wasi_put_u32(p + 12, (uint32_t)out);
}

// `result<ip-socket-address, error-code>`, thirty-six bytes: the address
// at four.
static void addr_result(TsWasmMemory *m, int32_t ret, TsWasiSock *s, int peer) {
  TsSockAddr sa;
  int32_t e = tsi_wasi_sock_address(s, peer, &sa);
  if (e) {
    fail_at(m, ret, 36, 4, e);
    return;
  }
  char *p = tsi_wasi_area(m, ret, 36);
  p[0] = 0;
  tsi_wasi_addr_write(p + 4, &sa);
}

void ts_wasi2_tcp_local_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = tcp(h);
  if (s->state == TSI_WASI_S_NEW) {
    fail_at(m, ret, 36, 4, TSI_WASI_NET_INVALID_STATE);
    return;
  }
  addr_result(m, ret, s, 0);
}

void ts_wasi2_tcp_remote_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = tcp(h);
  if (s->state != TSI_WASI_S_CONNECTED) {
    fail_at(m, ret, 36, 4, TSI_WASI_NET_INVALID_STATE);
    return;
  }
  addr_result(m, ret, s, 1);
}

int32_t ts_wasi2_tcp_is_listening(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return tcp(h)->state == TSI_WASI_S_LISTENING;
}

int32_t ts_wasi2_tcp_address_family(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return tcp(h)->family == AF_INET6;
}

void ts_wasi2_tcp_set_listen_backlog_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  int32_t e = tsi_wasi_sock_backlog(tcp(h), value);
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  ok_unit(m, ret);
}

// A socket option read as a `result<T, error-code>` whose payload is
// `width` bytes wide at `at`.
static void sockopt_get(TsWasmMemory *m, int32_t ret, TsWasiSock *s, int level, int name, int64_t at, int width, int64_t scale) {
  int v = 0;
  int32_t e = tsi_wasi_sockopt_get(s, level, name, &v);
  if (e) {
    fail_at(m, ret, at + width, at, e);
    return;
  }
  char *p = tsi_wasi_area(m, ret, at + width);
  memset(p, 0, (size_t)(at + width));
  int64_t val = (int64_t)v * scale;
  switch (width) {
    case 1: p[at] = (char)val; break;
    case 4: tsi_wasi_put_u32(p + at, (uint32_t)val); break;
    default: tsi_wasi_put_u64(p + at, (uint64_t)val); break;
  }
}

static void sockopt_set(TsWasmMemory *m, int32_t ret, TsWasiSock *s, int level, int name, int64_t v) {
  int32_t e = tsi_wasi_sockopt_set(s, level, name, v);
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  ok_unit(m, ret);
}


void ts_wasi2_tcp_keep_alive_enabled(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  int v = 0;
  int32_t e = tsi_wasi_sockopt_get(tcp(h), SOL_SOCKET, SO_KEEPALIVE, &v);
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  char *p = tsi_wasi_area(m, ret, 2);
  p[0] = 0;
  p[1] = v != 0;
}

void ts_wasi2_tcp_set_keep_alive_enabled(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  sockopt_set(m, ret, tcp(h), SOL_SOCKET, SO_KEEPALIVE, value != 0);
}

void ts_wasi2_tcp_keep_alive_idle_time(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  sockopt_get(m, ret, tcp(h), IPPROTO_TCP, TSI_WASI_TCP_KEEPIDLE, 8, 8, 1000000000);
}

void ts_wasi2_tcp_set_keep_alive_idle_time(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  if (value <= 0) {
    fail_at(m, ret, 2, 1, TSI_WASI_NET_INVALID);
    return;
  }
  sockopt_set(m, ret, tcp(h), IPPROTO_TCP, TSI_WASI_TCP_KEEPIDLE, tsi_wasi_to_seconds(value));
}

void ts_wasi2_tcp_keep_alive_interval(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  sockopt_get(m, ret, tcp(h), IPPROTO_TCP, TCP_KEEPINTVL, 8, 8, 1000000000);
}

void ts_wasi2_tcp_set_keep_alive_interval(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  if (value <= 0) {
    fail_at(m, ret, 2, 1, TSI_WASI_NET_INVALID);
    return;
  }
  sockopt_set(m, ret, tcp(h), IPPROTO_TCP, TCP_KEEPINTVL, tsi_wasi_to_seconds(value));
}

void ts_wasi2_tcp_keep_alive_count(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  sockopt_get(m, ret, tcp(h), IPPROTO_TCP, TCP_KEEPCNT, 4, 4, 1);
}

void ts_wasi2_tcp_set_keep_alive_count(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  if (value <= 0) {
    fail_at(m, ret, 2, 1, TSI_WASI_NET_INVALID);
    return;
  }
  sockopt_set(m, ret, tcp(h), IPPROTO_TCP, TCP_KEEPCNT, value);
}

static void hop_limit_get(TsWasmMemory *m, int32_t ret, TsWasiSock *s) {
  int v = 0;
  int32_t e = tsi_wasi_sock_hop_limit(s, &v);
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  char *p = tsi_wasi_area(m, ret, 2);
  p[0] = 0;
  p[1] = (char)v;
}

static void hop_limit_set(TsWasmMemory *m, int32_t ret, TsWasiSock *s, int32_t value) {
  int32_t e = tsi_wasi_sock_set_hop_limit(s, value);
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_tcp_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  hop_limit_get(m, ret, tcp(h));
}

void ts_wasi2_tcp_set_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  hop_limit_set(m, ret, tcp(h), value);
}


static void buffer_get(TsWasmMemory *m, int32_t ret, TsWasiSock *s, int name) {
  int64_t v = 0;
  int32_t e = tsi_wasi_sock_buffer(s, name, &v);
  if (e) {
    fail_at(m, ret, 16, 8, e);
    return;
  }
  char *p = tsi_wasi_area(m, ret, 16);
  memset(p, 0, 16);
  tsi_wasi_put_u64(p + 8, (uint64_t)v);
}

static void buffer_set(TsWasmMemory *m, int32_t ret, TsWasiSock *s, int name, int64_t value) {
  int32_t e = tsi_wasi_sock_set_buffer(s, name, value);
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_tcp_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get(m, ret, tcp(h), SO_RCVBUF);
}

void ts_wasi2_tcp_set_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  buffer_set(m, ret, tcp(h), SO_RCVBUF, value);
}

void ts_wasi2_tcp_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get(m, ret, tcp(h), SO_SNDBUF);
}

void ts_wasi2_tcp_set_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  buffer_set(m, ret, tcp(h), SO_SNDBUF, value);
}

int32_t ts_wasi2_tcp_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_pollable_sock(tcp(h));
}

void ts_wasi2_tcp_shutdown(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t how, int32_t ret) {
  (void)realloc_fn;
  int32_t e = tsi_wasi_sock_shutdown(tcp(h), how);
  if (e) {
    fail_at(m, ret, 2, 1, e);
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_tcp_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  TsWasiSock *s = tcp(h);
  tsi_wasi_sock_unref(s);
  tsi_wasi_handle_free(h);
}

// ------------------------------------------------------------------- UDP

void ts_wasi2_udp_start_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t net, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  start_bind(m, udp(h), net, a, ret);
}

void ts_wasi2_udp_finish_bind(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  finish_op(m, udp(h), TSI_WASI_OP_BIND, ret);
}

// `stream(remote?)`: the socket is associated with the address, or
// dissociated, and a pair of datagram streams over it answered.
void ts_wasi2_udp_stream(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t some, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = udp(h);
  int32_t e;
  if (some) {
    int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
    TsSockAddr sa;
    socklen_t len;
    e = tsi_wasi_addr_from_flat(a, &sa, &len) < 0 ? TSI_WASI_NET_INVALID : tsi_wasi_udp_associate(s, &sa, len);
  } else {
    e = tsi_wasi_udp_associate(s, NULL, 0);
  }
  if (e) {
    fail_at(m, ret, 12, 4, e);
    return;
  }
  int32_t in = tsi_wasi_stream_new(TSI_WASI_H_DGRAM_IN, s->fd, 0, 0, 0, 0, s);
  int32_t out = tsi_wasi_stream_new(TSI_WASI_H_DGRAM_OUT, s->fd, 0, 0, 0, 0, s);
  char *p = tsi_wasi_area(m, ret, 12);
  memset(p, 0, 12);
  tsi_wasi_put_u32(p + 4, (uint32_t)in);
  tsi_wasi_put_u32(p + 8, (uint32_t)out);
}

void ts_wasi2_udp_local_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = udp(h);
  if (s->state == TSI_WASI_S_NEW) {
    fail_at(m, ret, 36, 4, TSI_WASI_NET_INVALID_STATE);
    return;
  }
  addr_result(m, ret, s, 0);
}

void ts_wasi2_udp_remote_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiSock *s = udp(h);
  if (!s->has_remote) {
    fail_at(m, ret, 36, 4, TSI_WASI_NET_INVALID_STATE);
    return;
  }
  addr_result(m, ret, s, 1);
}

int32_t ts_wasi2_udp_address_family(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return udp(h)->family == AF_INET6;
}

void ts_wasi2_udp_unicast_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  hop_limit_get(m, ret, udp(h));
}

void ts_wasi2_udp_set_unicast_hop_limit(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  hop_limit_set(m, ret, udp(h), value);
}

void ts_wasi2_udp_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get(m, ret, udp(h), SO_RCVBUF);
}

void ts_wasi2_udp_set_receive_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  buffer_set(m, ret, udp(h), SO_RCVBUF, value);
}

void ts_wasi2_udp_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get(m, ret, udp(h), SO_SNDBUF);
}

void ts_wasi2_udp_set_send_buffer_size(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  buffer_set(m, ret, udp(h), SO_SNDBUF, value);
}

int32_t ts_wasi2_udp_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  udp(h);
  int32_t p = tsi_wasi_handle_new(TSI_WASI_H_POLLABLE);
  tsi_wasi_handle_at(p)->u.poll.what = TSI_WASI_P_READY;
  return p;
}

void ts_wasi2_udp_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_sock_unref(udp(h));
  tsi_wasi_handle_free(h);
}

#define MAX_DATAGRAMS 64

// `result<list<incoming-datagram>, error-code>`, twelve bytes with the list
// at four. An `incoming-datagram` is forty bytes: the bytes at zero and the
// sender at eight.
void ts_wasi2_udp_incoming_datagram_stream_receive(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int64_t max, int32_t ret) {
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_DGRAM_IN);
  TsWasiSock *s = r->u.stream.sock;
  if (max > MAX_DATAGRAMS) max = MAX_DATAGRAMS;
  struct {
    char *data;
    int64_t len;
    TsSockAddr from;
  } got[MAX_DATAGRAMS];
  int n = 0;
  int64_t sum = 0;
  int err = 0;
  while (n < max && sum < TSI_WASI_STREAM_CHUNK) {
    char *buf = malloc(TSI_WASI_STREAM_CHUNK);
    if (!buf) trap("out of memory receiving a datagram");
    int64_t len = tsi_wasi_udp_recv(s, buf, TSI_WASI_STREAM_CHUNK, &got[n].from);
    if (len <= 0) {
      free(buf);
      if (len < 0 && n == 0) err = (int)-len;
      break;
    }
    got[n].data = buf;
    got[n].len = len;
    sum += 1 + len;
    n++;
  }
  if (err) {
    fail_at(m, ret, 12, 4, tsi_wasi_net_code(err));
    return;
  }
  int32_t list = tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)n * 40);
  for (int i = 0; i < n; i++) {
    tsi_wasi_put_bytes(m, realloc_fn, list + i * 40, got[i].data, got[i].len);
    tsi_wasi_addr_write(tsi_wasi_area(m, list + i * 40 + 8, 32), &got[i].from);
    free(got[i].data);
  }
  char *p = tsi_wasi_area(m, ret, 12);
  memset(p, 0, 12);
  tsi_wasi_put_u32(p + 4, (uint32_t)list);
  tsi_wasi_put_u32(p + 8, (uint32_t)n);
}

int32_t ts_wasi2_udp_incoming_datagram_stream_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_pollable_fd(TSI_WASI_P_FD_IN, tsi_wasi_handle(h, TSI_WASI_H_DGRAM_IN)->u.stream.fd);
}

void ts_wasi2_udp_incoming_datagram_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_stream_drop(h, TSI_WASI_H_DGRAM_IN);
}

void ts_wasi2_udp_outgoing_datagram_stream_check_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_DGRAM_OUT);
  char *p = tsi_wasi_area(m, ret, 16);
  memset(p, 0, 16);
  tsi_wasi_put_u64(p + 8, tsi_wasi_fd_ready(r->u.stream.fd, POLLOUT, 0) ? MAX_DATAGRAMS : 0);
}

// `send(list<outgoing-datagram>)`: each is forty-four bytes, the bytes at
// zero and an optional address at eight, whose case sits at twelve. A
// socket with an association takes no other address; one without takes
// nothing else.
void ts_wasi2_udp_outgoing_datagram_stream_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t list, int32_t n, int32_t ret) {
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_DGRAM_OUT);
  TsWasiSock *s = r->u.stream.sock;
  int64_t sent = 0;
  for (int32_t i = 0; i < n; i++) {
    const char *d = tsi_wasi_area(m, list + i * 44, 44);
    uint32_t ptr = tsi_wasi_get_u32(d);
    uint32_t len = tsi_wasi_get_u32(d + 4);
    int some = d[8] != 0;
    TsSockAddr sa;
    socklen_t alen = 0;
    if (some && tsi_wasi_addr_from_mem(d + 12, &sa, &alen) < 0) {
      if (sent > 0) break;
      fail_at(m, ret, 16, 8, TSI_WASI_NET_INVALID);
      return;
    }
    const char *bytes = tsi_wasi_area(m, (int32_t)ptr, len);
    int64_t put = tsi_wasi_udp_send(s, bytes, len, some ? &sa : NULL, alen);
    if (put == 0) {
      if (sent > 0) break;
      fail_at(m, ret, 16, 8, TSI_WASI_NET_WOULD_BLOCK);
      return;
    }
    if (put < 0) {
      int e = (int)-put;
      if ((e == EINVAL || e == EDESTADDRREQ) && sent > 0) break;
      fail_at(m, ret, 16, 8, tsi_wasi_net_code(e));
      return;
    }
    sent++;
  }
  char *p = tsi_wasi_area(m, ret, 16);
  memset(p, 0, 16);
  tsi_wasi_put_u64(p + 8, (uint64_t)sent);
}

int32_t ts_wasi2_udp_outgoing_datagram_stream_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return tsi_wasi_pollable_fd(TSI_WASI_P_FD_OUT, tsi_wasi_handle(h, TSI_WASI_H_DGRAM_OUT)->u.stream.fd);
}

void ts_wasi2_udp_outgoing_datagram_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_stream_drop(h, TSI_WASI_H_DGRAM_OUT);
}

// ---------------------------------------------------------- name lookup

// The resolver runs here, on this thread, and the stream hands its answers
// out one at a time: a component's libc blocks on the stream's pollable
// between them, which is always ready.
void ts_wasi2_ip_name_lookup_resolve_addresses(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t net, int32_t name, int32_t len, int32_t ret) {
  (void)realloc_fn;
  tsi_wasi_handle(net, TSI_WASI_H_NETWORK);
  const char *text = tsi_wasi_area(m, name, len);
  struct addrinfo *res = NULL;
  int32_t e = tsi_wasi_resolve(text, (size_t)len, &res);
  if (e) {
    fail_at(m, ret, 8, 4, e);
    return;
  }
  int32_t h = tsi_wasi_handle_new(TSI_WASI_H_RESOLVE);
  tsi_wasi_handle_at(h)->u.resolve.res = res;
  tsi_wasi_handle_at(h)->u.resolve.cur = res;
  handle_result(m, ret, h);
}

// `result<option<ip-address>, error-code>`, twenty-two bytes: the option at
// two, the address at four.
void ts_wasi2_ip_name_lookup_resolve_next_address(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_RESOLVE);
  char *p = tsi_wasi_area(m, ret, 22);
  memset(p, 0, 22);
  struct addrinfo *cur = r->u.resolve.cur;
  while (cur && cur->ai_family != AF_INET && cur->ai_family != AF_INET6) cur = cur->ai_next;
  if (!cur) {
    r->u.resolve.cur = NULL;
    return;
  }
  r->u.resolve.cur = cur->ai_next;
  TsSockAddr sa;
  memset(&sa, 0, sizeof sa);
  memcpy(&sa, cur->ai_addr, cur->ai_addrlen > sizeof sa ? sizeof sa : cur->ai_addrlen);
  p[2] = 1;
  tsi_wasi_ip_write(p + 4, &sa);
}

int32_t ts_wasi2_ip_name_lookup_subscribe(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  tsi_wasi_handle(h, TSI_WASI_H_RESOLVE);
  int32_t p = tsi_wasi_handle_new(TSI_WASI_H_POLLABLE);
  tsi_wasi_handle_at(p)->u.poll.what = TSI_WASI_P_READY;
  return p;
}

void ts_wasi2_ip_name_lookup_resolve_address_stream_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  TsWasiHandle *r = tsi_wasi_handle(h, TSI_WASI_H_RESOLVE);
  if (r->u.resolve.res) freeaddrinfo(r->u.resolve.res);
  tsi_wasi_handle_free(h);
}
