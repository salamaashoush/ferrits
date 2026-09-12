// `wasi_snapshot_preview1`: the flat calls with an errno, over the host in
// `wasi.c`. `wasi_host.h` has the design.
//
// Every call takes the module's memory first. A WASI argument is an offset
// into linear memory and nothing in the signature says which memory, so the
// one the module owns is handed over rather than found; that is also what
// lets a program name two modules without the two sharing a file table by
// accident. An offset outside the memory is `EFAULT`, which is what this
// version has to say it with.
#include "wasi_host.h"

#include "fds.h"

#include <errno.h>
#include <fcntl.h>
#include <sched.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/uio.h>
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
    case TSI_WASI_ESCAPES: return WASI_ENOTCAPABLE;
    default: return WASI_EIO;
  }
}


enum {
  FT_UNKNOWN = 0, FT_BLOCK = 1, FT_CHAR = 2, FT_DIRECTORY = 3,
  FT_REGULAR = 4, FT_SOCK_DGRAM = 5, FT_SOCK_STREAM = 6, FT_SYMLINK = 7,
};


static int32_t read_path(TsWasmMemory *m, TsWasiDesc *dir, int32_t ptr, int32_t len, char *out,
                         size_t cap) {
  char *p = tsi_wasi_guest(m, ptr, len);
  if (!p) return WASI_EFAULT;
  return from_errno(tsi_wasi_sandbox(dir, p, (size_t)len, out, cap));
}

// ------------------------------------------------------------------- calls

int32_t ts_wasi_args_sizes_get(TsWasmMemory *m, int32_t count_out, int32_t size_out) {
  char *a = tsi_wasi_guest(m, count_out, 4);
  char *b = tsi_wasi_guest(m, size_out, 4);
  if (!a || !b) return WASI_EFAULT;
  size_t bytes = 0;
  for (int i = 0; i < tsi_wasi_host()->argc; i++) bytes += strlen(tsi_wasi_host()->argv[i]) + 1;
  tsi_wasi_put_u32(a, (uint32_t)tsi_wasi_host()->argc);
  tsi_wasi_put_u32(b, (uint32_t)bytes);
  return WASI_ESUCCESS;
}

static int32_t strings_get(TsWasmMemory *m, char **list, int n, int32_t ptrs, int32_t buf) {
  char *pv = tsi_wasi_guest(m, ptrs, (int64_t)n * 4);
  if (!pv && n) return WASI_EFAULT;
  int64_t at = buf;
  for (int i = 0; i < n; i++) {
    size_t len = strlen(list[i]) + 1;
    char *dst = tsi_wasi_guest(m, at, (int64_t)len);
    if (!dst) return WASI_EFAULT;
    memcpy(dst, list[i], len);
    tsi_wasi_put_u32(pv + (size_t)i * 4, (uint32_t)at);
    at += (int64_t)len;
  }
  return WASI_ESUCCESS;
}

int32_t ts_wasi_args_get(TsWasmMemory *m, int32_t argv, int32_t buf) {
  return strings_get(m, tsi_wasi_host()->argv, tsi_wasi_host()->argc, argv, buf);
}

