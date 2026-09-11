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

// ================================================================ WASI 0.2
//
// The second half: the `wasi:*` interfaces a component's lowered imports
// resolve to, over the same host descriptors, the same sandbox and the same
// guest-memory rules as preview 1 above.
//
// A resource is an index into one table, from one, and a handle names its
// kind as well as its slot: a call handed a stream where it wanted a
// descriptor traps rather than reading the wrong union member. A socket is
// shared between its handle and the streams over it, so it is counted.
//
// Every result wider than a word is written through the pointer the guest
// passes last, at the offsets the canonical ABI fixes for its type, which
// are the same offsets wasi-libc's generated bindings read: a result's
// discriminant is at zero and its payload at the payload's alignment, an
// option and a variant likewise, and a list or a string the host answers
// is bytes the guest's own `cabi_realloc` allocated. Nothing is read from
// the memory after a realloc without asking `guest` again, because a grow
// replaces the buffer.

#include "addr.h"
#include "net.h"

#include <netdb.h>
#include <netinet/in.h>
#include <netinet/tcp.h>

enum {
  R_FREE = 0, R_ERROR, R_POLLABLE, R_IN, R_OUT, R_DESC, R_DIRSTREAM, R_TERM_IN, R_TERM_OUT,
  R_NETWORK, R_TCP, R_UDP, R_DGRAM_IN, R_DGRAM_OUT, R_RESOLVE,
};

enum { S_NEW, S_BOUND, S_CONNECTING, S_CONNECTED, S_LISTENING, S_FAILED };
enum { OP_NONE, OP_BIND, OP_CONNECT, OP_LISTEN };

typedef struct Sock {
  int refs;
  int fd;
  int family;
  int state;
  int op;
  int backlog;
  int has_remote;
  int failed;
} Sock;

typedef struct {
  int fd;
  int owns;
  // Reads and writes at `pos`, which advances: a file's stream. Otherwise
  // the descriptor's own cursor, which is a pipe's or a socket's.
  int positional;
  int64_t pos;
  int append;
  int closed;
  Sock *sock;
} Stream;

enum { P_FD_IN, P_FD_OUT, P_CLOCK, P_READY, P_SOCK };

typedef struct {
  int what;
  int fd;
  int64_t deadline;
  Sock *sock;
} Pollable;

typedef struct {
  int kind;
  union {
    int err;
    Pollable poll;
    Stream stream;
    WasiFd desc;
    DIR *dir;
    Sock *sock;
    struct {
      struct addrinfo *res;
      struct addrinfo *cur;
    } resolve;
  } u;
} Res;

static struct {
  Res *r;
  int32_t n;
} P2;

// ------------------------------------------------------------- the table

static int32_t res_new(int kind) {
  for (int32_t i = 1; i < P2.n; i++) {
    if (P2.r[i].kind == R_FREE) {
      memset(&P2.r[i], 0, sizeof(Res));
      P2.r[i].kind = kind;
      return i;
    }
  }
  int32_t cap = P2.n ? P2.n * 2 : 16;
  Res *next = realloc(P2.r, (size_t)cap * sizeof(Res));
  if (!next) trap("out of memory growing the WASI resource table");
  memset(next + P2.n, 0, (size_t)(cap - P2.n) * sizeof(Res));
  P2.r = next;
  int32_t at = P2.n ? P2.n : 1;
  P2.n = cap;
  P2.r[at].kind = kind;
  return at;
}

static Res *res_get(int32_t h, int kind) {
  if (h <= 0 || h >= P2.n || P2.r[h].kind != kind) {
    ts_wasm_trap("a WASI handle nothing owns");
  }
  return &P2.r[h];
}

static void res_free(int32_t h) {
  if (h > 0 && h < P2.n) memset(&P2.r[h], 0, sizeof(Res));
}

static Sock *sock_new(int fd, int family) {
  Sock *s = calloc(1, sizeof(Sock));
  if (!s) trap("out of memory opening a socket");
  s->refs = 1;
  s->fd = fd;
  s->family = family;
  s->state = S_NEW;
  s->backlog = 128;
  return s;
}

static void sock_ref(Sock *s) { s->refs++; }

static void sock_unref(Sock *s) {
  if (!s || --s->refs > 0) return;
  if (s->fd >= 0) close(s->fd);
  free(s);
}

// -------------------------------------------------------- guest memory

// The bytes at a guest offset, or a trap: a component's pointer outside its
// own memory is what the specification calls a trap, and unlike preview 1
// there is no errno to carry it back in.
static char *area(TsWasmMemory *m, int32_t ptr, int64_t n) {
  char *p = guest(m, ptr, n);
  if (!p) ts_wasm_trap("memory access out of bounds");
  return p;
}

static int32_t galloc(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t align, int64_t size) {
  (void)m;
  if (!realloc_fn) ts_wasm_trap("a host result with nowhere in the guest to put it");
  if (size < 0 || size > INT32_MAX) ts_wasm_trap("a host result too large for the guest's memory");
  return realloc_fn(0, 0, align, (int32_t)size);
}

// A string or a byte list the host answers: allocated in the guest, copied,
// and written as an offset and a length at `at`.
static void put_bytes(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t at, const char *s, int64_t n) {
  int32_t p = galloc(m, realloc_fn, 1, n);
  if (n) memcpy(area(m, p, n), s, (size_t)n);
  char *dst = area(m, at, 8);
  put_u32(dst, (uint32_t)p);
  put_u32(dst + 4, (uint32_t)n);
}

static void put_str(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t at, const char *s) {
  put_bytes(m, realloc_fn, at, s, (int64_t)strlen(s));
}

static int64_t now_ns(clockid_t c) {
  struct timespec ts;
  clock_gettime(c, &ts);
  return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

// ---------------------------------------------------------------- errors

// `wasi:filesystem/types.error-code`, by the number its enum gives it, from
// the host's errno. The rows wasmtime maps are the rows here.
static int32_t fs_code(int e) {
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
    case EPERM: return 31;
    case EPIPE: return 32;
    case EROFS: return 33;
    case ESPIPE: return 34;
    case ETXTBSY: return 35;
    case EXDEV: return 36;
    default: return 13;
  }
}

// `wasi:sockets/network.error-code`, the same way.
static int32_t net_code(int e) {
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

enum { NET_INVALID = 3, NET_NOT_IN_PROGRESS = 7, NET_WOULD_BLOCK = 8, NET_INVALID_STATE = 9,
       NET_NAME_UNRESOLVABLE = 18, NET_TEMPORARY = 19, NET_PERMANENT = 20 };

// A `result<_, error-code>` and its kin: the discriminant at zero and the
// error's byte at the payload's alignment.
static void fail_at(TsWasmMemory *m, int32_t ret, int64_t size, int64_t at, int32_t code) {
  char *p = area(m, ret, size);
  memset(p, 0, (size_t)size);
  p[0] = 1;
  p[at] = (char)code;
}

static void ok_unit(TsWasmMemory *m, int32_t ret) {
  char *p = area(m, ret, 2);
  p[0] = 0;
  p[1] = 0;
}

// An `error` resource holding an errno, which `to-debug-string` and the
// two `*-error-code` functions read back.
static int32_t error_new(int e) {
  int32_t h = res_new(R_ERROR);
  P2.r[h].u.err = e;
  return h;
}

// A `result<T, stream-error>` that failed: `closed` where the stream is
// simply over, `last-operation-failed` carrying an error otherwise.
static void stream_fail(TsWasmMemory *m, int32_t ret, int64_t size, int64_t at, int e) {
  int32_t err = e ? error_new(e) : 0;
  char *p = area(m, ret, size);
  memset(p, 0, (size_t)size);
  p[0] = 1;
  if (e) {
    p[at] = 0;
    put_u32(p + at + 4, (uint32_t)err);
  } else {
    p[at] = 1;
  }
}

// ------------------------------------------------------------ addresses

// An `ip-socket-address` as the flat twelve words a parameter passes it in:
// the discriminant, then the port and the four bytes of a v4 address, or the
// port, the flow, the eight halves and the scope of a v6.
static int addr_from_flat(const int32_t *a, TsSockAddr *out, socklen_t *len) {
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

// The same address into memory at `p`, which is thirty-two bytes aligned to
// four: the discriminant, then the case at four.
static void addr_write(char *p, const TsSockAddr *sa) {
  memset(p, 0, 32);
  if (sa->sa.sa_family == AF_INET) {
    p[0] = 0;
    put_u16(p + 4, ntohs(sa->in.sin_port));
    memcpy(p + 6, &sa->in.sin_addr, 4);
  } else {
    p[0] = 1;
    put_u16(p + 4, ntohs(sa->in6.sin6_port));
    put_u32(p + 8, ntohl(sa->in6.sin6_flowinfo));
    const uint8_t *b = sa->in6.sin6_addr.s6_addr;
    for (int i = 0; i < 8; i++) put_u16(p + 12 + 2 * i, (uint16_t)((b[2 * i] << 8) | b[2 * i + 1]));
    put_u32(p + 28, sa->in6.sin6_scope_id);
  }
}

// An `ip-address`, eighteen bytes aligned to two: the discriminant, then
// the bytes at two.
static void ip_write(char *p, const TsSockAddr *sa) {
  memset(p, 0, 18);
  if (sa->sa.sa_family == AF_INET) {
    p[0] = 0;
    memcpy(p + 2, &sa->in.sin_addr, 4);
  } else {
    p[0] = 1;
    const uint8_t *b = sa->in6.sin6_addr.s6_addr;
    for (int i = 0; i < 8; i++) put_u16(p + 2 + 2 * i, (uint16_t)((b[2 * i] << 8) | b[2 * i + 1]));
  }
}

// ------------------------------------------------------------------- cli

void ts_wasi2_environment_get_arguments(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  ensure_stdio();
  int n = W.argc;
  int32_t list = galloc(m, realloc_fn, 4, (int64_t)n * 8);
  for (int i = 0; i < n; i++) put_str(m, realloc_fn, list + i * 8, W.argv[i]);
  char *p = area(m, ret, 8);
  put_u32(p, (uint32_t)list);
  put_u32(p + 4, (uint32_t)n);
}

void ts_wasi2_environment_get_environment(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  ensure_stdio();
  int n = W.envc;
  int32_t list = galloc(m, realloc_fn, 4, (int64_t)n * 16);
  for (int i = 0; i < n; i++) {
    const char *kv = W.envp[i];
    const char *eq = strchr(kv, '=');
    size_t kn = eq ? (size_t)(eq - kv) : strlen(kv);
    put_bytes(m, realloc_fn, list + i * 16, kv, (int64_t)kn);
    put_str(m, realloc_fn, list + i * 16 + 8, eq ? eq + 1 : "");
  }
  char *p = area(m, ret, 8);
  put_u32(p, (uint32_t)list);
  put_u32(p + 4, (uint32_t)n);
}

// `none`: what wasmtime answers a component too, and what leaves the guest
// libc's working directory at its root.
void ts_wasi2_environment_initial_cwd(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  char *p = area(m, ret, 12);
  memset(p, 0, 12);
}

void ts_wasi2_exit_exit(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t status) {
  (void)m;
  (void)realloc_fn;
  tsi_log_flush();
  exit(status ? 1 : 0);
}

void ts_wasi2_exit_exit_with_code(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t code) {
  (void)m;
  (void)realloc_fn;
  tsi_log_flush();
  exit(code & 0xff);
}

static int32_t stdio_stream(int kind, int fd) {
  int32_t h = res_new(kind);
  Stream *s = &P2.r[h].u.stream;
  s->fd = fd;
  s->owns = 0;
  return h;
}

int32_t ts_wasi2_stdin_get_stdin(TsWasmMemory *m, TsWasi2Realloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return stdio_stream(R_IN, 0);
}

int32_t ts_wasi2_stdout_get_stdout(TsWasmMemory *m, TsWasi2Realloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return stdio_stream(R_OUT, 1);
}

int32_t ts_wasi2_stderr_get_stderr(TsWasmMemory *m, TsWasi2Realloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return stdio_stream(R_OUT, 2);
}

void ts_wasi2_terminal_input_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  res_get(h, R_TERM_IN);
  res_free(h);
}

void ts_wasi2_terminal_output_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  res_get(h, R_TERM_OUT);
  res_free(h);
}

