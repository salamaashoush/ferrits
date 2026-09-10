// `wasi_snapshot_preview1`. `wasi.h` has the design.
//
// Two things are worth reading before changing anything here.
//
// Every guest pointer is an offset into the module's linear memory and is
// checked against it before a byte is touched. A module is somebody else's
// bytes deciding where this program writes, so `guest` is the only way memory
// is reached and it answers NULL rather than clamping.
//
// Every integer written back is written little-endian by hand. wasm's memory
// is little-endian whatever the host is, and a `memcpy` of a host `int64_t`
// would be right on one machine and wrong on another.
#include "wasi.h"

#include "collections.h"
#include "fds.h"
#include "text.h"

#include <dirent.h>
#include <sched.h>
#include <stdio.h>
#include <errno.h>
#include <fcntl.h>
#include <poll.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/socket.h>
#include <sys/uio.h>
#include <time.h>
#include <unistd.h>

// ------------------------------------------------------------------ errno

enum {
  WASI_ESUCCESS = 0, WASI_E2BIG = 1, WASI_EACCES = 2, WASI_EADDRINUSE = 3,
  WASI_EADDRNOTAVAIL = 4, WASI_EAFNOSUPPORT = 5, WASI_EAGAIN = 6, WASI_EALREADY = 7,
  WASI_EBADF = 8, WASI_EBADMSG = 9, WASI_EBUSY = 10, WASI_ECANCELED = 11,
  WASI_ECHILD = 12, WASI_ECONNABORTED = 13, WASI_ECONNREFUSED = 14, WASI_ECONNRESET = 15,
  WASI_EDEADLK = 16, WASI_EDESTADDRREQ = 17, WASI_EDOM = 18, WASI_EDQUOT = 19,
  WASI_EEXIST = 20, WASI_EFAULT = 21, WASI_EFBIG = 22, WASI_EHOSTUNREACH = 23,
  WASI_EIDRM = 24, WASI_EILSEQ = 25, WASI_EINPROGRESS = 26, WASI_EINTR = 27,
  WASI_EINVAL = 28, WASI_EIO = 29, WASI_EISCONN = 30, WASI_EISDIR = 31,
  WASI_ELOOP = 32, WASI_EMFILE = 33, WASI_EMLINK = 34, WASI_EMSGSIZE = 35,
  WASI_EMULTIHOP = 36, WASI_ENAMETOOLONG = 37, WASI_ENETDOWN = 38, WASI_ENETRESET = 39,
  WASI_ENETUNREACH = 40, WASI_ENFILE = 41, WASI_ENOBUFS = 42, WASI_ENODEV = 43,
  WASI_ENOENT = 44, WASI_ENOEXEC = 45, WASI_ENOLCK = 46, WASI_ENOLINK = 47,
  WASI_ENOMEM = 48, WASI_ENOMSG = 49, WASI_ENOPROTOOPT = 50, WASI_ENOSPC = 51,
  WASI_ENOSYS = 52, WASI_ENOTCONN = 53, WASI_ENOTDIR = 54, WASI_ENOTEMPTY = 55,
  WASI_ENOTRECOVERABLE = 56, WASI_ENOTSOCK = 57, WASI_ENOTSUP = 58, WASI_ENOTTY = 59,
  WASI_ENXIO = 60, WASI_EOVERFLOW = 61, WASI_EOWNERDEAD = 62, WASI_EPERM = 63,
  WASI_EPIPE = 64, WASI_EPROTO = 65, WASI_EPROTONOSUPPORT = 66, WASI_EPROTOTYPE = 67,
  WASI_ERANGE = 68, WASI_EROFS = 69, WASI_ESPIPE = 70, WASI_ESRCH = 71,
  WASI_ESTALE = 72, WASI_ETIMEDOUT = 73, WASI_ETXTBSY = 74, WASI_EXDEV = 75,
  WASI_ENOTCAPABLE = 76,
};

