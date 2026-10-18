// The WASI host: one sandbox, one descriptor table, one table of handles,
// and the operations on files, sockets, clocks and streams that preview 1,
// 2 and 3 each reach through an adapter of their own. `wasi_host.h` has the
// design; `wasi1.c`, `wasi2.c` and `wasi3.c` are the adapters.
#include "wasi_host.h"

#include "collections.h"
#include "fds.h"
#include "net.h"
#include "text.h"

#include <errno.h>
#include <fcntl.h>
#include <limits.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <unistd.h>

// ------------------------------------------------------------ guest memory

char *tsi_wasi_guest(TsWasmMemory *m, int64_t off, int64_t len) {
  if (!m || !m->buf) return NULL;
  int64_t have = ts_buffer_byte_length(m->buf);
  if (off < 0 || len < 0 || off > have || len > have - off) return NULL;
  return m->buf->data + off;
}

char *tsi_wasi_area(TsWasmMemory *m, int32_t ptr, int64_t n) {
  char *p = tsi_wasi_guest(m, ptr, n);
  if (!p) {
    char msg[128];
    snprintf(msg, sizeof msg, "a WASI call reaching past the module's memory: %lld bytes at %u", (long long)n, (unsigned)ptr);
    ts_wasm_trap(msg);
  }
  return p;
}

static _Thread_local int32_t context[2];

int32_t *tsi_wasi_context(void) {
  return context;
}

int32_t tsi_wasi_galloc(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t align, int64_t size) {
  (void)m;
  if (!realloc_fn) ts_wasm_trap("a host result with nowhere in the guest to put it");
  if (size < 0 || size > INT32_MAX) ts_wasm_trap("a host result too large for the guest's memory");
  int32_t saved[2] = { context[0], context[1] };
  context[0] = 0;
  context[1] = 0;
  int32_t r = realloc_fn(0, 0, align, (int32_t)size);
  context[0] = saved[0];
  context[1] = saved[1];
  return r;
}

void tsi_wasi_put_bytes(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t at, const char *s, int64_t n) {
  int32_t p = tsi_wasi_galloc(m, realloc_fn, 1, n);
  if (n) memcpy(tsi_wasi_area(m, p, n), s, (size_t)n);
  char *dst = tsi_wasi_area(m, at, 8);
  tsi_wasi_put_u32(dst, (uint32_t)p);
  tsi_wasi_put_u32(dst + 4, (uint32_t)n);
}

void tsi_wasi_put_str(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t at, const char *s) {
  tsi_wasi_put_bytes(m, realloc_fn, at, s, (int64_t)strlen(s));
}

void tsi_wasi_instant_write(char *p, const struct timespec *ts) {
  tsi_wasi_put_u64(p, (uint64_t)ts->tv_sec);
  tsi_wasi_put_u32(p + 8, (uint32_t)ts->tv_nsec);
  memset(p + 12, 0, 4);
}

// ------------------------------------------------------------- descriptors

static TsWasiHost W;

void tsi_wasi_fd_reserve(int n) {
  if (n < W.nfds) return;
  int cap = W.nfds ? W.nfds : 8;
  while (cap <= n) cap *= 2;
  TsWasiDesc *next = realloc(W.fds, (size_t)cap * sizeof(TsWasiDesc));
  if (!next) trap("out of memory growing the WASI descriptor table");
  memset(next + W.nfds, 0, (size_t)(cap - W.nfds) * sizeof(TsWasiDesc));
  W.fds = next;
  W.nfds = cap;
}

// The three standard descriptors are the host's, which is what makes a
// module's `println!` land on this program's stdout.
TsWasiHost *tsi_wasi_host(void) {
  if (W.configured) return &W;
  W.configured = 1;
  tsi_wasi_fd_reserve(3);
  for (int i = 0; i < 3; i++) {
    W.fds[i].used = 1;
    W.fds[i].host = i;
    W.fds[i].is_dir = 0;
  }
  return &W;
}

TsWasiDesc *tsi_wasi_fd(int32_t fd) {
  tsi_wasi_host();
  if (fd < 0 || fd >= W.nfds) return NULL;
  TsWasiDesc *f = &W.fds[fd];
  return f->used ? f : NULL;
}

int32_t tsi_wasi_fd_claim(void) {
  for (int i = 3; i < W.nfds; i++) {
    if (!W.fds[i].used) return i;
  }
  int i = W.nfds < 3 ? 3 : W.nfds;
  tsi_wasi_fd_reserve(i);
  return i;
}

char *tsi_wasi_strdup(const char *s) {
  size_t n = strlen(s) + 1;
  char *p = xalloc(n);
  memcpy(p, s, n);
  return p;
}

// The strings a `Record<string, string>` holds, in insertion order.
static void each_pair(TsMap *m, void (*fn)(const char *, const char *)) {
  if (!m) return;
  int64_t n = tsi_map_slots(m);
  for (int64_t i = 0; i < n; i++) {
    TsString *k = NULL;
    void *v = NULL;
    if (!tsi_map_at(m, i, &k, &v)) continue;
    // `tsi_map_at` hands the value itself rather than the slot holding it.
    TsString *val = (TsString *)v;
    fn(tsi_cstr(k), val ? tsi_cstr(val) : "");
  }
}