// `option<terminal-*>`: some where the descriptor is a terminal.
static void terminal_get(TsWasmMemory *m, int32_t ret, int fd, int kind) {
  char *p = area(m, ret, 8);
  memset(p, 0, 8);
  if (isatty(fd)) {
    int32_t h = res_new(kind);
    p = area(m, ret, 8);
    p[0] = 1;
    put_u32(p + 4, (uint32_t)h);
  }
}

void ts_wasi2_terminal_stdin_get(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  terminal_get(m, ret, 0, R_TERM_IN);
}

void ts_wasi2_terminal_stdout_get(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  terminal_get(m, ret, 1, R_TERM_OUT);
}

void ts_wasi2_terminal_stderr_get(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  terminal_get(m, ret, 2, R_TERM_OUT);
}

// ---------------------------------------------------------------- clocks

int64_t ts_wasi2_monotonic_clock_now(TsWasmMemory *m, TsWasi2Realloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return now_ns(CLOCK_MONOTONIC);
}

int64_t ts_wasi2_monotonic_clock_resolution(TsWasmMemory *m, TsWasi2Realloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  struct timespec ts;
  clock_getres(CLOCK_MONOTONIC, &ts);
  return (int64_t)ts.tv_sec * 1000000000 + ts.tv_nsec;
}

static int32_t clock_pollable(int64_t deadline) {
  int32_t h = res_new(R_POLLABLE);
  P2.r[h].u.poll.what = P_CLOCK;
  P2.r[h].u.poll.deadline = deadline;
  return h;
}

int32_t ts_wasi2_monotonic_clock_subscribe_duration(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int64_t d) {
  (void)m;
  (void)realloc_fn;
  int64_t now = now_ns(CLOCK_MONOTONIC);
  return clock_pollable(d > INT64_MAX - now ? INT64_MAX : now + d);
}

int32_t ts_wasi2_monotonic_clock_subscribe_instant(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int64_t when) {
  (void)m;
  (void)realloc_fn;
  return clock_pollable(when);
}

// A `datetime`: seconds at zero and nanoseconds at eight, sixteen bytes.
static void datetime_write(char *p, const struct timespec *ts) {
  put_u64(p, (uint64_t)ts->tv_sec);
  put_u32(p + 8, (uint32_t)ts->tv_nsec);
  memset(p + 12, 0, 4);
}

void ts_wasi2_wall_clock_now(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  struct timespec ts;
  clock_gettime(CLOCK_REALTIME, &ts);
  datetime_write(area(m, ret, 16), &ts);
}

void ts_wasi2_wall_clock_resolution(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  struct timespec ts;
  clock_getres(CLOCK_REALTIME, &ts);
  datetime_write(area(m, ret, 16), &ts);
}

// ---------------------------------------------------------------- random

static void random_list(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int64_t len, int32_t ret) {
  if (len < 0 || len > (1 << 26)) ts_wasm_trap("a request for more random bytes than the guest can hold");
  int32_t p = galloc(m, realloc_fn, 1, len);
  if (len) tsi_random_bytes(area(m, p, len), (size_t)len);
  char *r = area(m, ret, 8);
  put_u32(r, (uint32_t)p);
  put_u32(r + 4, (uint32_t)len);
}

void ts_wasi2_random_get_random_bytes(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int64_t len, int32_t ret) {
  random_list(m, realloc_fn, len, ret);
}

void ts_wasi2_insecure_get_insecure_random_bytes(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int64_t len, int32_t ret) {
  random_list(m, realloc_fn, len, ret);
}

static int64_t random_u64(void) {
  uint64_t v;
  tsi_random_bytes(&v, sizeof v);
  return (int64_t)v;
}

int64_t ts_wasi2_random_get_random_u64(TsWasmMemory *m, TsWasi2Realloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return random_u64();
}

int64_t ts_wasi2_insecure_get_insecure_random_u64(TsWasmMemory *m, TsWasi2Realloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return random_u64();
}

void ts_wasi2_insecure_seed_insecure_seed(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  (void)realloc_fn;
  char *p = area(m, ret, 16);
  put_u64(p, (uint64_t)random_u64());
  put_u64(p + 8, (uint64_t)random_u64());
}

// ---------------------------------------------------------------- errors

void ts_wasi2_error_to_debug_string(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  Res *r = res_get(h, R_ERROR);
  const char *text = strerror(r->u.err);
  put_str(m, realloc_fn, ret, text);
}

void ts_wasi2_error_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  res_get(h, R_ERROR);
  res_free(h);
}

// `option<error-code>` from an `error` a filesystem stream raised.
void ts_wasi2_fs_error_code(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Res *r = res_get(h, R_ERROR);
  char *p = area(m, ret, 2);
  p[0] = 1;
  p[1] = (char)fs_code(r->u.err);
}

// ------------------------------------------------------------------ poll

// Whether a pollable is ready now, and what to wait on where it is not.
static int pollable_probe(Pollable *pl, struct pollfd *pfd, int64_t *wait_ns) {
  switch (pl->what) {
    case P_READY: return 1;
    case P_CLOCK: {
      int64_t now = now_ns(CLOCK_MONOTONIC);
      if (now >= pl->deadline) return 1;
      int64_t left = pl->deadline - now;
      if (*wait_ns < 0 || left < *wait_ns) *wait_ns = left;
      return 0;
    }
    case P_FD_IN:
    case P_FD_OUT:
      pfd->fd = pl->fd;
      pfd->events = pl->what == P_FD_IN ? POLLIN : POLLOUT;
      return -1;
    case P_SOCK: {
      Sock *s = pl->sock;
      if (s->state == S_CONNECTING) {
        pfd->fd = s->fd;
        pfd->events = POLLOUT;
        return -1;
      }
      if (s->state == S_LISTENING) {
        pfd->fd = s->fd;
        pfd->events = POLLIN;
        return -1;
      }
      return 1;
    }
    default: return 1;
  }
}

// The one blocking call: which of these pollables are ready, waiting until
// at least one is. Answers the count and fills `ready` with their indices.
static int32_t poll_many(const int32_t *handles, int32_t n, int32_t *ready, int block) {
  struct pollfd *pfds = malloc((size_t)n * sizeof *pfds);
  int *slot = malloc((size_t)n * sizeof *slot);
  if (!pfds || !slot) trap("out of memory polling");
  int32_t count;
  for (;;) {
    count = 0;
    int npfd = 0;
    int64_t wait_ns = -1;
    for (int32_t i = 0; i < n; i++) {
      Res *r = res_get(handles[i], R_POLLABLE);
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
        Res *r = res_get(handles[i], R_POLLABLE);
        if (r->u.poll.what != P_CLOCK) continue;
        int already = 0;
        for (int32_t k = 0; k < count; k++) already |= ready[k] == i;
        if (!already && now_ns(CLOCK_MONOTONIC) >= r->u.poll.deadline) ready[count++] = i;
      }
    }
    if (count > 0 || !block) break;
  }
  free(pfds);
  free(slot);
  return count;
}

void ts_wasi2_poll_poll(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t in, int32_t n, int32_t ret) {
  if (n <= 0) ts_wasm_trap("`poll` over an empty list");
  int32_t *handles = malloc((size_t)n * sizeof *handles);
  int32_t *ready = malloc((size_t)n * sizeof *ready);
  if (!handles || !ready) trap("out of memory polling");
  const char *src = area(m, in, (int64_t)n * 4);
  for (int32_t i = 0; i < n; i++) handles[i] = (int32_t)get_u32(src + (size_t)i * 4);
  int32_t count = poll_many(handles, n, ready, 1);
  int32_t list = galloc(m, realloc_fn, 4, (int64_t)count * 4);
  char *dst = area(m, list, (int64_t)count * 4);
  for (int32_t i = 0; i < count; i++) put_u32(dst + (size_t)i * 4, (uint32_t)ready[i]);
  char *p = area(m, ret, 8);
  put_u32(p, (uint32_t)list);
  put_u32(p + 4, (uint32_t)count);
  free(handles);
  free(ready);
}