int32_t ts_wasi_environ_sizes_get(TsWasmMemory *m, int32_t count_out, int32_t size_out) {
  char *a = tsi_wasi_guest(m, count_out, 4);
  char *b = tsi_wasi_guest(m, size_out, 4);
  if (!a || !b) return WASI_EFAULT;
  size_t bytes = 0;
  for (int i = 0; i < tsi_wasi_host()->envc; i++) bytes += strlen(tsi_wasi_host()->envp[i]) + 1;
  tsi_wasi_put_u32(a, (uint32_t)tsi_wasi_host()->envc);
  tsi_wasi_put_u32(b, (uint32_t)bytes);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_environ_get(TsWasmMemory *m, int32_t envp, int32_t buf) {
  return strings_get(m, tsi_wasi_host()->envp, tsi_wasi_host()->envc, envp, buf);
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
  char *p = tsi_wasi_guest(m, out, 8);
  if (!p) return WASI_EFAULT;
  int ok = 0;
  clockid_t c = host_clock(id, &ok);
  if (!ok) return WASI_EINVAL;
  struct timespec ts;
  if (clock_getres(c, &ts) != 0) return from_errno(errno);
  tsi_wasi_put_u64(p, (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_clock_time_get(TsWasmMemory *m, int32_t id, int64_t precision, int32_t out) {
  (void)precision;
  char *p = tsi_wasi_guest(m, out, 8);
  if (!p) return WASI_EFAULT;
  int ok = 0;
  clockid_t c = host_clock(id, &ok);
  if (!ok) return WASI_EINVAL;
  struct timespec ts;
  if (clock_gettime(c, &ts) != 0) return from_errno(errno);
  tsi_wasi_put_u64(p, (uint64_t)ts.tv_sec * 1000000000ull + (uint64_t)ts.tv_nsec);
  return WASI_ESUCCESS;
}

// The scatter list a read or a write is given, as the host's own `iovec`.
static int32_t iovecs(TsWasmMemory *m, int32_t at, int32_t n, struct iovec *out) {
  char *v = tsi_wasi_guest(m, at, (int64_t)n * 8);
  if (!v && n) return WASI_EFAULT;
  for (int i = 0; i < n; i++) {
    uint32_t base = tsi_wasi_get_u32(v + (size_t)i * 8);
    uint32_t len = tsi_wasi_get_u32(v + (size_t)i * 8 + 4);
    char *p = tsi_wasi_guest(m, base, len);
    if (!p && len) return WASI_EFAULT;
    out[i].iov_base = p ? p : (void *)"";
    out[i].iov_len = len;
  }
  return WASI_ESUCCESS;
}

#define WASI_MAX_IOV 64

static int32_t rw(TsWasmMemory *m, int32_t fd, int32_t at, int32_t n, int32_t out, int64_t off,
                  int positioned, int writing) {
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (n < 0 || n > WASI_MAX_IOV) return WASI_EINVAL;
  struct iovec iov[WASI_MAX_IOV];
  int32_t e = iovecs(m, at, n, iov);
  if (e) return e;
  char *o = tsi_wasi_guest(m, out, 4);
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
  tsi_wasi_put_u32(o, (uint32_t)got);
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
  TsWasiDesc *f = tsi_wasi_fd(fd);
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
  TsWasiDesc *a = tsi_wasi_fd(from);
  if (!a) return WASI_EBADF;
  tsi_wasi_fd_reserve(to);
  if (to < 0) return WASI_EBADF;
  if (tsi_wasi_fd(to)) ts_wasi_fd_close(NULL, to);
  tsi_wasi_host()->fds[to] = *a;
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
  tsi_wasi_put_u64(p + 0, (uint64_t)st->st_dev);
  tsi_wasi_put_u64(p + 8, (uint64_t)st->st_ino);
  p[16] = (char)filetype_of(st);
  for (int i = 17; i < 24; i++) p[i] = 0;
  tsi_wasi_put_u64(p + 24, (uint64_t)st->st_nlink);
  tsi_wasi_put_u64(p + 32, (uint64_t)st->st_size);
#if defined(__APPLE__)
  tsi_wasi_put_u64(p + 40, (uint64_t)st->st_atimespec.tv_sec * 1000000000ull + (uint64_t)st->st_atimespec.tv_nsec);
  tsi_wasi_put_u64(p + 48, (uint64_t)st->st_mtimespec.tv_sec * 1000000000ull + (uint64_t)st->st_mtimespec.tv_nsec);
  tsi_wasi_put_u64(p + 56, (uint64_t)st->st_ctimespec.tv_sec * 1000000000ull + (uint64_t)st->st_ctimespec.tv_nsec);
#else
  tsi_wasi_put_u64(p + 40, (uint64_t)st->st_atim.tv_sec * 1000000000ull + (uint64_t)st->st_atim.tv_nsec);
  tsi_wasi_put_u64(p + 48, (uint64_t)st->st_mtim.tv_sec * 1000000000ull + (uint64_t)st->st_mtim.tv_nsec);
  tsi_wasi_put_u64(p + 56, (uint64_t)st->st_ctim.tv_sec * 1000000000ull + (uint64_t)st->st_ctim.tv_nsec);
#endif
}

// Every right preview 1 names, because the sandbox is the preopens table
// rather than a capability set: a descriptor a module was given may be used
// for anything the host permits, and one it was not given cannot be reached.
#define WASI_ALL_RIGHTS 0x000000001fffffffull

int32_t ts_wasi_fd_fdstat_get(TsWasmMemory *m, int32_t fd, int32_t out) {
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f) return WASI_EBADF;
  char *p = tsi_wasi_guest(m, out, 24);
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
  tsi_wasi_put_u16(p + 2, flags);
  tsi_wasi_put_u64(p + 8, f->rights ? f->rights : WASI_ALL_RIGHTS);
  tsi_wasi_put_u64(p + 16, f->inheriting ? f->inheriting : WASI_ALL_RIGHTS);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_fdstat_set_rights(TsWasmMemory *m, int32_t fd, int64_t base,
                                     int64_t inheriting) {
  (void)m;
  TsWasiDesc *f = tsi_wasi_fd(fd);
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
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  struct timespec ts[2];
  fill_times(ts, atim, mtim, flags);
  if (futimens(f->host, ts) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_fdstat_set_flags(TsWasmMemory *m, int32_t fd, int32_t flags) {
  (void)m;
  TsWasiDesc *f = tsi_wasi_fd(fd);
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
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  char *p = tsi_wasi_guest(m, out, 64);
  if (!p) return WASI_EFAULT;
  struct stat st;
  if (fstat(f->host, &st) != 0) return from_errno(errno);
  put_filestat(p, &st);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_filestat_set_size(TsWasmMemory *m, int32_t fd, int64_t size) {
  (void)m;
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (ftruncate(f->host, (off_t)size) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_seek(TsWasmMemory *m, int32_t fd, int64_t off, int32_t whence, int32_t out) {
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  char *p = tsi_wasi_guest(m, out, 8);
  if (!p) return WASI_EFAULT;
  int w = whence == 0 ? SEEK_SET : whence == 1 ? SEEK_CUR : whence == 2 ? SEEK_END : -1;
  if (w < 0) return WASI_EINVAL;
  off_t r = lseek(f->host, (off_t)off, w);
  if (r < 0) return from_errno(errno);
  tsi_wasi_put_u64(p, (uint64_t)r);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_tell(TsWasmMemory *m, int32_t fd, int32_t out) {
  return ts_wasi_fd_seek(m, fd, 0, 1, out);
}

int32_t ts_wasi_fd_sync(TsWasmMemory *m, int32_t fd) {
  (void)m;
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (fsync(f->host) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_datasync(TsWasmMemory *m, int32_t fd) {
  (void)m;
  TsWasiDesc *f = tsi_wasi_fd(fd);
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
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_allocate(TsWasmMemory *m, int32_t fd, int64_t off, int64_t len) {
  (void)m;
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  struct stat st;
  if (fstat(f->host, &st) != 0) return from_errno(errno);
  if (st.st_size >= off + len) return WASI_ESUCCESS;
  if (ftruncate(f->host, (off_t)(off + len)) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_prestat_get(TsWasmMemory *m, int32_t fd, int32_t out) {
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || !f->is_preopen) return WASI_EBADF;
  char *p = tsi_wasi_guest(m, out, 8);
  if (!p) return WASI_EFAULT;
  memset(p, 0, 8);
  p[0] = 0;
  tsi_wasi_put_u32(p + 4, (uint32_t)strlen(f->guest_name));
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_prestat_dir_name(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len) {
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || !f->is_preopen) return WASI_EBADF;
  size_t n = strlen(f->guest_name);
  if ((size_t)len < n) return WASI_ENAMETOOLONG;
  char *p = tsi_wasi_guest(m, path, len);
  if (!p) return WASI_EFAULT;
  memcpy(p, f->guest_name, n);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_fd_readdir(TsWasmMemory *m, int32_t fd, int32_t buf, int32_t len, int64_t cookie,
                           int32_t out) {
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  char *o = tsi_wasi_guest(m, out, 4);
  char *dst = tsi_wasi_guest(m, buf, len);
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
    tsi_wasi_put_u64(hdr + 0, (uint64_t)f->dir_cookie);
    tsi_wasi_put_u64(hdr + 8, (uint64_t)e->d_ino);
    tsi_wasi_put_u32(hdr + 16, (uint32_t)nl);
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
  tsi_wasi_put_u32(o, (uint32_t)wrote);
  return WASI_ESUCCESS;
}

#define TSI_WASI_PATH_MAX 4096

int32_t ts_wasi_path_open(TsWasmMemory *m, int32_t fd, int32_t dirflags, int32_t path,
                          int32_t path_len, int32_t oflags, int64_t rights, int64_t inheriting,
                          int32_t fdflags, int32_t out) {
  (void)inheriting;
  TsWasiDesc *dir = tsi_wasi_fd(fd);
  char rel[TSI_WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, path_len, rel, sizeof rel);
  if (e) return e;
  char *o = tsi_wasi_guest(m, out, 4);
  if (!o) return WASI_EFAULT;

  // The rights the caller asked for decide the access mode: preview 1 has no
  // O_RDONLY of its own and expects the two read and write rights to say it.
  const uint64_t R_READ = 1ull << 1, R_WRITE = 1ull << 6;
  TsWasiOpen want = {
    .create = (oflags & 1) != 0, .directory = (oflags & 2) != 0, .exclusive = (oflags & 4) != 0,
    .truncate = (oflags & 8) != 0, .follow = (dirflags & 1) != 0,
    .read = (rights & (int64_t)R_READ) != 0, .write = (rights & (int64_t)R_WRITE) != 0,
    .append = (fdflags & 1) != 0, .nonblock = (fdflags & 4) != 0, .dsync = (fdflags & 2) != 0,
    .sync = (fdflags & 24) != 0,
  };
  int host = openat(dir->host, rel, tsi_wasi_open_flags(&want), 0644);
  if (host < 0) return from_errno(errno);
  int32_t nfd = tsi_wasi_fd_claim();
  tsi_wasi_fd_reserve(nfd);
  TsWasiDesc *f = &tsi_wasi_host()->fds[nfd];
  memset(f, 0, sizeof(*f));
  f->used = 1;
  f->host = host;
  struct stat st;
  f->is_dir = fstat(host, &st) == 0 && S_ISDIR(st.st_mode);
  tsi_wasi_put_u32(o, (uint32_t)nfd);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_filestat_get(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t path,
                                  int32_t len, int32_t out) {
  TsWasiDesc *dir = tsi_wasi_fd(fd);
  char rel[TSI_WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  char *p = tsi_wasi_guest(m, out, 64);
  if (!p) return WASI_EFAULT;
  struct stat st;
  int at = (flags & 1) ? 0 : AT_SYMLINK_NOFOLLOW;
  if (fstatat(dir->host, rel, &st, at) != 0) return from_errno(errno);
  put_filestat(p, &st);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_create_directory(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len) {
  TsWasiDesc *dir = tsi_wasi_fd(fd);
  char rel[TSI_WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  if (mkdirat(dir->host, rel, 0755) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_remove_directory(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len) {
  TsWasiDesc *dir = tsi_wasi_fd(fd);
  char rel[TSI_WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  if (unlinkat(dir->host, rel, AT_REMOVEDIR) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_unlink_file(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len) {
  TsWasiDesc *dir = tsi_wasi_fd(fd);
  char rel[TSI_WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  if (unlinkat(dir->host, rel, 0) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_rename(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len, int32_t to_fd,
                            int32_t to_path, int32_t to_len) {
  TsWasiDesc *a = tsi_wasi_fd(fd);
  TsWasiDesc *b = tsi_wasi_fd(to_fd);
  char from[TSI_WASI_PATH_MAX];
  char to[TSI_WASI_PATH_MAX];
  int32_t e = read_path(m, a, path, len, from, sizeof from);
  if (e) return e;
  e = read_path(m, b, to_path, to_len, to, sizeof to);
  if (e) return e;
  if (renameat(a->host, from, b->host, to) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_readlink(TsWasmMemory *m, int32_t fd, int32_t path, int32_t len, int32_t buf,
                              int32_t buf_len, int32_t out) {
  TsWasiDesc *dir = tsi_wasi_fd(fd);
  char rel[TSI_WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  char *p = tsi_wasi_guest(m, buf, buf_len);
  char *o = tsi_wasi_guest(m, out, 4);
  if ((!p && buf_len) || !o) return WASI_EFAULT;
  ssize_t got = readlinkat(dir->host, rel, p, (size_t)buf_len);
  if (got < 0) return from_errno(errno);
  tsi_wasi_put_u32(o, (uint32_t)got);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_path_filestat_set_times(TsWasmMemory *m, int32_t fd, int32_t flags, int32_t path,
                                        int32_t len, int64_t atim, int64_t mtim, int32_t fst) {
  TsWasiDesc *dir = tsi_wasi_fd(fd);
  char rel[TSI_WASI_PATH_MAX];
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
  TsWasiDesc *a = tsi_wasi_fd(fd);
  TsWasiDesc *b = tsi_wasi_fd(to_fd);
  char from[TSI_WASI_PATH_MAX];
  char to[TSI_WASI_PATH_MAX];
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
  TsWasiDesc *dir = tsi_wasi_fd(fd);
  char rel[TSI_WASI_PATH_MAX];
  int32_t e = read_path(m, dir, path, len, rel, sizeof rel);
  if (e) return e;
  // The target is the link's contents rather than a path this host resolves,
  // so it is copied out as written. What stops it escaping is that following
  // it goes through `openat` on this descriptor, which the guard above covers.
  const char *t = tsi_wasi_guest(m, target, target_len);
  if (!t) return WASI_EFAULT;
  if ((size_t)target_len + 1 > TSI_WASI_PATH_MAX) return WASI_ENAMETOOLONG;
  char buf[TSI_WASI_PATH_MAX];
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
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  char *o = tsi_wasi_guest(m, out, 4);
  if (!o) return WASI_EFAULT;
  int host = accept(f->host, NULL, NULL);
  if (host < 0) return from_errno(errno);
  if (flags & 4) fcntl(host, F_SETFL, fcntl(host, F_GETFL) | O_NONBLOCK);
  int32_t nfd = tsi_wasi_fd_claim();
  tsi_wasi_fd_reserve(nfd);
  TsWasiDesc *n = &tsi_wasi_host()->fds[nfd];
  memset(n, 0, sizeof(*n));
  n->used = 1;
  n->host = host;
  tsi_wasi_put_u32(o, (uint32_t)nfd);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_sock_recv(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t flags,
                          int32_t got, int32_t oflags) {
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (n < 0 || n > WASI_MAX_IOV) return WASI_EINVAL;
  struct iovec iov[WASI_MAX_IOV];
  int32_t e = iovecs(m, iovs, n, iov);
  if (e) return e;
  char *g = tsi_wasi_guest(m, got, 4);
  char *of = tsi_wasi_guest(m, oflags, 2);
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
  tsi_wasi_put_u32(g, (uint32_t)r);
  tsi_wasi_put_u16(of, (uint16_t)((h.msg_flags & MSG_TRUNC) ? 1 : 0));
  return WASI_ESUCCESS;
}

int32_t ts_wasi_sock_send(TsWasmMemory *m, int32_t fd, int32_t iovs, int32_t n, int32_t flags,
                          int32_t out) {
  (void)flags;
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  if (n < 0 || n > WASI_MAX_IOV) return WASI_EINVAL;
  struct iovec iov[WASI_MAX_IOV];
  int32_t e = iovecs(m, iovs, n, iov);
  if (e) return e;
  char *o = tsi_wasi_guest(m, out, 4);
  if (!o) return WASI_EFAULT;
  struct msghdr h;
  memset(&h, 0, sizeof h);
  h.msg_iov = iov;
  h.msg_iovlen = (size_t)n;
  ssize_t r;
  do { r = sendmsg(f->host, &h, 0); } while (r < 0 && errno == EINTR);
  if (r < 0) return from_errno(errno);
  tsi_wasi_put_u32(o, (uint32_t)r);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_sock_shutdown(TsWasmMemory *m, int32_t fd, int32_t how) {
  (void)m;
  TsWasiDesc *f = tsi_wasi_fd(fd);
  if (!f || f->host < 0) return WASI_EBADF;
  int h = (how & 3) == 3 ? SHUT_RDWR : (how & 1) ? SHUT_RD : (how & 2) ? SHUT_WR : -1;
  if (h < 0) return WASI_EINVAL;
  if (shutdown(f->host, h) != 0) return from_errno(errno);
  return WASI_ESUCCESS;
}

int32_t ts_wasi_random_get(TsWasmMemory *m, int32_t buf, int32_t len) {
  char *p = tsi_wasi_guest(m, buf, len);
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

void ts_wasi_proc_exit(TsWasmMemory *m, int32_t code) {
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
  const char *subs = tsi_wasi_guest(m, in, (int64_t)n * 48);
  char *evs = tsi_wasi_guest(m, out, (int64_t)n * 32);
  char *g = tsi_wasi_guest(m, got, 4);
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
      uint64_t timeout = tsi_wasi_get_u64(s + 24);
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
    TsWasiDesc *f = tsi_wasi_fd((int32_t)tsi_wasi_get_u32(s + 16));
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
    tsi_wasi_put_u16(e + 8, 0);
    e[10] = (char)kind;
    // An end of file or an error is reported as readable with the hangup
    // flag, which is what a reader needs to see to stop.
    if (p->revents & (POLLHUP | POLLERR | POLLNVAL)) tsi_wasi_put_u16(e + 24, 1);
    count++;
  }
  if (count == 0 && clock_at >= 0) {
    memset(evs, 0, 32);
    memcpy(evs, subs + (size_t)clock_at * 48, 8);
    tsi_wasi_put_u16(evs + 8, 0);
    evs[10] = 0;
    count = 1;
  }
  if (pfds != small) free(pfds);
  tsi_wasi_put_u32(g, (uint32_t)count);
  return WASI_ESUCCESS;
}