static void add_preopen(const char *guest_path, const char *real) {
  int host = open(real, O_RDONLY | O_DIRECTORY | O_CLOEXEC);
  int32_t fd = tsi_wasi_fd_claim();
  tsi_wasi_fd_reserve(fd);
  TsWasiDesc *f = &W.fds[fd];
  f->used = 1;
  f->host = host;
  f->is_preopen = 1;
  f->is_dir = 1;
  f->guest_name = tsi_wasi_strdup(guest_path);
  f->real_root = tsi_wasi_strdup(real);
}

static void add_env(const char *k, const char *v) {
  size_t n = strlen(k) + strlen(v) + 2;
  char *p = xalloc(n);
  snprintf(p, n, "%s=%s", k, v);
  W.envp = realloc(W.envp, (size_t)(W.envc + 1) * sizeof(char *));
  if (!W.envp) trap("out of memory building the WASI environment");
  W.envp[W.envc++] = p;
}

TsWasi *ts_wasi_new(TsArray *args, TsMap *env, TsMap *preopens, int32_t return_on_exit) {
  TsWasi *w = tsi_xalloc_uninit_k(sizeof(TsWasi), TS_K_OBJECT);
  w->rc = 1;
  w->kind = TS_OBJ_WASI;
  w->args = args;
  w->env = env;
  w->preopens = preopens;
  w->return_on_exit = return_on_exit;
  if (args) ts_array_dup(args);
  if (env) ts_map_dup(env);
  if (preopens) ts_map_dup(preopens);
  return w;
}

void ts_wasi_dup(TsWasi *w) {
  if (!w || w->rc == TS_RC_PERSISTENT) return;
  w->rc++;
}

void ts_wasi_drop(TsWasi *w) {
  if (!w || w->rc == TS_RC_PERSISTENT) return;
  if (--w->rc > 0) return;
  if (w->args) ts_array_drop(w->args);
  if (w->env) ts_map_drop(w->env);
  if (w->preopens) ts_map_drop(w->preopens);
  tsi_stat_release(sizeof(TsWasi));
#ifdef TS_RC_CHECK
  memset(w, TS_POISON, sizeof(TsWasi));
#endif
  free(w);
}

void ts_wasi_install(TsWasi *w) {
  tsi_wasi_host();
  W.return_on_exit = w->return_on_exit;
  if (w->args) {
    for (int64_t i = 0; i < w->args->len; i++) {
      TsString *s = ts_load_ptr(w->args->data + i * w->args->elem_size);
      W.argv = realloc(W.argv, (size_t)(W.argc + 1) * sizeof(char *));
      if (!W.argv) trap("out of memory building the WASI arguments");
      W.argv[W.argc++] = tsi_wasi_strdup(s ? tsi_cstr(s) : "");
    }
  }
  each_pair(w->env, add_env);
  each_pair(w->preopens, add_preopen);
}

TS_ELEM_OPS(ts_elem_wasi, TsWasi, ts_wasi_dup, ts_wasi_drop);

// ----------------------------------------------------------- the path guard

int tsi_wasi_sandbox(TsWasiDesc *dir, const char *path, size_t len, char *out, size_t cap) {
  if (!dir || !dir->is_dir || dir->host < 0) return EBADF;
  if (len == 0) return ENOENT;
  if (path[0] == '/') return TSI_WASI_ESCAPES;
  if (len + 1 > cap) return ENAMETOOLONG;

  size_t o = 0;
  int depth = 0;
  size_t i = 0;
  while (i < len) {
    size_t j = i;
    while (j < len && path[j] != '/') j++;
    size_t seg = j - i;
    if (seg == 0 || (seg == 1 && path[i] == '.')) {
      i = j + 1;
      continue;
    }
    if (seg == 2 && path[i] == '.' && path[i + 1] == '.') {
      if (depth == 0) return TSI_WASI_ESCAPES;
      depth--;
      while (o > 0 && out[o - 1] != '/') o--;
      if (o > 0) o--;
      out[o] = '\0';
      i = j + 1;
      continue;
    }
    if (o > 0) out[o++] = '/';
    memcpy(out + o, path + i, seg);
    o += seg;
    depth++;
    i = j + 1;
  }
  if (o == 0) {
    out[0] = '.';
    o = 1;
  }
  out[o] = '\0';
  return 0;
}

int tsi_wasi_desc_path(TsWasmMemory *m, TsWasiDesc *dir, int32_t ptr, int32_t len, char *out, size_t cap) {
  const char *p = tsi_wasi_area(m, ptr, len);
  return tsi_wasi_sandbox(dir, p, (size_t)len, out, cap);
}

int tsi_wasi_fs_type(mode_t mode) {
  if (S_ISBLK(mode)) return 1;
  if (S_ISCHR(mode)) return 2;
  if (S_ISDIR(mode)) return 3;
  if (S_ISFIFO(mode)) return 4;
  if (S_ISLNK(mode)) return 5;
  if (S_ISREG(mode)) return 6;
  if (S_ISSOCK(mode)) return 7;
  return 0;
}