void ts_wasi2_poll_pollable_block(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  int32_t ready;
  poll_many(&h, 1, &ready, 1);
}

int32_t ts_wasi2_poll_pollable_ready(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  int32_t ready;
  return poll_many(&h, 1, &ready, 0) > 0;
}

void ts_wasi2_poll_pollable_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  Res *r = res_get(h, R_POLLABLE);
  if (r->u.poll.what == P_SOCK) sock_unref(r->u.poll.sock);
  res_free(h);
}

static int32_t fd_pollable(int what, int fd) {
  int32_t h = res_new(R_POLLABLE);
  P2.r[h].u.poll.what = what;
  P2.r[h].u.poll.fd = fd;
  return h;
}

// --------------------------------------------------------------- streams

#define STREAM_CHUNK 65536

static int32_t stream_new(int kind, int fd, int owns, int positional, int64_t pos, int append, Sock *sock) {
  int32_t h = res_new(kind);
  Stream *s = &P2.r[h].u.stream;
  s->fd = fd;
  s->owns = owns;
  s->positional = positional;
  s->pos = pos;
  s->append = append;
  s->sock = sock;
  if (sock) sock_ref(sock);
  return h;
}

static void stream_drop(int32_t h, int kind) {
  Res *r = res_get(h, kind);
  Stream *s = &r->u.stream;
  if (s->owns && s->fd >= 0) close(s->fd);
  if (s->sock) sock_unref(s->sock);
  res_free(h);
}

static int fd_ready(int fd, short events, int ms) {
  struct pollfd p = { fd, events, 0 };
  int got;
  while ((got = poll(&p, 1, ms)) < 0 && errno == EINTR) {}
  return got > 0;
}

// Up to `n` bytes into `buf`: the count, zero where nothing is ready and
// the caller did not ask to wait, -1 at the end of the stream, and -2 with
// `err` set where the read failed.
static int64_t stream_read(Stream *s, char *buf, int64_t n, int block, int *err) {
  if (n > STREAM_CHUNK) n = STREAM_CHUNK;
  if (n == 0) return 0;
  ssize_t got;
  if (s->positional) {
    do { got = pread(s->fd, buf, (size_t)n, (off_t)s->pos); } while (got < 0 && errno == EINTR);
  } else {
    if (!fd_ready(s->fd, POLLIN, block ? -1 : 0)) return 0;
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

// The whole of `p`, which for a socket or a pipe may take more than one
// write and a wait between them.
static int stream_write(Stream *s, const char *p, int64_t n) {
  while (n > 0) {
    ssize_t put;
    if (s->positional) {
      do { put = pwrite(s->fd, p, (size_t)n, (off_t)s->pos); } while (put < 0 && errno == EINTR);
    } else if (s->append) {
      if (lseek(s->fd, 0, SEEK_END) < 0 && errno != ESPIPE) return errno;
      do { put = write(s->fd, p, (size_t)n); } while (put < 0 && errno == EINTR);
    } else {
      if (s->sock) {
        do { put = send(s->fd, p, (size_t)n, TS_SEND_FLAGS); } while (put < 0 && errno == EINTR);
      } else {
        do { put = write(s->fd, p, (size_t)n); } while (put < 0 && errno == EINTR);
      }
      if (put < 0 && errno == EAGAIN) {
        fd_ready(s->fd, POLLOUT, -1);
        continue;
      }
    }
    if (put < 0) return errno;
    if (s->positional) s->pos += put;
    p += put;
    n -= put;
  }
  return 0;
}

static char *scratch(void) {
  static char *buf;
  if (!buf) {
    buf = malloc(STREAM_CHUNK);
    if (!buf) trap("out of memory reading a stream");
  }
  return buf;
}

// `result<list<u8>, stream-error>`: the discriminant, then the list at four.
static void input_read(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t len, int32_t ret, int block) {
  Res *r = res_get(h, R_IN);
  Stream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 12, 4, 0);
    return;
  }
  int err = 0;
  char *buf = scratch();
  int64_t got = stream_read(s, buf, len, block, &err);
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
  int32_t list = galloc(m, realloc_fn, 1, got);
  if (got) memcpy(area(m, list, got), buf, (size_t)got);
  char *p = area(m, ret, 12);
  p[0] = 0;
  put_u32(p + 4, (uint32_t)list);
  put_u32(p + 8, (uint32_t)got);
}

void ts_wasi2_streams_input_stream_read(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  input_read(m, realloc_fn, h, len, ret, 0);
}

void ts_wasi2_streams_input_stream_blocking_read(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  input_read(m, realloc_fn, h, len, ret, 1);
}

// `result<u64, stream-error>`: the discriminant, then the count at eight.
static void input_skip(TsWasmMemory *m, int32_t h, int64_t len, int32_t ret, int block) {
  Res *r = res_get(h, R_IN);
  Stream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 16, 8, 0);
    return;
  }
  int err = 0;
  int64_t got = stream_read(s, scratch(), len, block, &err);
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
  char *p = area(m, ret, 16);
  memset(p, 0, 16);
  put_u64(p + 8, (uint64_t)got);
}

void ts_wasi2_streams_input_stream_skip(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  (void)realloc_fn;
  input_skip(m, h, len, ret, 0);
}

void ts_wasi2_streams_input_stream_blocking_skip(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  (void)realloc_fn;
  input_skip(m, h, len, ret, 1);
}

int32_t ts_wasi2_streams_input_stream_subscribe(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  Res *r = res_get(h, R_IN);
  Stream *s = &r->u.stream;
  if (s->positional || s->closed) {
    int32_t p = res_new(R_POLLABLE);
    P2.r[p].u.poll.what = P_READY;
    return p;
  }
  return fd_pollable(P_FD_IN, s->fd);
}

void ts_wasi2_streams_input_stream_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  stream_drop(h, R_IN);
}

// What `check-write` permits: a file takes a megabyte, a socket or a pipe
// what wasmtime's own stream budgets.
static int64_t output_permit(Stream *s) {
  if (s->positional || s->append) return 1024 * 1024;
  if (!fd_ready(s->fd, POLLOUT, 0)) return 0;
  return s->sock ? STREAM_CHUNK : 8192;
}

void ts_wasi2_streams_output_stream_check_write(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Res *r = res_get(h, R_OUT);
  Stream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 16, 8, 0);
    return;
  }
  int64_t permit = output_permit(s);
  char *p = area(m, ret, 16);
  memset(p, 0, 16);
  put_u64(p + 8, (uint64_t)permit);
}

// `result<_, stream-error>`: the discriminant, then the error at four.
static void output_write(TsWasmMemory *m, int32_t h, int32_t buf, int32_t len, int32_t ret) {
  Res *r = res_get(h, R_OUT);
  Stream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 12, 4, 0);
    return;
  }
  const char *p = area(m, buf, len);
  // The runtime's own console line, if one is waiting, goes out first, so
  // what the host printed before starting the module stays before what the
  // module prints.
  if (s->fd == 1 || s->fd == 2) tsi_log_flush();
  int e = stream_write(s, p, len);
  if (e) {
    s->closed = 1;
    stream_fail(m, ret, 12, 4, e == EPIPE ? 0 : e);
    return;
  }
  char *o = area(m, ret, 12);
  memset(o, 0, 12);
}

void ts_wasi2_streams_output_stream_write(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t buf, int32_t len, int32_t ret) {
  (void)realloc_fn;
  output_write(m, h, buf, len, ret);
}

void ts_wasi2_streams_output_stream_blocking_write_and_flush(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t buf, int32_t len, int32_t ret) {
  (void)realloc_fn;
  output_write(m, h, buf, len, ret);
}

static void output_zeroes(TsWasmMemory *m, int32_t h, int64_t len, int32_t ret) {
  Res *r = res_get(h, R_OUT);
  Stream *s = &r->u.stream;
  if (s->closed) {
    stream_fail(m, ret, 12, 4, 0);
    return;
  }
  char *z = scratch();
  memset(z, 0, STREAM_CHUNK);
  while (len > 0) {
    int64_t n = len > STREAM_CHUNK ? STREAM_CHUNK : len;
    int e = stream_write(s, z, n);
    if (e) {
      s->closed = 1;
      stream_fail(m, ret, 12, 4, e == EPIPE ? 0 : e);
      return;
    }
    len -= n;
  }
  char *o = area(m, ret, 12);
  memset(o, 0, 12);
}

void ts_wasi2_streams_output_stream_write_zeroes(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  (void)realloc_fn;
  output_zeroes(m, h, len, ret);
}

void ts_wasi2_streams_output_stream_blocking_write_zeroes_and_flush(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t len, int32_t ret) {
  (void)realloc_fn;
  output_zeroes(m, h, len, ret);
}

// Nothing here buffers, so a flush has nothing to do but say whether the
// stream is still open.
static void output_flush(TsWasmMemory *m, int32_t h, int32_t ret) {
  Res *r = res_get(h, R_OUT);
  if (r->u.stream.closed) {
    stream_fail(m, ret, 12, 4, 0);
    return;
  }
  char *o = area(m, ret, 12);
  memset(o, 0, 12);
}

void ts_wasi2_streams_output_stream_flush(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  output_flush(m, h, ret);
}

void ts_wasi2_streams_output_stream_blocking_flush(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  output_flush(m, h, ret);
}