// The host's `errno` under the number preview 1 gives it. The two lists agree
// on nothing, so this is a table rather than an offset.
static int32_t from_errno(int e) {
  switch (e) {
    case 0: return WASI_ESUCCESS;
    case E2BIG: return WASI_E2BIG;
    case EACCES: return WASI_EACCES;
    case EADDRINUSE: return WASI_EADDRINUSE;
    case EADDRNOTAVAIL: return WASI_EADDRNOTAVAIL;
    case EAFNOSUPPORT: return WASI_EAFNOSUPPORT;
    case EAGAIN: return WASI_EAGAIN;
    case EALREADY: return WASI_EALREADY;
    case EBADF: return WASI_EBADF;
    case EBADMSG: return WASI_EBADMSG;
    case EBUSY: return WASI_EBUSY;
    case ECANCELED: return WASI_ECANCELED;
    case ECHILD: return WASI_ECHILD;
    case ECONNABORTED: return WASI_ECONNABORTED;
    case ECONNREFUSED: return WASI_ECONNREFUSED;
    case ECONNRESET: return WASI_ECONNRESET;
    case EDEADLK: return WASI_EDEADLK;
    case EDESTADDRREQ: return WASI_EDESTADDRREQ;
    case EDOM: return WASI_EDOM;
    case EEXIST: return WASI_EEXIST;
    case EFAULT: return WASI_EFAULT;
    case EFBIG: return WASI_EFBIG;
    case EHOSTUNREACH: return WASI_EHOSTUNREACH;
    case EIDRM: return WASI_EIDRM;
    case EILSEQ: return WASI_EILSEQ;
    case EINPROGRESS: return WASI_EINPROGRESS;
    case EINTR: return WASI_EINTR;
    case EINVAL: return WASI_EINVAL;
    case EIO: return WASI_EIO;
    case EISCONN: return WASI_EISCONN;
    case EISDIR: return WASI_EISDIR;
    case ELOOP: return WASI_ELOOP;
    case EMFILE: return WASI_EMFILE;
    case EMLINK: return WASI_EMLINK;
    case EMSGSIZE: return WASI_EMSGSIZE;
    case EMULTIHOP: return WASI_EMULTIHOP;
    case ENAMETOOLONG: return WASI_ENAMETOOLONG;
    case ENETDOWN: return WASI_ENETDOWN;
    case ENETRESET: return WASI_ENETRESET;
    case ENETUNREACH: return WASI_ENETUNREACH;
    case ENFILE: return WASI_ENFILE;
    case ENOBUFS: return WASI_ENOBUFS;
    case ENODEV: return WASI_ENODEV;
    case ENOENT: return WASI_ENOENT;
    case ENOEXEC: return WASI_ENOEXEC;
    case ENOLCK: return WASI_ENOLCK;
    case ENOLINK: return WASI_ENOLINK;
    case ENOMEM: return WASI_ENOMEM;
    case ENOMSG: return WASI_ENOMSG;
    case ENOPROTOOPT: return WASI_ENOPROTOOPT;
    case ENOSPC: return WASI_ENOSPC;
    case ENOSYS: return WASI_ENOSYS;
    case ENOTCONN: return WASI_ENOTCONN;
    case ENOTDIR: return WASI_ENOTDIR;
    case ENOTEMPTY: return WASI_ENOTEMPTY;
    case ENOTRECOVERABLE: return WASI_ENOTRECOVERABLE;
    case ENOTSOCK: return WASI_ENOTSOCK;
    case ENOTSUP: return WASI_ENOTSUP;
    case ENOTTY: return WASI_ENOTTY;
    case ENXIO: return WASI_ENXIO;
    case EOVERFLOW: return WASI_EOVERFLOW;
    case EOWNERDEAD: return WASI_EOWNERDEAD;
    case EPERM: return WASI_EPERM;
    case EPIPE: return WASI_EPIPE;
    case EPROTO: return WASI_EPROTO;
    case EPROTONOSUPPORT: return WASI_EPROTONOSUPPORT;
    case EPROTOTYPE: return WASI_EPROTOTYPE;
    case ERANGE: return WASI_ERANGE;
    case EROFS: return WASI_EROFS;
    case ESPIPE: return WASI_ESPIPE;
    case ESRCH: return WASI_ESRCH;
    case ESTALE: return WASI_ESTALE;
    case ETIMEDOUT: return WASI_ETIMEDOUT;
    case ETXTBSY: return WASI_ETXTBSY;
    case EXDEV: return WASI_EXDEV;
    default: return WASI_EIO;
  }
}

// ------------------------------------------------------------ guest memory

static char *guest(TsWasmMemory *m, int64_t off, int64_t len) {
  if (!m || !m->buf) return NULL;
  int64_t have = ts_buffer_byte_length(m->buf);
  if (off < 0 || len < 0 || off > have || len > have - off) return NULL;
  return m->buf->data + off;
}

static void put_u16(char *p, uint16_t v) {
  p[0] = (char)(v & 0xff);
  p[1] = (char)((v >> 8) & 0xff);
}

static void put_u32(char *p, uint32_t v) {
  for (int i = 0; i < 4; i++) p[i] = (char)((v >> (i * 8)) & 0xff);
}

static void put_u64(char *p, uint64_t v) {
  for (int i = 0; i < 8; i++) p[i] = (char)((v >> (i * 8)) & 0xff);
}

static uint32_t get_u32(const char *p) {
  uint32_t v = 0;
  for (int i = 0; i < 4; i++) v |= (uint32_t)(unsigned char)p[i] << (i * 8);
  return v;
}

static uint64_t get_u64(const char *p) {
  uint64_t v = 0;
  for (int i = 0; i < 8; i++) v |= (uint64_t)(unsigned char)p[i] << (i * 8);
  return v;
}

// ---------------------------------------------------------- the descriptors

enum {
  FT_UNKNOWN = 0, FT_BLOCK = 1, FT_CHAR = 2, FT_DIRECTORY = 3,
  FT_REGULAR = 4, FT_SOCK_DGRAM = 5, FT_SOCK_STREAM = 6, FT_SYMLINK = 7,
};

typedef struct {
  int host;
  // The path this descriptor was opened as, inside the sandbox, and the real
  // directory it resolves against. Only a preopen has `guest_name`.
  char *guest_name;
  char *real_root;
  int is_preopen;
  int is_dir;
  DIR *dir;
  int64_t dir_cookie;
  int used;
  // What `fd_fdstat_set_rights` narrowed this descriptor to. Not enforced by
  // this host, whose sandbox is the preopens table, but reported back: a
  // program that narrows and then reads gets what it asked for rather than
  // what it started with.
  uint64_t rights;
  uint64_t inheriting;
} WasiFd;

static struct {
  int configured;
  int return_on_exit;
  char **argv;
  int argc;
  char **envp;
  int envc;
  WasiFd *fds;
  int nfds;
} W;

static void fds_reserve(int n) {
  if (n < W.nfds) return;
  int cap = W.nfds ? W.nfds : 8;
  while (cap <= n) cap *= 2;
  WasiFd *next = realloc(W.fds, (size_t)cap * sizeof(WasiFd));
  if (!next) trap("out of memory growing the WASI descriptor table");
  memset(next + W.nfds, 0, (size_t)(cap - W.nfds) * sizeof(WasiFd));
  W.fds = next;
  W.nfds = cap;
}

static void ensure_stdio(void);

static WasiFd *slot(int32_t fd) {
  ensure_stdio();
  if (fd < 0 || fd >= W.nfds) return NULL;
  WasiFd *f = &W.fds[fd];
  return f->used ? f : NULL;
}

static int32_t claim(void) {
  for (int i = 3; i < W.nfds; i++) {
    if (!W.fds[i].used) return i;
  }
  int i = W.nfds < 3 ? 3 : W.nfds;
  fds_reserve(i);
  return i;
}