int tsi_wasi_open_flags(const TsWasiOpen *o) {
  int flags = O_CLOEXEC;
  if (o->create) flags |= O_CREAT;
  if (o->directory) flags |= O_DIRECTORY;
  if (o->exclusive) flags |= O_EXCL;
  if (o->truncate) flags |= O_TRUNC;
  if (!o->follow) flags |= O_NOFOLLOW;
  if (o->append) flags |= O_APPEND;
  if (o->nonblock) flags |= O_NONBLOCK;
#ifdef O_DSYNC
  if (o->dsync) flags |= O_DSYNC;
#endif
#ifdef O_SYNC
  if (o->sync) flags |= O_SYNC;
#endif
  if (o->read && o->write) flags |= O_RDWR;
  else if (o->write) flags |= O_WRONLY;
  else flags |= O_RDONLY;
  // A directory is opened to read, whatever access was asked for.
  if (o->directory) flags = (flags & ~(O_RDWR | O_WRONLY)) | O_RDONLY;
  return flags;
}

void tsi_wasi_new_timestamp(struct timespec *ts, int32_t tag, int64_t secs, int32_t nanos) {
  switch (tag) {
    case 1:
      ts->tv_sec = 0;
      ts->tv_nsec = UTIME_NOW;
      break;
    case 2:
      ts->tv_sec = (time_t)secs;
      ts->tv_nsec = nanos;
      break;
    default:
      ts->tv_sec = 0;
      ts->tv_nsec = UTIME_OMIT;
      break;
  }
}

// ----------------------------------------------------------- clocks, random