// `result<u64, stream-error>` at sixteen: as many bytes moved from `src`
// as one read gives and the destination accepts.
static void output_splice(TsWasmMemory *m, int32_t h, int32_t src, int64_t len, int32_t ret, int block) {
  Res *r = res_get(h, R_OUT);
  Res *in = res_get(src, R_IN);
  Stream *out = &r->u.stream;
  Stream *from = &in->u.stream;
  if (out->closed || from->closed) {
    stream_fail(m, ret, 16, 8, 0);
    return;
  }
  int64_t permit = output_permit(out);
  if (permit == 0 && block) {
    fd_ready(out->fd, POLLOUT, -1);
    permit = STREAM_CHUNK;
  }
  if (len > permit) len = permit;
  int err = 0;
  char *buf = scratch();
  int64_t got = stream_read(from, buf, len, block, &err);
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
  int e = stream_write(out, buf, got);
  if (e) {
    out->closed = 1;
    stream_fail(m, ret, 16, 8, e == EPIPE ? 0 : e);
    return;
  }
  char *p = area(m, ret, 16);
  memset(p, 0, 16);
  put_u64(p + 8, (uint64_t)got);
}

void ts_wasi2_streams_output_stream_splice(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t src, int64_t len, int32_t ret) {
  (void)realloc_fn;
  output_splice(m, h, src, len, ret, 0);
}

void ts_wasi2_streams_output_stream_blocking_splice(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t src, int64_t len, int32_t ret) {
  (void)realloc_fn;
  output_splice(m, h, src, len, ret, 1);
}

int32_t ts_wasi2_streams_output_stream_subscribe(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  Res *r = res_get(h, R_OUT);
  Stream *s = &r->u.stream;
  if (s->positional || s->append || s->closed) {
    int32_t p = res_new(R_POLLABLE);
    P2.r[p].u.poll.what = P_READY;
    return p;
  }
  return fd_pollable(P_FD_OUT, s->fd);
}

void ts_wasi2_streams_output_stream_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  stream_drop(h, R_OUT);
}

// ------------------------------------------------------------ filesystem

static WasiFd *desc(int32_t h) { return &res_get(h, R_DESC)->u.desc; }

// A path the guest handed over, resolved inside the descriptor's sandbox
// exactly as preview 1 resolves one.
static int32_t desc_path(TsWasmMemory *m, WasiFd *dir, int32_t ptr, int32_t len, char *out, size_t cap) {
  const char *p = area(m, ptr, len);
  int32_t e = sandboxed(dir, p, (size_t)len, out, cap);
  switch (e) {
    case WASI_ESUCCESS: return 0;
    case WASI_EBADF: return EBADF;
    case WASI_ENOENT: return ENOENT;
    case WASI_ENAMETOOLONG: return ENAMETOOLONG;
    default: return EPERM;
  }
}

static int32_t desc_new(int host, int is_dir) {
  int32_t h = res_new(R_DESC);
  WasiFd *f = &P2.r[h].u.desc;
  f->used = 1;
  f->host = host;
  f->is_dir = is_dir;
  return h;
}

void ts_wasi2_preopens_get_directories(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t ret) {
  ensure_stdio();
  int n = 0;
  for (int i = 0; i < W.nfds; i++) n += W.fds[i].used && W.fds[i].is_preopen;
  int32_t list = galloc(m, realloc_fn, 4, (int64_t)n * 12);
  int k = 0;
  for (int i = 0; i < W.nfds; i++) {
    if (!W.fds[i].used || !W.fds[i].is_preopen) continue;
    int host = dup(W.fds[i].host);
    int32_t h = desc_new(host, 1);
    WasiFd *f = &P2.r[h].u.desc;
    f->is_preopen = 1;
    f->guest_name = dupe(W.fds[i].guest_name);
    f->real_root = dupe(W.fds[i].real_root);
    put_str(m, realloc_fn, list + k * 12 + 4, W.fds[i].guest_name);
    put_u32(area(m, list + k * 12, 4), (uint32_t)h);
    k++;
  }
  char *p = area(m, ret, 8);
  put_u32(p, (uint32_t)list);
  put_u32(p + 4, (uint32_t)n);
}

static int fs_type(mode_t mode) {
  if (S_ISBLK(mode)) return 1;
  if (S_ISCHR(mode)) return 2;
  if (S_ISDIR(mode)) return 3;
  if (S_ISFIFO(mode)) return 4;
  if (S_ISLNK(mode)) return 5;
  if (S_ISREG(mode)) return 6;
  if (S_ISSOCK(mode)) return 7;
  return 0;
}

// `result<own<stream>, error-code>` at eight: the handle at four.
static void handle_result(TsWasmMemory *m, int32_t ret, int32_t h) {
  char *p = area(m, ret, 8);
  p[0] = 0;
  p[1] = 0;
  p[2] = 0;
  p[3] = 0;
  put_u32(p + 4, (uint32_t)h);
}

void ts_wasi2_fs_descriptor_read_via_stream(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t offset, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  if (f->is_dir) {
    fail_at(m, ret, 8, 4, fs_code(EISDIR));
    return;
  }
  handle_result(m, ret, stream_new(R_IN, f->host, 0, 1, offset, 0, NULL));
}

void ts_wasi2_fs_descriptor_write_via_stream(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t offset, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  if (f->is_dir) {
    fail_at(m, ret, 8, 4, fs_code(EISDIR));
    return;
  }
  handle_result(m, ret, stream_new(R_OUT, f->host, 0, 1, offset, 0, NULL));
}

void ts_wasi2_fs_descriptor_append_via_stream(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  if (f->is_dir) {
    fail_at(m, ret, 8, 4, fs_code(EISDIR));
    return;
  }
  handle_result(m, ret, stream_new(R_OUT, f->host, 0, 0, 0, 1, NULL));
}