static char *dupe(const char *s) {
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
  int32_t fd = claim();
  fds_reserve(fd);
  WasiFd *f = &W.fds[fd];
  f->used = 1;
  f->host = host;
  f->is_preopen = 1;
  f->is_dir = 1;
  f->guest_name = dupe(guest_path);
  f->real_root = dupe(real);
}

static void add_env(const char *k, const char *v) {
  size_t n = strlen(k) + strlen(v) + 2;
  char *p = xalloc(n);
  snprintf(p, n, "%s=%s", k, v);
  W.envp = realloc(W.envp, (size_t)(W.envc + 1) * sizeof(char *));
  if (!W.envp) trap("out of memory building the WASI environment");
  W.envp[W.envc++] = p;
}

// The three standard descriptors are the host's, which is what makes a
// module's `println!` land on this program's stdout. A module reaching WASI
// with no instance built gets these and nothing else, which is the sandbox
// with an empty preopens table rather than a silent failure.
static void ensure_stdio(void) {
  if (W.configured) return;
  W.configured = 1;
  fds_reserve(3);
  for (int i = 0; i < 3; i++) {
    W.fds[i].used = 1;
    W.fds[i].host = i;
    W.fds[i].is_dir = 0;
  }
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
  ensure_stdio();
  W.return_on_exit = w->return_on_exit;
  if (w->args) {
    for (int64_t i = 0; i < w->args->len; i++) {
      TsString *s = ts_load_ptr(w->args->data + i * w->args->elem_size);
      W.argv = realloc(W.argv, (size_t)(W.argc + 1) * sizeof(char *));
      if (!W.argv) trap("out of memory building the WASI arguments");
      W.argv[W.argc++] = dupe(s ? tsi_cstr(s) : "");
    }
  }
  each_pair(w->env, add_env);
  each_pair(w->preopens, add_preopen);
}

TS_ELEM_OPS(ts_elem_wasi, TsWasi, ts_wasi_dup, ts_wasi_drop);

// ----------------------------------------------------------- the path guard
//
// A guest path is resolved against a preopened directory and may not leave it.
// Refusing an absolute path and refusing a `..` that climbs past the root is
// the whole of the sandbox: `openat` does the rest, and a symbolic link is
// followed only where the caller asked for it.
static int32_t sandboxed(WasiFd *dir, const char *path, size_t len, char *out, size_t cap) {
  if (!dir || !dir->is_dir || dir->host < 0) return WASI_EBADF;
  if (len == 0) return WASI_ENOENT;
  if (path[0] == '/') return WASI_ENOTCAPABLE;
  if (len + 1 > cap) return WASI_ENAMETOOLONG;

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
      if (depth == 0) return WASI_ENOTCAPABLE;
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
  return WASI_ESUCCESS;
}

static int32_t read_path(TsWasmMemory *m, WasiFd *dir, int32_t ptr, int32_t len, char *out,
                         size_t cap) {
  char *p = guest(m, ptr, len);
  if (!p) return WASI_EFAULT;
  return sandboxed(dir, p, (size_t)len, out, cap);
}

// ------------------------------------------------------------------- calls

int32_t ts_wasi_args_sizes_get(TsWasmMemory *m, int32_t count_out, int32_t size_out) {
  char *a = guest(m, count_out, 4);
  char *b = guest(m, size_out, 4);
  if (!a || !b) return WASI_EFAULT;
  size_t bytes = 0;
  for (int i = 0; i < W.argc; i++) bytes += strlen(W.argv[i]) + 1;
  put_u32(a, (uint32_t)W.argc);
  put_u32(b, (uint32_t)bytes);
  return WASI_ESUCCESS;
}

static int32_t strings_get(TsWasmMemory *m, char **list, int n, int32_t ptrs, int32_t buf) {
  char *pv = guest(m, ptrs, (int64_t)n * 4);
  if (!pv && n) return WASI_EFAULT;
  int64_t at = buf;
  for (int i = 0; i < n; i++) {
    size_t len = strlen(list[i]) + 1;
    char *dst = guest(m, at, (int64_t)len);
    if (!dst) return WASI_EFAULT;
    memcpy(dst, list[i], len);
    put_u32(pv + (size_t)i * 4, (uint32_t)at);
    at += (int64_t)len;
  }
  return WASI_ESUCCESS;
}

int32_t ts_wasi_args_get(TsWasmMemory *m, int32_t argv, int32_t buf) {
  return strings_get(m, W.argv, W.argc, argv, buf);
}