int64_t tsi_wasi_now(clockid_t c) {
  struct timespec ts;
  clock_gettime(c, &ts);
  return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

int64_t tsi_wasi_resolution(clockid_t c) {
  struct timespec ts;
  clock_getres(c, &ts);
  return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

int64_t tsi_wasi_random_u64(void) {
  uint64_t v;
  tsi_random_bytes(&v, sizeof v);
  return (int64_t)v;
}

// ------------------------------------------------------------ the handles

static struct {
  TsWasiHandle *r;
  int32_t n;
} H;

int32_t tsi_wasi_handle_new(int kind) {
  for (int32_t i = 1; i < H.n; i++) {
    if (H.r[i].kind == TSI_WASI_H_FREE) {
      memset(&H.r[i], 0, sizeof(TsWasiHandle));
      H.r[i].kind = kind;
      return i;
    }
  }
  int32_t cap = H.n ? H.n * 2 : 16;
  TsWasiHandle *next = realloc(H.r, (size_t)cap * sizeof(TsWasiHandle));
  if (!next) trap("out of memory growing the WASI handle table");
  memset(next + H.n, 0, (size_t)(cap - H.n) * sizeof(TsWasiHandle));
  H.r = next;
  int32_t at = H.n ? H.n : 1;
  H.n = cap;
  H.r[at].kind = kind;
  return at;
}

TsWasiHandle *tsi_wasi_handle(int32_t h, int kind) {
  if (h <= 0 || h >= H.n || H.r[h].kind != kind) {
    ts_wasm_trap("a WASI handle nothing owns");
  }
  return &H.r[h];
}

TsWasiHandle *tsi_wasi_handle_at(int32_t h) {
  if (h <= 0 || h >= H.n || H.r[h].kind == TSI_WASI_H_FREE) {
    ts_wasm_trap("a WASI handle nothing owns");
  }
  return &H.r[h];
}

int tsi_wasi_handle_kind(int32_t h) {
  if (h <= 0 || h >= H.n) return TSI_WASI_H_FREE;
  return H.r[h].kind;
}

void tsi_wasi_handle_free(int32_t h) {
  if (h > 0 && h < H.n) memset(&H.r[h], 0, sizeof(TsWasiHandle));
}

int32_t tsi_wasi_desc_new(int host, int is_dir) {
  int32_t h = tsi_wasi_handle_new(TSI_WASI_H_DESC);
  TsWasiDesc *f = &H.r[h].u.desc;
  f->used = 1;
  f->host = host;
  f->is_dir = is_dir;
  return h;
}

int tsi_wasi_fadvise(int host, int64_t offset, int64_t len, int32_t advice) {
#if defined(__APPLE__)
  // Darwin has no `posix_fadvise`. The advice is a hint the specification
  // lets a host ignore, so what is kept is the half a guest can observe:
  // Linux's ESPIPE for a pipe or socket, and EBADF from the descriptor.
  struct stat st;
  if (fstat(host, &st) != 0) return errno;
  if (S_ISFIFO(st.st_mode) || S_ISSOCK(st.st_mode)) return ESPIPE;
  if (advice == 3 && len > 0 && len <= INT_MAX) {
    struct radvisory ra = {.ra_offset = (off_t)offset, .ra_count = (int)len};
    (void)fcntl(host, F_RDADVISE, &ra);
  }
  return 0;
#else
  int a;
  switch (advice) {
    case 1: a = POSIX_FADV_SEQUENTIAL; break;
    case 2: a = POSIX_FADV_RANDOM; break;
    case 3: a = POSIX_FADV_WILLNEED; break;
    case 4: a = POSIX_FADV_DONTNEED; break;
    case 5: a = POSIX_FADV_NOREUSE; break;
    default: a = POSIX_FADV_NORMAL; break;
  }
  return posix_fadvise(host, (off_t)offset, (off_t)len, a);
#endif
}

// ---------------------------------------------------------------- errors

int32_t tsi_wasi_fs_code(int e) {
  switch (e) {
    case EACCES: return 0;
    case EAGAIN: return 1;
    case EALREADY: return 2;
    case EBADF: return 3;
    case EBUSY: return 4;
    case EDEADLK: return 5;
    case EDQUOT: return 6;
    case EEXIST: return 7;
    case EFBIG: return 8;
    case EILSEQ: return 9;
    case EINPROGRESS: return 10;
    case EINTR: return 11;
    case EINVAL: return 12;
    case EIO: return 13;
    case EISDIR: return 14;
    case ELOOP: return 15;
    case EMLINK: return 16;
    case EMSGSIZE: return 17;
    case ENAMETOOLONG: return 18;
    case ENODEV: return 19;
    case ENOENT: return 20;
    case ENOLCK: return 21;
    case ENOMEM: return 22;
    case ENOSPC: return 23;
    case ENOTDIR: return 24;
    case ENOTEMPTY: return 25;
    case ENOTRECOVERABLE: return 26;
    case ENOTSUP: return 27;
    case ENOTTY: return 28;
    case ENXIO: return 29;
    case EOVERFLOW: return 30;
    case EPERM: case TSI_WASI_ESCAPES: return 31;
    case EPIPE: return 32;
    case EROFS: return 33;
    case ESPIPE: return 34;
    case ETXTBSY: return 35;
    case EXDEV: return 36;
    default: return 13;
  }
}

int32_t tsi_wasi_net_code(int e) {
  switch (e) {
    case EPERM: case EACCES: return 1;
    case EOPNOTSUPP: case ENOPROTOOPT: case EPFNOSUPPORT: case EPROTONOSUPPORT:
    case EPROTOTYPE: case ESOCKTNOSUPPORT: case EAFNOSUPPORT: return 2;
    case EINVAL: return 3;
    case ENOMEM: case ENOBUFS: return 4;
    case ETIMEDOUT: return 5;
    case EALREADY: return 6;
    case EAGAIN: case EINTR: return 8;
    case EISCONN: case ENOTCONN: case EDESTADDRREQ: return 9;
    case ENFILE: case EMFILE: return 10;
    case EADDRNOTAVAIL: return 11;
    case EADDRINUSE: return 12;
    case EHOSTUNREACH: case EHOSTDOWN: case ENETDOWN: case ENETUNREACH: return 13;
    case ECONNREFUSED: return 14;
    case ECONNRESET: return 15;
    case ECONNABORTED: case EPIPE: return 16;
    case EMSGSIZE: return 17;
    default: return 0;
  }
}

// --------------------------------------------------------------- streams

int32_t tsi_wasi_stream_new(int kind, int fd, int owns, int positional, int64_t pos, int append, TsWasiSock *sock) {
  int32_t h = tsi_wasi_handle_new(kind);
  TsWasiStream *s = &H.r[h].u.stream;
  s->fd = fd;
  s->owns = owns;
  s->positional = positional;
  s->pos = pos;
  s->append = append;
  s->sock = sock;
  if (sock) tsi_wasi_sock_ref(sock);
  return h;
}

void tsi_wasi_stream_drop(int32_t h, int kind) {
  TsWasiHandle *r = tsi_wasi_handle(h, kind);
  TsWasiStream *s = &r->u.stream;
  if (s->owns && s->fd >= 0) close(s->fd);
  if (s->sock) tsi_wasi_sock_unref(s->sock);
  tsi_wasi_handle_free(h);
}

int tsi_wasi_fd_ready(int fd, short events, int ms) {
  struct pollfd p = { fd, events, 0 };
  int got;
  while ((got = poll(&p, 1, ms)) < 0 && errno == EINTR) {}
  return got > 0;
}

int64_t tsi_wasi_stream_read(TsWasiStream *s, char *buf, int64_t n, int block, int *err) {
  if (n > TSI_WASI_STREAM_CHUNK) n = TSI_WASI_STREAM_CHUNK;
  if (n == 0) return 0;
  ssize_t got;
  if (s->positional) {
    do { got = pread(s->fd, buf, (size_t)n, (off_t)s->pos); } while (got < 0 && errno == EINTR);
  } else {
    if (!tsi_wasi_fd_ready(s->fd, POLLIN, block ? -1 : 0)) return 0;
    do { got = read(s->fd, buf, (size_t)n); } while (got < 0 && errno == EINTR);
    if (got < 0 && errno == EAGAIN) return 0;
  }
  if (got < 0) {
    *err = errno;
    return -2;
  }
  if (got == 0) return -1;
  if (s->positional) s->pos += got;
  return got;
}

int64_t tsi_wasi_stream_write_some(TsWasiStream *s, const char *p, int64_t n) {
  if (n == 0) return 0;
  ssize_t put;
  if (s->positional) {
    do { put = pwrite(s->fd, p, (size_t)n, (off_t)s->pos); } while (put < 0 && errno == EINTR);
  } else if (s->append) {
    if (lseek(s->fd, 0, SEEK_END) < 0 && errno != ESPIPE) return -errno;
    do { put = write(s->fd, p, (size_t)n); } while (put < 0 && errno == EINTR);
  } else if (s->sock) {
    do { put = send(s->fd, p, (size_t)n, TS_SEND_FLAGS); } while (put < 0 && errno == EINTR);
  } else {
    do { put = write(s->fd, p, (size_t)n); } while (put < 0 && errno == EINTR);
  }
  if (put < 0) return errno == EAGAIN ? 0 : -errno;
  if (s->positional) s->pos += put;
  return put;
}

int tsi_wasi_stream_write(TsWasiStream *s, const char *p, int64_t n) {
  while (n > 0) {
    int64_t put = tsi_wasi_stream_write_some(s, p, n);
    if (put < 0) return (int)-put;
    if (put == 0) {
      tsi_wasi_fd_ready(s->fd, POLLOUT, -1);
      continue;
    }
    p += put;
    n -= put;
  }
  return 0;
}

char *tsi_wasi_scratch(void) {
  static char *buf;
  if (!buf) {
    buf = malloc(TSI_WASI_STREAM_CHUNK);
    if (!buf) trap("out of memory reading a stream");
  }
  return buf;
}

// ------------------------------------------------------------- pollables

int32_t tsi_wasi_pollable_fd(int what, int fd) {
  int32_t h = tsi_wasi_handle_new(TSI_WASI_H_POLLABLE);
  H.r[h].u.poll.what = what;
  H.r[h].u.poll.fd = fd;
  return h;
}

int32_t tsi_wasi_pollable_clock(int64_t deadline) {
  int32_t h = tsi_wasi_handle_new(TSI_WASI_H_POLLABLE);
  H.r[h].u.poll.what = TSI_WASI_P_CLOCK;
  H.r[h].u.poll.deadline = deadline;
  return h;
}

int32_t tsi_wasi_pollable_ready(void) {
  int32_t h = tsi_wasi_handle_new(TSI_WASI_H_POLLABLE);
  H.r[h].u.poll.what = TSI_WASI_P_READY;
  return h;
}

int32_t tsi_wasi_pollable_sock(TsWasiSock *s) {
  int32_t h = tsi_wasi_handle_new(TSI_WASI_H_POLLABLE);
  H.r[h].u.poll.what = TSI_WASI_P_SOCK;
  H.r[h].u.poll.sock = s;
  tsi_wasi_sock_ref(s);
  return h;
}

// Whether a pollable is ready now, and what to wait on where it is not.
static int pollable_probe(TsWasiPollable *pl, struct pollfd *pfd, int64_t *wait_ns) {
  switch (pl->what) {
    case TSI_WASI_P_READY: return 1;
    case TSI_WASI_P_CLOCK: {
      int64_t now = tsi_wasi_now(CLOCK_MONOTONIC);
      if (now >= pl->deadline) return 1;
      int64_t left = pl->deadline - now;
      if (*wait_ns < 0 || left < *wait_ns) *wait_ns = left;
      return 0;
    }
    case TSI_WASI_P_FD_IN:
    case TSI_WASI_P_FD_OUT:
      pfd->fd = pl->fd;
      pfd->events = pl->what == TSI_WASI_P_FD_IN ? POLLIN : POLLOUT;
      return -1;
    case TSI_WASI_P_SOCK: {
      // A socket's readiness is its state: a connecting one waits to
      // write and a listening one to read, and every other is ready.
      TsWasiSock *s = pl->sock;
      if (s->state == TSI_WASI_S_CONNECTING) {
        pfd->fd = s->fd;
        pfd->events = POLLOUT;
        return -1;
      }
      if (s->state == TSI_WASI_S_LISTENING) {
        pfd->fd = s->fd;
        pfd->events = POLLIN;
        return -1;
      }
      return 1;
    }
    default: return 1;
  }
}

int32_t tsi_wasi_poll_many(const int32_t *handles, int32_t n, int32_t *ready, int block) {
  struct pollfd *pfds = malloc((size_t)n * sizeof *pfds);
  int *slot = malloc((size_t)n * sizeof *slot);
  if (!pfds || !slot) trap("out of memory polling");
  int32_t count;
  for (;;) {
    count = 0;
    int npfd = 0;
    int64_t wait_ns = -1;
    for (int32_t i = 0; i < n; i++) {
      TsWasiHandle *r = tsi_wasi_handle(handles[i], TSI_WASI_H_POLLABLE);
      pfds[npfd].fd = -1;
      pfds[npfd].events = 0;
      pfds[npfd].revents = 0;
      int now = pollable_probe(&r->u.poll, &pfds[npfd], &wait_ns);
      if (now == 1) {
        ready[count++] = i;
      } else if (now == -1) {
        slot[npfd++] = i;
      }
    }
    int ms;
    if (count > 0 || !block) {
      ms = 0;
    } else if (wait_ns < 0) {
      ms = -1;
    } else {
      // Rounded up, because a whole-millisecond wait truncated to zero
      // spins.
      int64_t up = (wait_ns + 999999) / 1000000;
      ms = up > 2147483647 ? 2147483647 : (int)up;
    }
    if (npfd) {
      int got;
      while ((got = poll(pfds, (nfds_t)npfd, ms)) < 0 && errno == EINTR) {}
      if (got > 0) {
        for (int k = 0; k < npfd; k++) {
          if (pfds[k].revents) ready[count++] = slot[k];
        }
      }
    } else if (ms > 0) {
      struct timespec ts = { (time_t)(ms / 1000), (long)(ms % 1000) * 1000000 };
      while (nanosleep(&ts, &ts) != 0 && errno == EINTR) {}
    }
    // A clock that came due while the descriptors were being waited on.
    if (npfd || ms > 0) {
      for (int32_t i = 0; i < n; i++) {
        TsWasiHandle *r = tsi_wasi_handle(handles[i], TSI_WASI_H_POLLABLE);
        if (r->u.poll.what != TSI_WASI_P_CLOCK) continue;
        int already = 0;
        for (int32_t k = 0; k < count; k++) already |= ready[k] == i;
        if (!already && tsi_wasi_now(CLOCK_MONOTONIC) >= r->u.poll.deadline) ready[count++] = i;
      }
    }
    if (count > 0 || !block) break;
  }
  free(pfds);
  free(slot);
  return count;
}

// --------------------------------------------------------------- sockets

TsWasiSock *tsi_wasi_sock_new(int fd, int family) {
  TsWasiSock *s = calloc(1, sizeof(TsWasiSock));
  if (!s) trap("out of memory opening a socket");
  s->refs = 1;
  s->fd = fd;
  s->family = family;
  s->state = TSI_WASI_S_NEW;
  s->backlog = 128;
  return s;
}

void tsi_wasi_sock_ref(TsWasiSock *s) { s->refs++; }

void tsi_wasi_sock_unref(TsWasiSock *s) {
  if (!s || --s->refs > 0) return;
  if (s->fd >= 0) close(s->fd);
  free(s);
}

int tsi_wasi_addr_from_flat(const int32_t *a, TsSockAddr *out, socklen_t *len) {
  memset(out, 0, sizeof *out);
  if (a[0] == 0) {
    out->in.sin_family = AF_INET;
    out->in.sin_port = htons((uint16_t)a[1]);
    uint8_t *b = (uint8_t *)&out->in.sin_addr;
    for (int i = 0; i < 4; i++) b[i] = (uint8_t)a[2 + i];
    *len = sizeof out->in;
    return AF_INET;
  }
  if (a[0] == 1) {
    out->in6.sin6_family = AF_INET6;
    out->in6.sin6_port = htons((uint16_t)a[1]);
    out->in6.sin6_flowinfo = htonl((uint32_t)a[2]);
    uint8_t *b = out->in6.sin6_addr.s6_addr;
    for (int i = 0; i < 8; i++) {
      uint16_t h = (uint16_t)a[3 + i];
      b[2 * i] = (uint8_t)(h >> 8);
      b[2 * i + 1] = (uint8_t)(h & 0xff);
    }
    out->in6.sin6_scope_id = (uint32_t)a[11];
    *len = sizeof out->in6;
    return AF_INET6;
  }
  return -1;
}

int tsi_wasi_addr_from_mem(const char *d, TsSockAddr *out, socklen_t *len) {
  int32_t a[12];
  memset(a, 0, sizeof a);
  a[0] = d[0];
  a[1] = (int32_t)(d[4] & 0xff) | ((int32_t)(d[5] & 0xff) << 8);
  if (a[0] == 0) {
    for (int k = 0; k < 4; k++) a[2 + k] = d[6 + k] & 0xff;
  } else {
    a[2] = (int32_t)tsi_wasi_get_u32(d + 8);
    for (int k = 0; k < 8; k++) a[3 + k] = (int32_t)(d[12 + 2 * k] & 0xff) | ((int32_t)(d[13 + 2 * k] & 0xff) << 8);
    a[11] = (int32_t)tsi_wasi_get_u32(d + 28);
  }
  return tsi_wasi_addr_from_flat(a, out, len);
}

void tsi_wasi_addr_write(char *p, const TsSockAddr *sa) {
  memset(p, 0, 32);
  if (sa->sa.sa_family == AF_INET) {
    p[0] = 0;
    tsi_wasi_put_u16(p + 4, ntohs(sa->in.sin_port));
    memcpy(p + 6, &sa->in.sin_addr, 4);
  } else {
    p[0] = 1;
    tsi_wasi_put_u16(p + 4, ntohs(sa->in6.sin6_port));
    tsi_wasi_put_u32(p + 8, ntohl(sa->in6.sin6_flowinfo));
    const uint8_t *b = sa->in6.sin6_addr.s6_addr;
    for (int i = 0; i < 8; i++) tsi_wasi_put_u16(p + 12 + 2 * i, (uint16_t)((b[2 * i] << 8) | b[2 * i + 1]));
    tsi_wasi_put_u32(p + 28, sa->in6.sin6_scope_id);
  }
}

void tsi_wasi_ip_write(char *p, const TsSockAddr *sa) {
  memset(p, 0, 18);
  if (sa->sa.sa_family == AF_INET) {
    p[0] = 0;
    memcpy(p + 2, &sa->in.sin_addr, 4);
  } else {
    p[0] = 1;
    const uint8_t *b = sa->in6.sin6_addr.s6_addr;
    for (int i = 0; i < 8; i++) tsi_wasi_put_u16(p + 2 + 2 * i, (uint16_t)((b[2 * i] << 8) | b[2 * i + 1]));
  }
}

// A v6 socket is v6 only, as the interface says every one is.
int32_t tsi_wasi_socket_open(int32_t family, int type, int *fd_out) {
  if (family != 0 && family != 1) return TSI_WASI_NET_INVALID;
  int af = family == 1 ? AF_INET6 : AF_INET;
#if defined(SOCK_NONBLOCK) && defined(SOCK_CLOEXEC)
  int fd = socket(af, type | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
#else
  // Darwin's `socket` takes neither flag in the type.
  int fd = socket(af, type, 0);
  if (fd >= 0) {
    fcntl(fd, F_SETFD, FD_CLOEXEC);
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL, 0) | O_NONBLOCK);
  }
#endif
  if (fd < 0) return tsi_wasi_net_code(errno);
  if (af == AF_INET6) {
    int one = 1;
    setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &one, sizeof one);
  }
  *fd_out = fd;
  return 0;
}