void ts_wasi2_fs_descriptor_advise(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t offset, int64_t len, int32_t advice, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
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
    fail_at(m, ret, 2, 1, fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_sync_data(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
#if defined(__APPLE__)
  int rc = fsync(f->host);
#else
  int rc = fdatasync(f->host);
#endif
  if (rc != 0 && errno != EINVAL) {
    fail_at(m, ret, 2, 1, fs_code(errno));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_sync(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  if (fsync(f->host) != 0 && errno != EINVAL) {
    fail_at(m, ret, 2, 1, fs_code(errno));
    return;
  }
  ok_unit(m, ret);
}

// `result<descriptor-flags, error-code>`: two bytes, the flags at one.
void ts_wasi2_fs_descriptor_get_flags(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  int fl = fcntl(f->host, F_GETFL);
  if (fl < 0) {
    fail_at(m, ret, 2, 1, fs_code(errno));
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
  char *p = area(m, ret, 2);
  p[0] = 0;
  p[1] = (char)flags;
}

void ts_wasi2_fs_descriptor_get_type(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  struct stat st;
  if (fstat(f->host, &st) != 0) {
    fail_at(m, ret, 2, 1, fs_code(errno));
    return;
  }
  char *p = area(m, ret, 2);
  p[0] = 0;
  p[1] = (char)fs_type(st.st_mode);
}

void ts_wasi2_fs_descriptor_set_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t size, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  if (ftruncate(f->host, (off_t)size) != 0) {
    fail_at(m, ret, 2, 1, fs_code(errno));
    return;
  }
  ok_unit(m, ret);
}

// A `new-timestamp` as its three flat words: no-change, now, or a datetime.
static void new_timestamp(struct timespec *ts, int32_t tag, int64_t secs, int32_t nanos) {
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

void ts_wasi2_fs_descriptor_set_times(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t at, int64_t as, int32_t an, int32_t mt, int64_t ms, int32_t mn, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  struct timespec ts[2];
  new_timestamp(&ts[0], at, as, an);
  new_timestamp(&ts[1], mt, ms, mn);
  if (futimens(f->host, ts) != 0) {
    fail_at(m, ret, 2, 1, fs_code(errno));
    return;
  }
  ok_unit(m, ret);
}

// `result<tuple<list<u8>, bool>, error-code>`, sixteen bytes: the list at
// four and the end-of-file flag at twelve.
void ts_wasi2_fs_descriptor_read(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t len, int64_t offset, int32_t ret) {
  WasiFd *f = desc(h);
  if (f->is_dir) {
    fail_at(m, ret, 16, 4, fs_code(EISDIR));
    return;
  }
  if (len > STREAM_CHUNK) len = STREAM_CHUNK;
  char *buf = scratch();
  ssize_t got;
  do { got = pread(f->host, buf, (size_t)len, (off_t)offset); } while (got < 0 && errno == EINTR);
  if (got < 0) {
    fail_at(m, ret, 16, 4, fs_code(errno));
    return;
  }
  int32_t list = galloc(m, realloc_fn, 1, got);
  if (got) memcpy(area(m, list, got), buf, (size_t)got);
  char *p = area(m, ret, 16);
  memset(p, 0, 16);
  put_u32(p + 4, (uint32_t)list);
  put_u32(p + 8, (uint32_t)got);
  p[12] = got == 0 && len > 0;
}

void ts_wasi2_fs_descriptor_write(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t buf, int32_t len, int64_t offset, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  const char *p = area(m, buf, len);
  ssize_t put;
  do { put = pwrite(f->host, p, (size_t)len, (off_t)offset); } while (put < 0 && errno == EINTR);
  if (put < 0) {
    fail_at(m, ret, 16, 8, fs_code(errno));
    return;
  }
  char *o = area(m, ret, 16);
  memset(o, 0, 16);
  put_u64(o + 8, (uint64_t)put);
}

void ts_wasi2_fs_descriptor_read_directory(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  int fd = dup(f->host);
  if (fd < 0) {
    fail_at(m, ret, 8, 4, fs_code(errno));
    return;
  }
  DIR *d = fdopendir(fd);
  if (!d) {
    int e = errno;
    close(fd);
    fail_at(m, ret, 8, 4, fs_code(e));
    return;
  }
  rewinddir(d);
  int32_t s = res_new(R_DIRSTREAM);
  P2.r[s].u.dir = d;
  handle_result(m, ret, s);
}

// `result<option<directory-entry>, error-code>`, twenty bytes: the option
// at four, the type at eight and the name at twelve. The two entries a
// directory names itself by are left out, as wasmtime leaves them out; the
// guest's libc puts them back.
void ts_wasi2_fs_directory_entry_stream_read_directory_entry(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  Res *r = res_get(h, R_DIRSTREAM);
  struct dirent *e;
  for (;;) {
    errno = 0;
    e = readdir(r->u.dir);
    if (!e) {
      if (errno) {
        fail_at(m, ret, 20, 4, fs_code(errno));
        return;
      }
      char *p = area(m, ret, 20);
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
    if (fstatat(dirfd(r->u.dir), e->d_name, &st, AT_SYMLINK_NOFOLLOW) == 0) t = fs_type(st.st_mode);
  }
  char name[256];
  size_t nl = strlen(e->d_name);
  if (nl >= sizeof name) nl = sizeof name - 1;
  memcpy(name, e->d_name, nl);
  name[nl] = 0;
  put_bytes(m, realloc_fn, ret + 12, name, (int64_t)nl);
  char *p = area(m, ret, 20);
  p[0] = 0;
  p[4] = 1;
  p[8] = (char)t;
}

void ts_wasi2_fs_directory_entry_stream_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  Res *r = res_get(h, R_DIRSTREAM);
  closedir(r->u.dir);
  res_free(h);
}

void ts_wasi2_fs_descriptor_create_directory_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  WasiFd *dir = desc(h);
  char rel[WASI_PATH_MAX];
  int e = desc_path(m, dir, path, len, rel, sizeof rel);
  if (!e && mkdirat(dir->host, rel, 0755) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

// `result<descriptor-stat, error-code>`, 104 bytes: the stat at eight, which
// is the type at zero, the link count at eight, the size at sixteen and
// three optional datetimes at twenty-four, forty-eight and seventy-two.
static void stat_write(TsWasmMemory *m, int32_t ret, const struct stat *st) {
  char *p = area(m, ret, 104);
  memset(p, 0, 104);
  char *s = p + 8;
  s[0] = (char)fs_type(st->st_mode);
  put_u64(s + 8, (uint64_t)st->st_nlink);
  put_u64(s + 16, (uint64_t)st->st_size);
#if defined(__APPLE__)
  struct timespec a = st->st_atimespec, mt = st->st_mtimespec, c = st->st_ctimespec;
#else
  struct timespec a = st->st_atim, mt = st->st_mtim, c = st->st_ctim;
#endif
  s[24] = 1;
  datetime_write(s + 32, &a);
  s[48] = 1;
  datetime_write(s + 56, &mt);
  s[72] = 1;
  datetime_write(s + 80, &c);
}

void ts_wasi2_fs_descriptor_stat(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  struct stat st;
  if (fstat(f->host, &st) != 0) {
    fail_at(m, ret, 104, 8, fs_code(errno));
    return;
  }
  stat_write(m, ret, &st);
}

void ts_wasi2_fs_descriptor_stat_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t flags, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  WasiFd *dir = desc(h);
  char rel[WASI_PATH_MAX];
  int e = desc_path(m, dir, path, len, rel, sizeof rel);
  struct stat st;
  if (!e && fstatat(dir->host, rel, &st, (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 104, 8, fs_code(e));
    return;
  }
  stat_write(m, ret, &st);
}

void ts_wasi2_fs_descriptor_set_times_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t flags, int32_t path, int32_t len, int32_t at, int64_t as, int32_t an, int32_t mt, int64_t ms, int32_t mn, int32_t ret) {
  (void)realloc_fn;
  WasiFd *dir = desc(h);
  char rel[WASI_PATH_MAX];
  int e = desc_path(m, dir, path, len, rel, sizeof rel);
  struct timespec ts[2];
  new_timestamp(&ts[0], at, as, an);
  new_timestamp(&ts[1], mt, ms, mn);
  if (!e && utimensat(dir->host, rel, ts, (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_link_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t flags, int32_t old_path, int32_t old_len, int32_t to, int32_t new_path, int32_t new_len, int32_t ret) {
  (void)realloc_fn;
  WasiFd *a = desc(h);
  WasiFd *b = desc(to);
  char from[WASI_PATH_MAX];
  char dest[WASI_PATH_MAX];
  int e = desc_path(m, a, old_path, old_len, from, sizeof from);
  if (!e) e = desc_path(m, b, new_path, new_len, dest, sizeof dest);
  if (!e && linkat(a->host, from, b->host, dest, (flags & 1) ? AT_SYMLINK_FOLLOW : 0) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

// The open flags and the descriptor flags, as the two flag words carry
// them: create, directory, exclusive and truncate in the first; read,
// write and the three sync flags in the second.
void ts_wasi2_fs_descriptor_open_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t path_flags, int32_t path, int32_t len, int32_t oflags, int32_t dflags, int32_t ret) {
  (void)realloc_fn;
  WasiFd *dir = desc(h);
  char rel[WASI_PATH_MAX];
  int e = desc_path(m, dir, path, len, rel, sizeof rel);
  if (e) {
    fail_at(m, ret, 8, 4, fs_code(e));
    return;
  }
  int flags = O_CLOEXEC;
  if (oflags & 1) flags |= O_CREAT;
  if (oflags & 2) flags |= O_DIRECTORY;
  if (oflags & 4) flags |= O_EXCL;
  if (oflags & 8) flags |= O_TRUNC;
  if (!(path_flags & 1)) flags |= O_NOFOLLOW;
  int wants_read = (dflags & 1) != 0;
  int wants_write = (dflags & 2) != 0;
  if (wants_read && wants_write) flags |= O_RDWR;
  else if (wants_write) flags |= O_WRONLY;
  else flags |= O_RDONLY;
#ifdef O_SYNC
  if (dflags & 4) flags |= O_SYNC;
  if (dflags & 16) flags |= O_SYNC;
#endif
#ifdef O_DSYNC
  if (dflags & 8) flags |= O_DSYNC;
#endif
  if (oflags & 2) flags = (flags & ~(O_RDWR | O_WRONLY)) | O_RDONLY;
  int host = openat(dir->host, rel, flags, 0644);
  if (host < 0) {
    fail_at(m, ret, 8, 4, fs_code(errno));
    return;
  }
  struct stat st;
  int is_dir = fstat(host, &st) == 0 && S_ISDIR(st.st_mode);
  handle_result(m, ret, desc_new(host, is_dir));
}

void ts_wasi2_fs_descriptor_readlink_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  WasiFd *dir = desc(h);
  char rel[WASI_PATH_MAX];
  int e = desc_path(m, dir, path, len, rel, sizeof rel);
  char target[WASI_PATH_MAX];
  ssize_t got = -1;
  if (!e) {
    got = readlinkat(dir->host, rel, target, sizeof target - 1);
    if (got < 0) e = errno;
  }
  if (e) {
    fail_at(m, ret, 12, 4, fs_code(e));
    return;
  }
  put_bytes(m, realloc_fn, ret + 4, target, got);
  char *p = area(m, ret, 12);
  p[0] = 0;
}

void ts_wasi2_fs_descriptor_remove_directory_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  WasiFd *dir = desc(h);
  char rel[WASI_PATH_MAX];
  int e = desc_path(m, dir, path, len, rel, sizeof rel);
  if (!e && unlinkat(dir->host, rel, AT_REMOVEDIR) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_rename_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t old_path, int32_t old_len, int32_t to, int32_t new_path, int32_t new_len, int32_t ret) {
  (void)realloc_fn;
  WasiFd *a = desc(h);
  WasiFd *b = desc(to);
  char from[WASI_PATH_MAX];
  char dest[WASI_PATH_MAX];
  int e = desc_path(m, a, old_path, old_len, from, sizeof from);
  if (!e) e = desc_path(m, b, new_path, new_len, dest, sizeof dest);
  if (!e && renameat(a->host, from, b->host, dest) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_symlink_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t old_path, int32_t old_len, int32_t new_path, int32_t new_len, int32_t ret) {
  (void)realloc_fn;
  WasiFd *dir = desc(h);
  char rel[WASI_PATH_MAX];
  int e = desc_path(m, dir, new_path, new_len, rel, sizeof rel);
  const char *t = area(m, old_path, old_len);
  char target[WASI_PATH_MAX];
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
    fail_at(m, ret, 2, 1, fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_fs_descriptor_unlink_file_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  WasiFd *dir = desc(h);
  char rel[WASI_PATH_MAX];
  int e = desc_path(m, dir, path, len, rel, sizeof rel);
  if (!e && unlinkat(dir->host, rel, 0) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 2, 1, fs_code(e));
    return;
  }
  ok_unit(m, ret);
}

int32_t ts_wasi2_fs_descriptor_is_same_object(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t a, int32_t b) {
  (void)m;
  (void)realloc_fn;
  WasiFd *x = desc(a);
  WasiFd *y = desc(b);
  struct stat sa, sb;
  if (fstat(x->host, &sa) != 0 || fstat(y->host, &sb) != 0) return 0;
  return sa.st_dev == sb.st_dev && sa.st_ino == sb.st_ino;
}

// `result<metadata-hash-value, error-code>`, twenty-four bytes: the two
// words at eight and sixteen. The inode is the lower word, which is what
// the guest's libc reports as `st_ino`, and the device the upper.
static void hash_write(TsWasmMemory *m, int32_t ret, const struct stat *st) {
  char *p = area(m, ret, 24);
  memset(p, 0, 24);
  put_u64(p + 8, (uint64_t)st->st_ino);
  put_u64(p + 16, (uint64_t)st->st_dev);
}

void ts_wasi2_fs_descriptor_metadata_hash(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  WasiFd *f = desc(h);
  struct stat st;
  if (fstat(f->host, &st) != 0) {
    fail_at(m, ret, 24, 8, fs_code(errno));
    return;
  }
  hash_write(m, ret, &st);
}

void ts_wasi2_fs_descriptor_metadata_hash_at(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t flags, int32_t path, int32_t len, int32_t ret) {
  (void)realloc_fn;
  WasiFd *dir = desc(h);
  char rel[WASI_PATH_MAX];
  int e = desc_path(m, dir, path, len, rel, sizeof rel);
  struct stat st;
  if (!e && fstatat(dir->host, rel, &st, (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW) != 0) e = errno;
  if (e) {
    fail_at(m, ret, 24, 8, fs_code(e));
    return;
  }
  hash_write(m, ret, &st);
}

void ts_wasi2_fs_descriptor_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  WasiFd *f = desc(h);
  if (f->dir) closedir(f->dir);
  else if (f->host >= 0) close(f->host);
  free(f->guest_name);
  free(f->real_root);
  res_free(h);
}

// --------------------------------------------------------------- sockets

int32_t ts_wasi2_instance_network_instance_network(TsWasmMemory *m, TsWasi2Realloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return res_new(R_NETWORK);
}

void ts_wasi2_network_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  res_get(h, R_NETWORK);
  res_free(h);
}

static Sock *tcp(int32_t h) { return res_get(h, R_TCP)->u.sock; }
static Sock *udp(int32_t h) { return res_get(h, R_UDP)->u.sock; }

// `result<own<socket>, error-code>` at eight. A v6 socket is v6 only, as
// the interface says every one is.
static void create_socket(TsWasmMemory *m, int32_t family, int type, int kind, int32_t ret) {
  int af = family == 1 ? AF_INET6 : AF_INET;
  if (family != 0 && family != 1) {
    fail_at(m, ret, 8, 4, NET_INVALID);
    return;
  }
  int fd = socket(af, type | SOCK_NONBLOCK | SOCK_CLOEXEC, 0);
  if (fd < 0) {
    fail_at(m, ret, 8, 4, net_code(errno));
    return;
  }
  if (af == AF_INET6) {
    int one = 1;
    setsockopt(fd, IPPROTO_IPV6, IPV6_V6ONLY, &one, sizeof one);
  }
  int32_t h = res_new(kind);
  P2.r[h].u.sock = sock_new(fd, af);
  handle_result(m, ret, h);
}

void ts_wasi2_tcp_create_socket(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t family, int32_t ret) {
  (void)realloc_fn;
  create_socket(m, family, SOCK_STREAM, R_TCP, ret);
}

void ts_wasi2_udp_create_socket(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t family, int32_t ret) {
  (void)realloc_fn;
  create_socket(m, family, SOCK_DGRAM, R_UDP, ret);
}

// `start-bind` for either kind: the address must be the socket's family.
static void start_bind(TsWasmMemory *m, Sock *s, int32_t net, const int32_t *a, int32_t ret) {
  res_get(net, R_NETWORK);
  if (s->state != S_NEW) {
    fail_at(m, ret, 2, 1, NET_INVALID_STATE);
    return;
  }
  TsSockAddr sa;
  socklen_t len;
  if (addr_from_flat(a, &sa, &len) != s->family) {
    fail_at(m, ret, 2, 1, NET_INVALID);
    return;
  }
  int one = 1;
  setsockopt(s->fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
  if (bind(s->fd, &sa.sa, len) != 0) {
    int e = errno;
    fail_at(m, ret, 2, 1, net_code(e == EAFNOSUPPORT ? EINVAL : e));
    return;
  }
  s->op = OP_BIND;
  s->state = S_BOUND;
  ok_unit(m, ret);
}

static void finish_op(TsWasmMemory *m, Sock *s, int op, int32_t ret) {
  if (s->op != op) {
    fail_at(m, ret, 2, 1, NET_NOT_IN_PROGRESS);
    return;
  }
  s->op = OP_NONE;
  ok_unit(m, ret);
}

void ts_wasi2_tcp_start_bind(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t net, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  start_bind(m, tcp(h), net, a, ret);
}

void ts_wasi2_tcp_finish_bind(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  finish_op(m, tcp(h), OP_BIND, ret);
}

void ts_wasi2_tcp_start_connect(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t net, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  Sock *s = tcp(h);
  res_get(net, R_NETWORK);
  if (s->state != S_NEW && s->state != S_BOUND) {
    fail_at(m, ret, 2, 1, NET_INVALID_STATE);
    return;
  }
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  TsSockAddr sa;
  socklen_t len;
  if (addr_from_flat(a, &sa, &len) != s->family) {
    fail_at(m, ret, 2, 1, NET_INVALID);
    return;
  }
  int rc;
  do { rc = connect(s->fd, &sa.sa, len); } while (rc < 0 && errno == EINTR);
  if (rc < 0 && errno != EINPROGRESS) {
    fail_at(m, ret, 2, 1, net_code(errno));
    return;
  }
  s->state = S_CONNECTING;
  s->op = OP_CONNECT;
  ok_unit(m, ret);
}

// `result<tuple<own<input-stream>, own<output-stream>>, error-code>`, twelve
// bytes: the two handles at four and eight.
static void streams_of(TsWasmMemory *m, int32_t ret, Sock *s) {
  int32_t in = stream_new(R_IN, s->fd, 0, 0, 0, 0, s);
  int32_t out = stream_new(R_OUT, s->fd, 0, 0, 0, 0, s);
  char *p = area(m, ret, 12);
  memset(p, 0, 12);
  put_u32(p + 4, (uint32_t)in);
  put_u32(p + 8, (uint32_t)out);
}

void ts_wasi2_tcp_finish_connect(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Sock *s = tcp(h);
  if (s->op != OP_CONNECT) {
    fail_at(m, ret, 12, 4, NET_NOT_IN_PROGRESS);
    return;
  }
  if (!fd_ready(s->fd, POLLOUT, 0)) {
    fail_at(m, ret, 12, 4, NET_WOULD_BLOCK);
    return;
  }
  int err = 0;
  socklen_t elen = sizeof err;
  getsockopt(s->fd, SOL_SOCKET, SO_ERROR, &err, &elen);
  s->op = OP_NONE;
  if (err) {
    s->state = S_FAILED;
    fail_at(m, ret, 12, 4, net_code(err));
    return;
  }
  s->state = S_CONNECTED;
  streams_of(m, ret, s);
}

void ts_wasi2_tcp_start_listen(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Sock *s = tcp(h);
  if (s->state != S_BOUND && s->state != S_NEW) {
    fail_at(m, ret, 2, 1, NET_INVALID_STATE);
    return;
  }
  if (listen(s->fd, s->backlog) != 0) {
    fail_at(m, ret, 2, 1, net_code(errno));
    return;
  }
  s->state = S_LISTENING;
  s->op = OP_LISTEN;
  ok_unit(m, ret);
}

void ts_wasi2_tcp_finish_listen(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  finish_op(m, tcp(h), OP_LISTEN, ret);
}

// `result<tuple<own<tcp-socket>, own<input-stream>, own<output-stream>>,
// error-code>`, sixteen bytes: the three handles at four, eight and twelve.
void ts_wasi2_tcp_accept(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Sock *s = tcp(h);
  if (s->state != S_LISTENING) {
    fail_at(m, ret, 16, 4, NET_INVALID_STATE);
    return;
  }
  int fd;
  do { fd = accept(s->fd, NULL, NULL); } while (fd < 0 && errno == EINTR);
  if (fd >= 0) {
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
    fcntl(fd, F_SETFD, FD_CLOEXEC);
  }
  if (fd < 0) {
    int e = errno;
    if (e == EAGAIN) {
      fail_at(m, ret, 16, 4, NET_WOULD_BLOCK);
      return;
    }
    // Linux hands a connection's own early failure to `accept`; every
    // other system reports it as an aborted connection.
    switch (e) {
      case ECONNRESET: case ENETRESET: case EHOSTUNREACH: case EHOSTDOWN: case ENETDOWN:
      case ENETUNREACH: case EPROTO: case ENOPROTOOPT: case EOPNOTSUPP:
        e = ECONNABORTED;
        break;
      default: break;
    }
    fail_at(m, ret, 16, 4, net_code(e));
    return;
  }
  Sock *c = sock_new(fd, s->family);
  c->state = S_CONNECTED;
  int32_t ch = res_new(R_TCP);
  P2.r[ch].u.sock = c;
  int32_t in = stream_new(R_IN, fd, 0, 0, 0, 0, c);
  int32_t out = stream_new(R_OUT, fd, 0, 0, 0, 0, c);
  char *p = area(m, ret, 16);
  memset(p, 0, 16);
  put_u32(p + 4, (uint32_t)ch);
  put_u32(p + 8, (uint32_t)in);
  put_u32(p + 12, (uint32_t)out);
}

// `result<ip-socket-address, error-code>`, thirty-six bytes: the address
// at four.
static void addr_result(TsWasmMemory *m, int32_t ret, Sock *s, int peer) {
  TsSockAddr sa;
  socklen_t len = sizeof sa;
  memset(&sa, 0, sizeof sa);
  int rc = peer ? getpeername(s->fd, &sa.sa, &len) : getsockname(s->fd, &sa.sa, &len);
  if (rc != 0) {
    fail_at(m, ret, 36, 4, net_code(errno));
    return;
  }
  char *p = area(m, ret, 36);
  p[0] = 0;
  addr_write(p + 4, &sa);
}

void ts_wasi2_tcp_local_address(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Sock *s = tcp(h);
  if (s->state == S_NEW) {
    fail_at(m, ret, 36, 4, NET_INVALID_STATE);
    return;
  }
  addr_result(m, ret, s, 0);
}

void ts_wasi2_tcp_remote_address(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Sock *s = tcp(h);
  if (s->state != S_CONNECTED) {
    fail_at(m, ret, 36, 4, NET_INVALID_STATE);
    return;
  }
  addr_result(m, ret, s, 1);
}

int32_t ts_wasi2_tcp_is_listening(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return tcp(h)->state == S_LISTENING;
}

int32_t ts_wasi2_tcp_address_family(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return tcp(h)->family == AF_INET6;
}

void ts_wasi2_tcp_set_listen_backlog_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  Sock *s = tcp(h);
  if (value <= 0) {
    fail_at(m, ret, 2, 1, NET_INVALID);
    return;
  }
  s->backlog = value > INT32_MAX ? INT32_MAX : (int)value;
  if (s->state == S_LISTENING && listen(s->fd, s->backlog) != 0) {
    fail_at(m, ret, 2, 1, net_code(errno));
    return;
  }
  ok_unit(m, ret);
}

// A socket option read as a `result<T, error-code>` whose payload is
// `width` bytes wide at `at`.
static void sockopt_get(TsWasmMemory *m, int32_t ret, Sock *s, int level, int name, int64_t at, int width, int64_t scale) {
  int v = 0;
  socklen_t len = sizeof v;
  if (getsockopt(s->fd, level, name, &v, &len) != 0) {
    fail_at(m, ret, at + width, at, net_code(errno));
    return;
  }
  char *p = area(m, ret, at + width);
  memset(p, 0, (size_t)(at + width));
  int64_t val = (int64_t)v * scale;
  switch (width) {
    case 1: p[at] = (char)val; break;
    case 4: put_u32(p + at, (uint32_t)val); break;
    default: put_u64(p + at, (uint64_t)val); break;
  }
}

static void sockopt_set(TsWasmMemory *m, int32_t ret, Sock *s, int level, int name, int64_t v) {
  int val = v > INT32_MAX ? INT32_MAX : (int)v;
  if (setsockopt(s->fd, level, name, &val, sizeof val) != 0) {
    fail_at(m, ret, 2, 1, net_code(errno));
    return;
  }
  ok_unit(m, ret);
}

#ifdef TCP_KEEPIDLE
#define TS_TCP_KEEPIDLE TCP_KEEPIDLE
#else
#define TS_TCP_KEEPIDLE TCP_KEEPALIVE
#endif

// Keep-alive times cross as nanoseconds and the option takes seconds, so
// a value is rounded up to the second and never to zero.
static int64_t to_seconds(int64_t ns) {
  int64_t s = (ns + 999999999) / 1000000000;
  return s < 1 ? 1 : s;
}

void ts_wasi2_tcp_keep_alive_enabled(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Sock *s = tcp(h);
  int v = 0;
  socklen_t len = sizeof v;
  if (getsockopt(s->fd, SOL_SOCKET, SO_KEEPALIVE, &v, &len) != 0) {
    fail_at(m, ret, 2, 1, net_code(errno));
    return;
  }
  char *p = area(m, ret, 2);
  p[0] = 0;
  p[1] = v != 0;
}

void ts_wasi2_tcp_set_keep_alive_enabled(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  sockopt_set(m, ret, tcp(h), SOL_SOCKET, SO_KEEPALIVE, value != 0);
}

void ts_wasi2_tcp_keep_alive_idle_time(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  sockopt_get(m, ret, tcp(h), IPPROTO_TCP, TS_TCP_KEEPIDLE, 8, 8, 1000000000);
}

void ts_wasi2_tcp_set_keep_alive_idle_time(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  if (value <= 0) {
    fail_at(m, ret, 2, 1, NET_INVALID);
    return;
  }
  sockopt_set(m, ret, tcp(h), IPPROTO_TCP, TS_TCP_KEEPIDLE, to_seconds(value));
}

void ts_wasi2_tcp_keep_alive_interval(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  sockopt_get(m, ret, tcp(h), IPPROTO_TCP, TCP_KEEPINTVL, 8, 8, 1000000000);
}

void ts_wasi2_tcp_set_keep_alive_interval(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  if (value <= 0) {
    fail_at(m, ret, 2, 1, NET_INVALID);
    return;
  }
  sockopt_set(m, ret, tcp(h), IPPROTO_TCP, TCP_KEEPINTVL, to_seconds(value));
}

void ts_wasi2_tcp_keep_alive_count(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  sockopt_get(m, ret, tcp(h), IPPROTO_TCP, TCP_KEEPCNT, 4, 4, 1);
}

void ts_wasi2_tcp_set_keep_alive_count(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  if (value <= 0) {
    fail_at(m, ret, 2, 1, NET_INVALID);
    return;
  }
  sockopt_set(m, ret, tcp(h), IPPROTO_TCP, TCP_KEEPCNT, value);
}

static void hop_limit_get(TsWasmMemory *m, int32_t ret, Sock *s) {
  if (s->family == AF_INET6) sockopt_get(m, ret, s, IPPROTO_IPV6, IPV6_UNICAST_HOPS, 1, 1, 1);
  else sockopt_get(m, ret, s, IPPROTO_IP, IP_TTL, 1, 1, 1);
}

static void hop_limit_set(TsWasmMemory *m, int32_t ret, Sock *s, int32_t value) {
  if (value <= 0 || value > 255) {
    fail_at(m, ret, 2, 1, NET_INVALID);
    return;
  }
  if (s->family == AF_INET6) sockopt_set(m, ret, s, IPPROTO_IPV6, IPV6_UNICAST_HOPS, value);
  else sockopt_set(m, ret, s, IPPROTO_IP, IP_TTL, value);
}

void ts_wasi2_tcp_hop_limit(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  hop_limit_get(m, ret, tcp(h));
}

void ts_wasi2_tcp_set_hop_limit(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  hop_limit_set(m, ret, tcp(h), value);
}

// Linux reports a buffer at twice what was asked, and the interface asks
// for what was asked.
#if defined(__linux__)
#define BUF_SCALE 2
#else
#define BUF_SCALE 1
#endif

static void buffer_get(TsWasmMemory *m, int32_t ret, Sock *s, int name) {
  int v = 0;
  socklen_t len = sizeof v;
  if (getsockopt(s->fd, SOL_SOCKET, name, &v, &len) != 0) {
    fail_at(m, ret, 16, 8, net_code(errno));
    return;
  }
  char *p = area(m, ret, 16);
  memset(p, 0, 16);
  put_u64(p + 8, (uint64_t)(v / BUF_SCALE));
}

static void buffer_set(TsWasmMemory *m, int32_t ret, Sock *s, int name, int64_t value) {
  if (value <= 0) {
    fail_at(m, ret, 2, 1, NET_INVALID);
    return;
  }
  sockopt_set(m, ret, s, SOL_SOCKET, name, value);
}

void ts_wasi2_tcp_receive_buffer_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get(m, ret, tcp(h), SO_RCVBUF);
}

void ts_wasi2_tcp_set_receive_buffer_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  buffer_set(m, ret, tcp(h), SO_RCVBUF, value);
}

void ts_wasi2_tcp_send_buffer_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get(m, ret, tcp(h), SO_SNDBUF);
}

void ts_wasi2_tcp_set_send_buffer_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  buffer_set(m, ret, tcp(h), SO_SNDBUF, value);
}

static int32_t sock_pollable(Sock *s) {
  int32_t h = res_new(R_POLLABLE);
  P2.r[h].u.poll.what = P_SOCK;
  P2.r[h].u.poll.sock = s;
  sock_ref(s);
  return h;
}

int32_t ts_wasi2_tcp_subscribe(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return sock_pollable(tcp(h));
}

void ts_wasi2_tcp_shutdown(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t how, int32_t ret) {
  (void)realloc_fn;
  Sock *s = tcp(h);
  if (s->state != S_CONNECTED) {
    fail_at(m, ret, 2, 1, NET_INVALID_STATE);
    return;
  }
  int sh = how == 0 ? SHUT_RD : how == 1 ? SHUT_WR : SHUT_RDWR;
  if (shutdown(s->fd, sh) != 0 && errno != ENOTCONN) {
    fail_at(m, ret, 2, 1, net_code(errno));
    return;
  }
  ok_unit(m, ret);
}

void ts_wasi2_tcp_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  Sock *s = tcp(h);
  sock_unref(s);
  res_free(h);
}

// ------------------------------------------------------------------- UDP

void ts_wasi2_udp_start_bind(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t net, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
  start_bind(m, udp(h), net, a, ret);
}

void ts_wasi2_udp_finish_bind(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  finish_op(m, udp(h), OP_BIND, ret);
}

// `stream(remote?)`: the socket is associated with the address, or
// dissociated, and a pair of datagram streams over it answered.
void ts_wasi2_udp_stream(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t some, int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5, int32_t a6, int32_t a7, int32_t a8, int32_t a9, int32_t a10, int32_t a11, int32_t ret) {
  (void)realloc_fn;
  Sock *s = udp(h);
  if (s->state != S_BOUND && s->state != S_CONNECTED) {
    fail_at(m, ret, 12, 4, NET_INVALID_STATE);
    return;
  }
  if (some) {
    int32_t a[12] = { a0, a1, a2, a3, a4, a5, a6, a7, a8, a9, a10, a11 };
    TsSockAddr sa;
    socklen_t len;
    if (addr_from_flat(a, &sa, &len) != s->family) {
      fail_at(m, ret, 12, 4, NET_INVALID);
      return;
    }
    int rc = connect(s->fd, &sa.sa, len);
    if (rc != 0 && errno == EINVAL) {
      // Linux does not move an association to a new route on its own;
      // dissolving the old one first is what does.
      struct sockaddr none;
      memset(&none, 0, sizeof none);
      none.sa_family = AF_UNSPEC;
      connect(s->fd, &none, sizeof none);
      rc = connect(s->fd, &sa.sa, len);
    }
    if (rc != 0 && errno != EINPROGRESS) {
      fail_at(m, ret, 12, 4, net_code(errno == EAFNOSUPPORT ? EINVAL : errno));
      return;
    }
    s->has_remote = 1;
    s->state = S_CONNECTED;
  } else if (s->has_remote) {
    struct sockaddr none;
    memset(&none, 0, sizeof none);
    none.sa_family = AF_UNSPEC;
    connect(s->fd, &none, sizeof none);
    s->has_remote = 0;
    s->state = S_BOUND;
  }
  int32_t in = stream_new(R_DGRAM_IN, s->fd, 0, 0, 0, 0, s);
  int32_t out = stream_new(R_DGRAM_OUT, s->fd, 0, 0, 0, 0, s);
  char *p = area(m, ret, 12);
  memset(p, 0, 12);
  put_u32(p + 4, (uint32_t)in);
  put_u32(p + 8, (uint32_t)out);
}

void ts_wasi2_udp_local_address(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Sock *s = udp(h);
  if (s->state == S_NEW) {
    fail_at(m, ret, 36, 4, NET_INVALID_STATE);
    return;
  }
  addr_result(m, ret, s, 0);
}

void ts_wasi2_udp_remote_address(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Sock *s = udp(h);
  if (!s->has_remote) {
    fail_at(m, ret, 36, 4, NET_INVALID_STATE);
    return;
  }
  addr_result(m, ret, s, 1);
}

int32_t ts_wasi2_udp_address_family(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return udp(h)->family == AF_INET6;
}

void ts_wasi2_udp_unicast_hop_limit(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  hop_limit_get(m, ret, udp(h));
}

void ts_wasi2_udp_set_unicast_hop_limit(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t value, int32_t ret) {
  (void)realloc_fn;
  hop_limit_set(m, ret, udp(h), value);
}

void ts_wasi2_udp_receive_buffer_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get(m, ret, udp(h), SO_RCVBUF);
}

void ts_wasi2_udp_set_receive_buffer_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  buffer_set(m, ret, udp(h), SO_RCVBUF, value);
}

void ts_wasi2_udp_send_buffer_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  buffer_get(m, ret, udp(h), SO_SNDBUF);
}