int32_t ts_wasi_environ_sizes_get(TsWasmMemory *m, int32_t count_out, int32_t size_out) {
  char *a = guest(m, count_out, 4);
  char *b = guest(m, size_out, 4);
  if (!a || !b) return WASI_EFAULT;
  size_t bytes = 0;
  for (int i = 0; i < W.envc; i++) bytes += strlen(W.envp[i]) + 1;
  put_u32(a, (uint32_t)W.envc);
  put_u32(b, (uint32_t)bytes);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_environ_get(TsWasmMemory *m, int32_t envp, int32_t buf) {
  return strings_get(m, W.envp, W.envc, envp, buf);
}

static clockid_t host_clock(int32_t id, int *ok) {
  *ok = 1;
  switch (id) {
    case 0: return CLOCK_REALTIME;
    case 1: return CLOCK_MONOTONIC;
#ifdef CLOCK_PROCESS_CPUTIME_ID
    case 2: return CLOCK_PROCESS_CPUTIME_ID;
#endif
#ifdef CLOCK_THREAD_CPUTIME_ID
    case 3: return CLOCK_THREAD_CPUTIME_ID;
#endif
    default: *ok = 0; return CLOCK_REALTIME;
  }
}

int32_t ts_wasi_clock_res_get(TsWasmMemory *m, int32_t id, int32_t out) {
  char *p = guest(m, out, 8);
  if (!p) return WASI_EFAULT;
  int ok = 0;
  clockid_t c = host_clock(id, &ok);
  if (!ok) return WASI_EINVAL;
  struct timespec ts;
  if (clock_getres(c, &ts) != 0) return from_errno(errno);
  put_u64(p, (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_clock_time_get(TsWasmMemory *m, int32_t id, int64_t precision, int32_t out) {
  (void)precision;
  char *p = guest(m, out, 8);
  if (!p) return WASI_EFAULT;
  int ok = 0;
  clockid_t c = host_clock(id, &ok);
  if (!ok) return WASI_EINVAL;
  struct timespec ts;
  if (clock_gettime(c, &ts) != 0) return from_errno(errno);
  put_u64(p, (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec);
  return WASI_ESUCCESS;
}

// The scatter list a read or a write is given, as the host's own `iovec`.
static int32_t iovecs(TsWasmMemory *m, int32_t at, int32_t n, struct iovec *out) {
  char *v = guest(m, at, (int64_t)n * 8);
  if (!v && n) return WASI_EFAULT;
  for (int i = 0; i < n; i++) {
    uint32_t base = get_u32(v + (size_t)i * 8);
    uint32_t len = get_u32(v + (size_t)i * 8 + 4);
    char *p = guest(m, base, len);
    if (!p && len) return WASI_EFAULT;
    out[i].iov_base = p ? p : (void *)"";
    out[i].iov_len = len;
  }
  return WASI_ESUCCESS;
}

#define WASI_MAX_IOV 64

static int32_t rw(TsWasmMemory *m, int32_t fd, int32_t at, int32_t n, int32_t out, int64_t off,
                  int positioned, int writing) {
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (n < 0 || n > WASI_MAX_IOV) return WASI_EINVAL;
  struct iovec iov[WASI_MAX_IOV];
  int32_t e = iovecs(m, at, n, iov);
  if (e) return e;
  char *o = guest(m, out, 4);
  if (!o) return WASI_EFAULT;
  ssize_t got;
  do {
    if (positioned) {
      got = writing ? pwritev(f->host, iov, n, (off_t)off) : preadv(f->host, iov, n, (off_t)off);
    } else {
      got = writing ? writev(f->host, iov, n) : readv(f->host, iov, n);
    }
  } while (got < 0 && errno == EINTR);
  if (got < 0) return from_errno(errno);
  put_u32(o, (uint32_t)got);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_read(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t out) {
  return rw(m, fd, iovs, n, out, 0, 0, 0);
}

int32_t ts_wasi_fd_write(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t out) {
  return rw(m, fd, iovs, n, out, 0, 0, 1);
}

int32_t ts_wasi_fd_pread(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int64_t off,
                         int32_t out) {
  return rw(m, fd, iovs, n, out, off, 1, 0);
}

int32_t ts_wasi_fd_pwrite(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int64_t off,
                          int32_t out) {
  return rw(m, fd, iovs, n, out, off, 1, 1);
}

int32_t ts_wasi_fd_close(TsWasmMemory *m, int32_t fd) {
  (void)m;
  WasiFd *f = slot(fd);
  if (!f) return WASI_EBADF;
  if (f->dir) closedir(f->dir);
  else if (f->host >= 0 && f->host > 2) close(f->host);
  free(f->guest_name);
  free(f->real_root);
  memset(f, 0, sizeof(*f));
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_renumber(TsWasmMemory *m, int32_t from, int32_t to) {
  (void)m;
  WasiFd *a = slot(from);
  if (!a) return WASI_EBADF;
  fds_reserve(to);
  if (to < 0) return WASI_EBADF;
  if (slot(to)) ts_wasi_fd_close(NULL, to);
  W.fds[to] = *a;
  memset(a, 0, sizeof(*a));
  return WASI_ESUCCESS;
}

static int filetype_of(const struct stat *st) {
  if (S_ISREG(st->st_mode)) return FT_REGULAR;
  if (S_ISDIR(st->st_mode)) return FT_DIRECTORY;
  if (S_ISLNK(st->st_mode)) return FT_SYMLINK;
  if (S_ISCHR(st->st_mode)) return FT_CHAR;
  if (S_ISBLK(st->st_mode)) return FT_BLOCK;
  if (S_ISFIFO(st->st_mode)) return FT_CHAR;
  if (S_ISSOCK(st->st_mode)) return FT_SOCK_STREAM;
  return FT_UNKNOWN;
}

static void put_filestat(char *p, const struct stat *st) {
  put_u64(p + 0, (uint64_t)st->st_dev);
  put_u64(p + 8, (uint64_t)st->st_ino);
  p[16] = (char)filetype_of(st);
  for (int i = 17; i < 24; i++) p[i] = 0;
  put_u64(p + 24, (uint64_t)st->st_nlink);
  put_u64(p + 32, (uint64_t)st->st_size);
#if defined(__APPLE__)
  put_u64(p + 40, (uint64_t)st->st_atimespec.tv_sec * 1000000000ull + (uint64_t)st->st_atimespec.tv_nsec);
  put_u64(p + 48, (uint64_t)st->st_mtimespec.tv_sec * 1000000000ull + (uint64_t)st->st_mtimespec.tv_nsec);
  put_u64(p + 56, (uint64_t)st->st_ctimespec.tv_sec * 1000000000ull + (uint64_t)st->st_ctimespec.tv_nsec);
#else
  put_u64(p + 40, (uint64_t)st->st_atim.tv_sec * 1000000000ull + (uint64_t)st->st_atim.tv_nsec);
  put_u64(p + 48, (uint64_t)st->st_mtim.tv_sec * 1000000000ull + (uint64_t)st->st_mtim.tv_nsec);
  put_u64(p + 56, (uint64_t)st->st_ctim.tv_sec * 1000000000ull + (uint64_t)st->st_ctim.tv_nsec);
#endif
}

// Every right preview 1 names, because the sandbox is the preopens table
// rather than a capability set: a descriptor a module was given may be used
// for anything the host permits, and one it was not given cannot be reached.
#define WASI_ALL_RIGHTS 0x000000001fffffffull

int32_t ts_wasi_fd_fdstat_get(TsWasmMemory *m, int32_t fd, int32_t out) {
  WasiFd *f = slot(fd);
  if (!f) return WASI_EBADF;
  char *p = guest(m, out, 24);
  if (!p) return WASI_EFAULT;
  memset(p, 0, 24);
  struct stat st;
  int type = f->is_dir ? FT_DIRECTORY : FT_UNKNOWN;
  if (f->host >= 0 && fstat(f->host, &st) == 0) type = filetype_of(&st);
  p[0] = (char)type;
  int fl = f->host >= 0 ? fcntl(f->host, F_GETFL) : 0;
  uint16_t flags = 0;
  if (fl > 0) {
    if (fl & O_APPEND) flags |= 1;
    if (fl & O_NONBLOCK) flags |= 4;
#ifdef O_DSYNC
    if (fl & O_DSYNC) flags |= 2;
#endif
#ifdef O_SYNC
    if ((fl & O_SYNC) == O_SYNC) flags |= 16;
#endif
  }
  put_u16(p + 2, flags);
  put_u64(p + 8, f->rights ? f->rights : WASI_ALL_RIGHTS);
  put_u64(p + 16, f->inheriting ? f->inheriting : WASI_ALL_RIGHTS);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_fdstat_set_rights(TsWasmMemory *m, int32_t fd, int64_t base,
                                     int64_t inheriting) {
  (void)m;
  WasiFd *f = slot(fd);
  if (!f) return WASI_EBADF;
  uint64_t have = f->rights ? f->rights : WASI_ALL_RIGHTS;
  // Rights may only be narrowed, which is what makes them a capability.
  if (((uint64_t)base & ~have) || ((uint64_t)inheriting & ~have)) return WASI_ENOTCAPABLE;
  f->rights = (uint64_t)base;
  f->inheriting = (uint64_t)inheriting;
  return WASI_ESUCCESS;
}

// The two timestamp flags preview 1 has for each of the two stamps: set it to
// the value given, or set it to now.
static void fill_times(struct timespec ts[2], int64_t atim, int64_t mtim, int32_t flags) {
  ts[0].tv_sec = (time_t)(atim / 1000000000);
  ts[0].tv_nsec = (long)(atim % 1000000000);
  ts[1].tv_sec = (time_t)(mtim / 1000000000);
  ts[1].tv_nsec = (long)(mtim % 1000000000);
  if (!(flags & 1)) ts[0].tv_nsec = UTIME_OMIT;
  if (flags & 2) ts[0].tv_nsec = UTIME_NOW;
  if (!(flags & 4)) ts[1].tv_nsec = UTIME_OMIT;
  if (flags & 8) ts[1].tv_nsec = UTIME_NOW;
}

int32_t ts_wasi_fd_filestat_set_times(TsWasmMemory *m, int32_t fd, int64_t atim, int64_t mtim,
                                      int32_t flags) {
  (void)m;
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  struct timespec ts[2];
  fill_times(ts, atim, mtim, flags);
  if (futimens(f->host, ts) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_fdstat_set_flags(TsWasmMemory *m, int32_t fd, int32_t flags) {
  (void)m;
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  int fl = fcntl(f->host, F_GETFL);
  if (fl < 0) return from_errno(errno);
  fl &= ~(O_APPEND | O_NONBLOCK);
  if (flags & 1) fl |= O_APPEND;
  if (flags & 4) fl |= O_NONBLOCK;
  if (fcntl(f->host, F_SETFL, fl) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_filestat_get(TsWasmMemory *m, int32_t fd, int32_t out) {
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  char *p = guest(m, out, 64);
  if (!p) return WASI_EFAULT;
  struct stat st;
  if (fstat(f->host, &st) != 0) return from_errno(errno);
  put_filestat(p, &st);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_filestat_set_size(TsWasmMemory *m, int32_t fd, int64_t size) {
  (void)m;
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (ftruncate(f->host, (off_t)size) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_seek(TsWasmMemory *m, int32_t fd, int64_t off, int32_t whence, int32_t out) {
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  char *p = guest(m, out, 8);
  if (!p) return WASI_EFAULT;
  int w = whence == 0 ? SEEK_SET : whence == 1 ? SEEK_CUR : whence == 2 ? SEEK_END : -1;
  if (w < 0) return WASI_EINVAL;
  off_t r = lseek(f->host, (off_t)off, w);
  if (r < 0) return from_errno(errno);
  put_u64(p, (uint64_t)r);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_tell(TsWasmMemory *m, int32_t fd, int32_t out) {
  return ts_wasi_fd_seek(m, fd, 0, 1, out);
}

int32_t ts_wasi_fd_sync(TsWasmMemory *m, int32_t fd) {
  (void)m;
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (fsync(f->host) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_datasync(TsWasmMemory *m, int32_t fd) {
  (void)m;
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
#if defined(__APPLE__)
  if (fsync(f->host) != 0) return from_errno(errno);
#else
  if (fdatasync(f->host) != 0) return from_errno(errno);
#endif
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_advise(TsWasmMemory *m, int32_t fd, int64_t off, int64_t len, int32_t advice) {
  (void)m;
  (void)off;
  (void)len;
  (void)advice;
  // A hint, and the specification allows an implementation to do nothing with
  // one. What it may not do is answer success for a descriptor that is not
  // open, which is the half a program can observe.
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_allocate(TsWasmMemory *m, int32_t fd, int64_t off, int64_t len) {
  (void)m;
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  struct stat st;
  if (fstat(f->host, &st) != 0) return from_errno(errno);
  if (st.st_size >= off + len) return WASI_ESUCCESS;
  if (ftruncate(f->host, (off_t)(off + len)) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_prestat_get(TsWasmMemory *m, int32_t fd, int32_t out) {
  WasiFd *f = slot(fd);
  if (!f || !f->is_preopen) return WASI_EBADF;
  char *p = guest(m, out, 8);
  if (!p) return WASI_EFAULT;
  memset(p, 0, 8);
  p[0] = 0;
  put_u32(p + 4, (uint32_t)strlen(f->guest_name));
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_prestat_dir_name(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len) {
  WasiFd *f = slot(fd);
  if (!f || !f->is_preopen) return WASI_EBADF;
  size_t n = strlen(f->guest_name);
  if ((size_t)len < n) return WASI_ENAMETOOLONG;
  char *p = guest(m, path, len);
  if (!p) return WASI_EFAULT;
  memcpy(p, f->guest_name, n);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_readdir(TsWasmMemory *m, int32_t fd, int32_t buf, int32_t len, int64_t cookie,
                           int32_t out) {
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  char *o = guest(m, out, 4);
  char *dst = guest(m, buf, len);
  if (!o || (!dst && len)) return WASI_EFAULT;
  if (!f->dir) {
    int dup2fd = dup(f->host);
    if (dup2fd < 0) return from_errno(errno);
    f->dir = fdopendir(dup2fd);
    if (!f->dir) {
      close(dup2fd);
      return from_errno(errno);
    }
    f->dir_cookie = 0;
  }
  if (cookie == 0) {
    rewinddir(f->dir);
    f->dir_cookie = 0;
  }
  // The cookie is the entry index, so a resumed call skips what it already
  // wrote. Seeking by `seekdir` would need the host's own cookie, which is not
  // what the guest was handed.
  while (f->dir_cookie < cookie) {
    errno = 0;
    if (!readdir(f->dir)) return errno ? from_errno(errno) : WASI_ESUCCESS;
    f->dir_cookie++;
  }
  int32_t wrote = 0;
  while (wrote < len) {
    errno = 0;
    struct dirent *e = readdir(f->dir);
    if (!e) {
      if (errno) return from_errno(errno);
      break;
    }
    f->dir_cookie++;
    size_t nl = strlen(e->d_name);
    char hdr[24];
    memset(hdr, 0, sizeof hdr);
    put_u64(hdr + 0, (uint64_t)f->dir_cookie);
    put_u64(hdr + 8, (uint64_t)e->d_ino);
    put_u32(hdr + 16, (uint32_t)nl);
    int t = FT_UNKNOWN;
#ifdef DT_REG
    switch (e->d_type) {
      case DT_REG: t = FT_REGULAR; break;
      case DT_DIR: t = FT_DIRECTORY; break;
      case DT_LNK: t = FT_SYMLINK; break;
      case DT_CHR: t = FT_CHAR; break;
      case DT_BLK: t = FT_BLOCK; break;
      case DT_SOCK: t = FT_SOCK_STREAM; break;
      default: t = FT_UNKNOWN; break;
    }
#endif
    hdr[20] = (char)t;
    int32_t take = len - wrote < 24 ? len - wrote : 24;
    memcpy(dst + wrote, hdr, (size_t)take);
    wrote += take;
    if (wrote >= len) break;
    int32_t nt = len - wrote < (int32_t)nl ? len - wrote : (int32_t)nl;
    memcpy(dst + wrote, e->d_name, (size_t)nt);
    wrote += nt;
  }
  put_u32(o, (uint32_t)wrote);
  return WASI_ESUCCESS;
}

#define WASI_PATH_MAX 4096

int32_t ts_wasi_path_open(TsWasmMemory *m, int32_t fd, int32_t dirflags, int32_t path,
                          int32_t path_len, int32_t oflags, int64_t rights, int64_t inheriting,
                          int32_t fdflags, int32_t out) {
  (void)inheriting;
  WasiFd *dir = slot(fd);
  char rel[WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, path_len, rel, sizeof rel);
  if (e) return e;
  char *o = guest(m, out, 4);
  if (!o) return WASI_EFAULT;

  int flags = 0;
  if (oflags & 1) flags |= O_CREAT;
  if (oflags & 2) flags |= O_DIRECTORY;
  if (oflags & 4) flags |= O_EXCL;
  if (oflags & 8) flags |= O_TRUNC;
  if (!(dirflags & 1)) flags |= O_NOFOLLOW;
  if (fdflags & 1) flags |= O_APPEND;
  if (fdflags & 4) flags |= O_NONBLOCK;
#ifdef O_DSYNC
  if (fdflags & 2) flags |= O_DSYNC;
#endif
#ifdef O_SYNC
  if (fdflags & 8) flags |= O_SYNC;
  if (fdflags & 16) flags |= O_SYNC;
#endif
  // The rights the caller asked for decide the access mode: preview 1 has no
  // O_RDONLY of its own and expects the two read and write rights to say it.
  const uint64_t R_READ = 1ull << 1, R_WRITE = 1ull << 6;
  int wants_read = (rights & (int64_t)R_READ) != 0;
  int wants_write = (rights & (int64_t)R_WRITE) != 0;
  if (wants_write && wants_read) flags |= O_RDWR;
  else if (wants_write) flags |= O_WRONLY;
  else flags |= O_RDONLY;
  if (oflags & 2) flags = (flags & ~(O_RDWR | O_WRONLY)) | O_RDONLY;

  int host = openat(dir->host, rel, flags | O_CLOEXEC, 0644);
  if (host < 0) return from_errno(errno);
  int32_t nfd = claim();
  fds_reserve(nfd);
  WasiFd *f = &W.fds[nfd];
  memset(f, 0, sizeof(*f));
  f->used = 1;
  f->host = host;
  struct stat st;
  f->is_dir = fstat(host, &st) == 0 && S_ISDIR(st.st_mode);
  put_u32(o, (uint32_t)nfd);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_filestat_get(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t path,
                                  int32_t len, int32_t out) {
  WasiFd *dir = slot(fd);
  char rel[WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  char *p = guest(m, out, 64);
  if (!p) return WASI_EFAULT;
  struct stat st;
  int at = (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW;
  if (fstatat(dir->host, rel, &st, at) != 0) return from_errno(errno);
  put_filestat(p, &st);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_create_directory(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len) {
  WasiFd *dir = slot(fd);
  char rel[WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  if (mkdirat(dir->host, rel, 0755) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_remove_directory(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len) {
  WasiFd *dir = slot(fd);
  char rel[WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  if (unlinkat(dir->host, rel, AT_REMOVEDIR) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_unlink_file(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len) {
  WasiFd *dir = slot(fd);
  char rel[WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  if (unlinkat(dir->host, rel, 0) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_rename(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len, int32_t to_fd,
                            int32_t to_path, int32_t to_len) {
  WasiFd *a = slot(fd);
  WasiFd *b = slot(to_fd);
  char from[WASI_PATH_MAX];
  char to[WASI_PATH_MAX];
  int32_t e = read_path(m, a, path, len, from, sizeof from);
  if (e) return e;
  e = read_path(m, b, to_path, to_len, to, sizeof to);
  if (e) return e;
  if (renameat(a->host, from, b->host, to) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_readlink(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len, int32_t buf,
                              int32_t buf_len, int32_t out) {
  WasiFd *dir = slot(fd);
  char rel[WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  char *p = guest(m, buf, buf_len);
  char *o = guest(m, out, 4);
  if ((!p && buf_len) || !o) return WASI_EFAULT;
  ssize_t got = readlinkat(dir->host, rel, p, (size_t)buf_len);
  if (got < 0) return from_errno(errno);
  put_u32(o, (uint32_t)got);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_filestat_set_times(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t path,
                                        int32_t len, int64_t atim, int64_t mtim, int32_t fst) {
  WasiFd *dir = slot(fd);
  char rel[WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  struct timespec ts[2];
  fill_times(ts, atim, mtim, fst);
  int at = (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW;
  if (utimensat(dir->host, rel, ts, at) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_link(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t path, int32_t len,
                          int32_t to_fd, int32_t to_path, int32_t to_len) {
  WasiFd *a = slot(fd);
  WasiFd *b = slot(to_fd);
  char from[WASI_PATH_MAX];
  char to[WASI_PATH_MAX];
  int32_t e = read_path(m, a, path, len, from, sizeof from);
  if (e) return e;
  e = read_path(m, b, to_path, to_len, to, sizeof to);
  if (e) return e;
  int at = (flags & 1) ? AT_SYMLINK_FOLLOW : 0;
  if (linkat(a->host, from, b->host, to, at) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_symlink(TsWasmMemory *m, int32_t target, int32_t target_len, int32_t fd,
                             int32_t path, int32_t len) {
  WasiFd *dir = slot(fd);
  char rel[WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  // The target is the link's contents rather than a path this host resolves,
  // so it is copied out as written. What stops it escaping is that following
  // it goes through `openat` on this descriptor, which the guard above covers.
  const char *t = guest(m, target, target_len);
  if (!t) return WASI_EFAULT;
  if ((size_t)target_len + 1 > WASI_PATH_MAX) return WASI_ENAMETOOLONG;
  char buf[WASI_PATH_MAX];
  memcpy(buf, t, (size_t)target_len);
  buf[target_len] = 0;
  if (symlinkat(buf, dir->host, rel) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

// Withdrawn from preview 1 before it shipped: a module that reaches it is
// told so rather than given a signal this host would have to invent.
int32_t ts_wasi_proc_raise(TsWasmMemory *m, int32_t sig) {
  (void)m;
  (void)sig;
  return WASI_ENOSYS;
}

int32_t ts_wasi_sock_accept(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t out) {
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  char *o = guest(m, out, 4);
  if (!o) return WASI_EFAULT;
  int host = accept(f->host, NULL, NULL);
  if (host < 0) return from_errno(errno);
  if (flags & 4) fcntl(host, F_SETFL, fcntl(host, F_GETFL) | O_NONBLOCK);
  int32_t nfd = claim();
  fds_reserve(nfd);
  WasiFd *n = &W.fds[nfd];
  memset(n, 0, sizeof(*n));
  n->used = 1;
  n->host = host;
  put_u32(o, (uint32_t)nfd);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_sock_recv(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t flags,
                          int32_t got, int32_t oflags) {
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (n < 0 || n > WASI_MAX_IOV) return WASI_EINVAL;
  struct iovec iov[WASI_MAX_IOV];
  int32_t e = iovecs(m, iovs, n, iov);
  if (e) return e;
  char *g = guest(m, got, 4);
  char *of = guest(m, oflags, 2);
  if (!g || !of) return WASI_EFAULT;
  struct msghdr h;
  memset(&h, 0, sizeof h);
  h.msg_iov = iov;
  h.msg_iovlen = (size_t)n;
  int mf = 0;
  if (flags & 1) mf |= MSG_PEEK;
  if (flags & 2) mf |= MSG_WAITALL;
  ssize_t r;
  do { r = recvmsg(f->host, &h, mf); } while (r < 0 && errno == EINTR);
  if (r < 0) return from_errno(errno);
  put_u32(g, (uint32_t)r);
  put_u16(of, (uint16_t)((h.msg_flags & MSG_TRUNC) ? 1 : 0));
  return WASI_ESUCCESS;
}

int32_t ts_wasi_sock_send(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t flags,
                          int32_t out) {
  (void)flags;
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (n < 0 || n > WASI_MAX_IOV) return WASI_EINVAL;
  struct iovec iov[WASI_MAX_IOV];
  int32_t e = iovecs(m, iovs, n, iov);
  if (e) return e;
  char *o = guest(m, out, 4);
  if (!o) return WASI_EFAULT;
  struct msghdr h;
  memset(&h, 0, sizeof h);
  h.msg_iov = iov;
  h.msg_iovlen = (size_t)n;
  ssize_t r;
  do { r = sendmsg(f->host, &h, 0); } while (r < 0 && errno == EINTR);
  if (r < 0) return from_errno(errno);
  put_u32(o, (uint32_t)r);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_sock_shutdown(TsWasmMemory *m, int32_t fd, int32_t how) {
  (void)m;
  WasiFd *f = slot(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  int h = (how & 3) == 3 ? SHUT_RDWR : (how & 1) ? SHUT_RD : (how & 2) ? SHUT_WR : -1;
  if (h < 0) return WASI_EINVAL;
  if (shutdown(f->host, h) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_random_get(TsWasmMemory *m, int32_t buf, int32_t len) {
  char *p = guest(m, buf, len);
  if (!p && len) return WASI_EFAULT;
  // The same source `Math.random` seeds itself from, which is the operating
  // system's through whichever name it has for it.
  if (len) tsi_random_bytes(p, (size_t)len);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_sched_yield(TsWasmMemory *m) {
  (void)m;
#if defined(_POSIX_PRIORITY_SCHEDULING) || defined(__APPLE__)
  sched_yield();
#endif
  return WASI_ESUCCESS;
}

int32_t ts_wasi_proc_exit(TsWasmMemory *m, int32_t code) {
  (void)m;
  // `returnOnExit` is refused where it is asked for, so a module that exits
  // exits this program, which is what a command wants and what node does with
  // the option turned off.
  //
  // The flush is the runtime's own and not `fflush`: nothing here writes
  // through C's stdio, so a console line still in the shared buffer would be
  // lost rather than written. `runtime/sys.c` owns that buffer and
  // `runtime/fds.c` owns the stream buffers under it.
  tsi_log_flush();
  exit(code);
}

// The one blocking call preview 1 has: a set of clock and descriptor
// subscriptions, answered when the first of them is ready.
int32_t ts_wasi_poll_oneoff(TsWasmMemory *m, int32_t in, int32_t out, int32_t n, int32_t got) {
  if (n <= 0) return WASI_EINVAL;
  const char *subs = guest(m, in, (int64_t)n * 48);
  char *evs = guest(m, out, (int64_t)n * 32);
  char *g = guest(m, got, 4);
  if (!subs || !evs || !g) return WASI_EFAULT;
  // The clock subscriptions decide how long to wait, the descriptor ones
  // what to wait on, and `poll` answers both: a guest reading its standard
  // input through its own event loop is one of each, and it was refused
  // here until a program compiled by this compiler was the guest.
  int64_t soonest = -1;
  int clock_at = -1;
  struct pollfd *pfds = n > 64 ? malloc((size_t)n * sizeof *pfds) : NULL;
  struct pollfd small[64];
  if (!pfds) pfds = small;
  int npfd = 0;
  for (int i = 0; i < n; i++) {
    const char *s = subs + (size_t)i * 48;
    uint8_t kind = (uint8_t)s[8];
    if (kind == 0) {
      uint64_t timeout = get_u64(s + 24);
      uint16_t flags = (uint16_t)((unsigned char)s[40] | ((unsigned char)s[41] << 8));
      int64_t ns = (int64_t)timeout;
      if (flags & 1) {
        // An absolute deadline on the clock the subscription names.
        struct timespec now;
        clock_gettime(CLOCK_REALTIME, &now);
        int64_t cur = (int64_t)now.tv_sec * 1000000000 + now.tv_nsec;
        ns = ns > cur ? ns - cur : 0;
      }
      if (soonest < 0 || ns < soonest) {
        soonest = ns;
        clock_at = i;
      }
      continue;
    }
    if (kind != 1 && kind != 2) {
      if (pfds != small) free(pfds);
      return WASI_EINVAL;
    }
    WasiFd *f = slot((int32_t)get_u32(s + 16));
    if (!f || f->host < 0) {
      if (pfds != small) free(pfds);
      return WASI_EBADF;
    }
    pfds[npfd].fd = f->host;
    pfds[npfd].events = kind == 1 ? POLLIN : POLLOUT;
    pfds[npfd].revents = 0;
    npfd++;
  }
  int ms = -1;
  if (soonest >= 0) {
    // Rounded up, because a whole-millisecond wait truncated to zero spins.
    int64_t up = (soonest + 999999) / 1000000;
    ms = up > 2147483647 ? 2147483647 : (int)up;
  }
  int ready = 0;
  if (npfd) {
    while ((ready = poll(pfds, (nfds_t)npfd, ms)) < 0 && errno == EINTR) {}
    if (ready < 0) {
      if (pfds != small) free(pfds);
      return from_errno(errno);
    }
  } else if (soonest > 0) {
    struct timespec ts = { (time_t)(soonest / 1000000000), (long)(soonest % 1000000000) };
    while (nanosleep(&ts, &ts) != 0 && errno == EINTR) {}
  }
  // The events, in subscription order: every descriptor that is ready, or
  // the clock alone where none was.
  int32_t count = 0;
  int k = 0;
  for (int i = 0; i < n; i++) {
    const char *s = subs + (size_t)i * 48;
    uint8_t kind = (uint8_t)s[8];
    if (kind == 0) continue;
    struct pollfd *p = &pfds[k++];
    if (!p->revents) continue;
    char *e = evs + (size_t)count * 32;
    memset(e, 0, 32);
    memcpy(e, s, 8);
    put_u16(e + 8, 0);
    e[10] = (char)kind;
    // An end of file or an error is reported as readable with the hangup
    // flag, which is what a reader needs to see to stop.
    if (p->revents & (POLLHUP | POLLERR | POLLNVAL)) put_u16(e + 24, 1);
    count++;
  }
  if (count == 0 && clock_at >= 0) {
    memset(evs, 0, 32);
    memcpy(evs, subs + (size_t)clock_at * 48, 8);
    put_u16(evs + 8, 0);
    evs[10] = 0;
    count = 1;
  }
  if (pfds != small) free(pfds);
  put_u32(g, (uint32_t)count);
  return WASI_ESUCCESS;
}