int32_t tsi_wasi_sock_bind(TsWasiSock *s, const TsSockAddr *sa, socklen_t len) {
  if (s->state != TSI_WASI_S_NEW) return TSI_WASI_NET_INVALID_STATE;
  if (sa->sa.sa_family != s->family) return TSI_WASI_NET_INVALID;
  int one = 1;
  setsockopt(s->fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
  if (bind(s->fd, &sa->sa, len) != 0) {
    int e = errno;
    return tsi_wasi_net_code(e == EAFNOSUPPORT ? EINVAL : e);
  }
  s->op = TSI_WASI_OP_BIND;
  s->state = TSI_WASI_S_BOUND;
  return 0;
}

int32_t tsi_wasi_sock_connect(TsWasiSock *s, const TsSockAddr *sa, socklen_t len) {
  if (s->state != TSI_WASI_S_NEW && s->state != TSI_WASI_S_BOUND) return TSI_WASI_NET_INVALID_STATE;
  if (sa->sa.sa_family != s->family) return TSI_WASI_NET_INVALID;
  int rc;
  do { rc = connect(s->fd, &sa->sa, len); } while (rc < 0 && errno == EINTR);
  if (rc < 0 && errno != EINPROGRESS) return tsi_wasi_net_code(errno);
  s->state = TSI_WASI_S_CONNECTING;
  s->op = TSI_WASI_OP_CONNECT;
  return 0;
}

int32_t tsi_wasi_sock_connect_result(TsWasiSock *s) {
  int err = 0;
  socklen_t elen = sizeof err;
  getsockopt(s->fd, SOL_SOCKET, SO_ERROR, &err, &elen);
  s->op = TSI_WASI_OP_NONE;
  if (err) {
    s->state = TSI_WASI_S_FAILED;
    return tsi_wasi_net_code(err);
  }
  s->state = TSI_WASI_S_CONNECTED;
  return 0;
}

int32_t tsi_wasi_sock_listen(TsWasiSock *s) {
  if (s->state != TSI_WASI_S_BOUND && s->state != TSI_WASI_S_NEW) return TSI_WASI_NET_INVALID_STATE;
  if (listen(s->fd, s->backlog) != 0) return tsi_wasi_net_code(errno);
  s->state = TSI_WASI_S_LISTENING;
  s->op = TSI_WASI_OP_LISTEN;
  return 0;
}

int32_t tsi_wasi_sock_accept(TsWasiSock *s, TsWasiSock **out) {
  if (s->state != TSI_WASI_S_LISTENING) return TSI_WASI_NET_INVALID_STATE;
  int fd;
  do { fd = accept(s->fd, NULL, NULL); } while (fd < 0 && errno == EINTR);
  if (fd < 0) {
    int e = errno;
    if (e == EAGAIN) return TSI_WASI_NET_WOULD_BLOCK;
    // Linux hands a connection's own early failure to `accept`; every
    // other system reports it as an aborted connection.
    switch (e) {
      case ECONNRESET: case ENETRESET: case EHOSTUNREACH: case EHOSTDOWN: case ENETDOWN:
      case ENETUNREACH: case EPROTO: case ENOPROTOOPT: case EOPNOTSUPP:
        e = ECONNABORTED;
        break;
      default: break;
    }
    return tsi_wasi_net_code(e);
  }
  fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
  fcntl(fd, F_SETFD, FD_CLOEXEC);
  TsWasiSock *c = tsi_wasi_sock_new(fd, s->family);
  c->state = TSI_WASI_S_CONNECTED;
  *out = c;
  return 0;
}

int32_t tsi_wasi_sock_address(TsWasiSock *s, int peer, TsSockAddr *out) {
  socklen_t len = sizeof *out;
  memset(out, 0, sizeof *out);
  int rc = peer ? getpeername(s->fd, &out->sa, &len) : getsockname(s->fd, &out->sa, &len);
  if (rc != 0) return tsi_wasi_net_code(errno);
  return 0;
}

int32_t tsi_wasi_sock_shutdown(TsWasiSock *s, int how) {
  if (s->state != TSI_WASI_S_CONNECTED) return TSI_WASI_NET_INVALID_STATE;
  int sh = how == 0 ? SHUT_RD : how == 1 ? SHUT_WR : SHUT_RDWR;
  if (shutdown(s->fd, sh) != 0 && errno != ENOTCONN) return tsi_wasi_net_code(errno);
  return 0;
}

int32_t tsi_wasi_sockopt_get(TsWasiSock *s, int level, int name, int *v) {
  socklen_t len = sizeof *v;
  *v = 0;
  if (getsockopt(s->fd, level, name, v, &len) != 0) return tsi_wasi_net_code(errno);
  return 0;
}

int32_t tsi_wasi_sockopt_set(TsWasiSock *s, int level, int name, int64_t v) {
  int val = v > INT32_MAX ? INT32_MAX : (int)v;
  if (setsockopt(s->fd, level, name, &val, sizeof val) != 0) return tsi_wasi_net_code(errno);
  return 0;
}

int32_t tsi_wasi_sock_backlog(TsWasiSock *s, int64_t value) {
  if (value <= 0) return TSI_WASI_NET_INVALID;
  s->backlog = value > INT32_MAX ? INT32_MAX : (int)value;
  if (s->state == TSI_WASI_S_LISTENING && listen(s->fd, s->backlog) != 0) return tsi_wasi_net_code(errno);
  return 0;
}

int32_t tsi_wasi_sock_hop_limit(TsWasiSock *s, int *v) {
  if (s->family == AF_INET6) return tsi_wasi_sockopt_get(s, IPPROTO_IPV6, IPV6_UNICAST_HOPS, v);
  return tsi_wasi_sockopt_get(s, IPPROTO_IP, IP_TTL, v);
}

int32_t tsi_wasi_sock_set_hop_limit(TsWasiSock *s, int32_t value) {
  if (value <= 0 || value > 255) return TSI_WASI_NET_INVALID;
  if (s->family == AF_INET6) return tsi_wasi_sockopt_set(s, IPPROTO_IPV6, IPV6_UNICAST_HOPS, value);
  return tsi_wasi_sockopt_set(s, IPPROTO_IP, IP_TTL, value);
}

// Linux reports a buffer at twice what was asked, and the interface asks
// for what was asked.
#if defined(__linux__)
#define BUF_SCALE 2
#else
#define BUF_SCALE 1
#endif

int32_t tsi_wasi_sock_buffer(TsWasiSock *s, int name, int64_t *v) {
  int got = 0;
  int32_t e = tsi_wasi_sockopt_get(s, SOL_SOCKET, name, &got);
  if (e) return e;
  *v = got / BUF_SCALE;
  return 0;
}

int32_t tsi_wasi_sock_set_buffer(TsWasiSock *s, int name, int64_t value) {
  if (value <= 0) return TSI_WASI_NET_INVALID;
  return tsi_wasi_sockopt_set(s, SOL_SOCKET, name, value);
}

int32_t tsi_wasi_udp_associate(TsWasiSock *s, const TsSockAddr *sa, socklen_t len) {
  if (s->state != TSI_WASI_S_BOUND && s->state != TSI_WASI_S_CONNECTED) return TSI_WASI_NET_INVALID_STATE;
  if (sa) {
    if (sa->sa.sa_family != s->family) return TSI_WASI_NET_INVALID;
    int rc = connect(s->fd, &sa->sa, len);
    if (rc != 0 && errno == EINVAL) {
      // Linux does not move an association to a new route on its own;
      // dissolving the old one first is what does.
      struct sockaddr none;
      memset(&none, 0, sizeof none);
      none.sa_family = AF_UNSPEC;
      connect(s->fd, &none, sizeof none);
      rc = connect(s->fd, &sa->sa, len);
    }
    if (rc != 0 && errno != EINPROGRESS) return tsi_wasi_net_code(errno == EAFNOSUPPORT ? EINVAL : errno);
    s->has_remote = 1;
    s->state = TSI_WASI_S_CONNECTED;
  } else if (s->has_remote) {
    struct sockaddr none;
    memset(&none, 0, sizeof none);
    none.sa_family = AF_UNSPEC;
    connect(s->fd, &none, sizeof none);
    s->has_remote = 0;
    s->state = TSI_WASI_S_BOUND;
  }
  return 0;
}

int64_t tsi_wasi_udp_recv(TsWasiSock *s, char *buf, size_t cap, TsSockAddr *from) {
  socklen_t alen = sizeof *from;
  memset(from, 0, sizeof *from);
  ssize_t len;
  do { len = recvfrom(s->fd, buf, cap, 0, &from->sa, &alen); } while (len < 0 && errno == EINTR);
  if (len < 0) return errno == EAGAIN ? 0 : -errno;
  return len;
}

int64_t tsi_wasi_udp_send(TsWasiSock *s, const char *p, size_t n, const TsSockAddr *to, socklen_t len) {
  if (to && to->sa.sa_family != s->family) return -EINVAL;
  if (!to && !s->has_remote) return -EDESTADDRREQ;
  ssize_t put;
  do {
    put = to ? sendto(s->fd, p, n, TS_SEND_FLAGS, &to->sa, len) : send(s->fd, p, n, TS_SEND_FLAGS);
  } while (put < 0 && errno == EINTR);
  if (put < 0) return errno == EAGAIN ? 0 : -errno;
  return put;
}

int32_t tsi_wasi_resolve(const char *name, size_t len, struct addrinfo **out) {
  if (len == 0 || len > 253) return TSI_WASI_NET_INVALID;
  char host[256];
  memcpy(host, name, len);
  host[len] = 0;
  struct addrinfo hints;
  memset(&hints, 0, sizeof hints);
  hints.ai_family = AF_UNSPEC;
  hints.ai_socktype = SOCK_STREAM;
  int rc = getaddrinfo(host, NULL, &hints, out);
  if (rc == 0) return 0;
  switch (rc) {
    case EAI_NONAME: return TSI_WASI_NET_NAME_UNRESOLVABLE;
#ifdef EAI_NODATA
    case EAI_NODATA: return TSI_WASI_NET_NAME_UNRESOLVABLE;
#endif
    case EAI_AGAIN: return TSI_WASI_NET_TEMPORARY;
    default: return TSI_WASI_NET_PERMANENT;
  }
}