void ts_wasi2_udp_set_send_buffer_size(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t value, int32_t ret) {
  (void)realloc_fn;
  buffer_set(m, ret, udp(h), SO_SNDBUF, value);
}

int32_t ts_wasi2_udp_subscribe(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  udp(h);
  int32_t p = res_new(R_POLLABLE);
  P2.r[p].u.poll.what = P_READY;
  return p;
}

void ts_wasi2_udp_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  sock_unref(udp(h));
  res_free(h);
}

#define MAX_DATAGRAMS 64

// `result<list<incoming-datagram>, error-code>`, twelve bytes with the list
// at four. An `incoming-datagram` is forty bytes: the bytes at zero and the
// sender at eight.
void ts_wasi2_udp_incoming_datagram_stream_receive(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int64_t max, int32_t ret) {
  Res *r = res_get(h, R_DGRAM_IN);
  Stream *st = &r->u.stream;
  if (max > MAX_DATAGRAMS) max = MAX_DATAGRAMS;
  struct {
    char *data;
    ssize_t len;
    TsSockAddr from;
  } got[MAX_DATAGRAMS];
  int n = 0;
  int64_t sum = 0;
  int err = 0;
  while (n < max && sum < STREAM_CHUNK) {
    char *buf = malloc(STREAM_CHUNK);
    if (!buf) trap("out of memory receiving a datagram");
    socklen_t alen = sizeof got[n].from;
    memset(&got[n].from, 0, sizeof got[n].from);
    ssize_t len;
    do { len = recvfrom(st->fd, buf, STREAM_CHUNK, 0, &got[n].from.sa, &alen); } while (len < 0 && errno == EINTR);
    if (len < 0) {
      free(buf);
      if (errno == EAGAIN) break;
      if (n > 0) break;
      err = errno;
      break;
    }
    got[n].data = buf;
    got[n].len = len;
    sum += 1 + len;
    n++;
  }
  if (err) {
    fail_at(m, ret, 12, 4, net_code(err));
    return;
  }
  int32_t list = galloc(m, realloc_fn, 4, (int64_t)n * 40);
  for (int i = 0; i < n; i++) {
    put_bytes(m, realloc_fn, list + i * 40, got[i].data, got[i].len);
    addr_write(area(m, list + i * 40 + 8, 32), &got[i].from);
    free(got[i].data);
  }
  char *p = area(m, ret, 12);
  memset(p, 0, 12);
  put_u32(p + 4, (uint32_t)list);
  put_u32(p + 8, (uint32_t)n);
}

int32_t ts_wasi2_udp_incoming_datagram_stream_subscribe(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return fd_pollable(P_FD_IN, res_get(h, R_DGRAM_IN)->u.stream.fd);
}

void ts_wasi2_udp_incoming_datagram_stream_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  stream_drop(h, R_DGRAM_IN);
}

void ts_wasi2_udp_outgoing_datagram_stream_check_send(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Res *r = res_get(h, R_DGRAM_OUT);
  char *p = area(m, ret, 16);
  memset(p, 0, 16);
  put_u64(p + 8, fd_ready(r->u.stream.fd, POLLOUT, 0) ? MAX_DATAGRAMS : 0);
}

// `send(list<outgoing-datagram>)`: each is forty-four bytes, the bytes at
// zero and an optional address at eight, whose case sits at twelve. A
// socket with an association takes no other address; one without takes
// nothing else.
void ts_wasi2_udp_outgoing_datagram_stream_send(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t list, int32_t n, int32_t ret) {
  (void)realloc_fn;
  Res *r = res_get(h, R_DGRAM_OUT);
  Stream *st = &r->u.stream;
  Sock *s = st->sock;
  int64_t sent = 0;
  for (int32_t i = 0; i < n; i++) {
    const char *d = area(m, list + i * 44, 44);
    uint32_t ptr = get_u32(d);
    uint32_t len = get_u32(d + 4);
    int some = d[8] != 0;
    TsSockAddr sa;
    socklen_t alen = 0;
    int e = 0;
    if (some) {
      int32_t a[12];
      a[0] = d[12];
      if (a[0] == 0) {
        a[1] = (int32_t)(d[16] & 0xff) | ((int32_t)(d[17] & 0xff) << 8);
        for (int k = 0; k < 4; k++) a[2 + k] = d[18 + k] & 0xff;
      } else {
        a[1] = (int32_t)(d[16] & 0xff) | ((int32_t)(d[17] & 0xff) << 8);
        a[2] = (int32_t)get_u32(d + 20);
        for (int k = 0; k < 8; k++) a[3 + k] = (int32_t)(d[24 + 2 * k] & 0xff) | ((int32_t)(d[25 + 2 * k] & 0xff) << 8);
        a[11] = (int32_t)get_u32(d + 40);
      }
      if (addr_from_flat(a, &sa, &alen) != s->family) e = EINVAL;
    } else if (!s->has_remote) {
      e = EDESTADDRREQ;
    }
    if (e) {
      if (sent > 0) break;
      fail_at(m, ret, 16, 8, net_code(e));
      return;
    }
    const char *bytes = area(m, (int32_t)ptr, len);
    ssize_t put;
    do {
      put = some ? sendto(st->fd, bytes, len, TS_SEND_FLAGS, &sa.sa, alen) : send(st->fd, bytes, len, TS_SEND_FLAGS);
    } while (put < 0 && errno == EINTR);
    if (put < 0) {
      if (errno == EAGAIN && sent > 0) break;
      fail_at(m, ret, 16, 8, net_code(errno));
      return;
    }
    sent++;
  }
  char *p = area(m, ret, 16);
  memset(p, 0, 16);
  put_u64(p + 8, (uint64_t)sent);
}

int32_t ts_wasi2_udp_outgoing_datagram_stream_subscribe(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return fd_pollable(P_FD_OUT, res_get(h, R_DGRAM_OUT)->u.stream.fd);
}

void ts_wasi2_udp_outgoing_datagram_stream_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  stream_drop(h, R_DGRAM_OUT);
}

// ---------------------------------------------------------- name lookup

// The resolver runs here, on this thread, and the stream hands its answers
// out one at a time: a component's libc blocks on the stream's pollable
// between them, which is always ready.
void ts_wasi2_ip_name_lookup_resolve_addresses(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t net, int32_t name, int32_t len, int32_t ret) {
  (void)realloc_fn;
  res_get(net, R_NETWORK);
  const char *text = area(m, name, len);
  if (len == 0 || len > 253) {
    fail_at(m, ret, 8, 4, NET_INVALID);
    return;
  }
  char host[256];
  memcpy(host, text, (size_t)len);
  host[len] = 0;
  struct addrinfo hints;
  memset(&hints, 0, sizeof hints);
  hints.ai_family = AF_UNSPEC;
  hints.ai_socktype = SOCK_STREAM;
  struct addrinfo *res = NULL;
  int rc = getaddrinfo(host, NULL, &hints, &res);
  if (rc != 0) {
    int32_t code;
    switch (rc) {
      case EAI_NONAME: code = NET_NAME_UNRESOLVABLE; break;
#ifdef EAI_NODATA
      case EAI_NODATA: code = NET_NAME_UNRESOLVABLE; break;
#endif
      case EAI_AGAIN: code = NET_TEMPORARY; break;
      default: code = NET_PERMANENT; break;
    }
    fail_at(m, ret, 8, 4, code);
    return;
  }
  int32_t h = res_new(R_RESOLVE);
  P2.r[h].u.resolve.res = res;
  P2.r[h].u.resolve.cur = res;
  handle_result(m, ret, h);
}

// `result<option<ip-address>, error-code>`, twenty-two bytes: the option at
// two, the address at four.
void ts_wasi2_ip_name_lookup_resolve_next_address(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  Res *r = res_get(h, R_RESOLVE);
  char *p = area(m, ret, 22);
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
  ip_write(p + 4, &sa);
}

int32_t ts_wasi2_ip_name_lookup_subscribe(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  res_get(h, R_RESOLVE);
  int32_t p = res_new(R_POLLABLE);
  P2.r[p].u.poll.what = P_READY;
  return p;
}

void ts_wasi2_ip_name_lookup_resolve_address_stream_drop(TsWasmMemory *m, TsWasi2Realloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  Res *r = res_get(h, R_RESOLVE);
  if (r->u.resolve.res) freeaddrinfo(r->u.resolve.res);
  res_free(h);
}
