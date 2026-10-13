// `node:fs/promises`: the syscall on a pool thread, the counted value on the
// loop thread.
//
// Every function here is the same three pieces, and the sameness is the point.
// `ts_*_async` allocates a work item, copies its arguments into plain memory
// and hands it to the pool. `*_run` does the syscall on a pool thread and
// records an errno. `*_done` runs back on the loop thread, where the bump
// allocator is safe, and builds whatever the promise settles with.
//
// The rule in `pool.h` is not advisory. The bump allocator is one unlocked
// global, so a `TsString` built on a pool thread is a data race that
// `--rc-check` cannot see and the sanitiser will not reliably catch either.
// Nothing below `*_run` touches a counted value.
#include "async.h"
#include "bigint.h"
#include "buffer.h"
#include "collections.h"
#include "emitter.h"
#include "except.h"
#include "fs.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

#include <dirent.h>
#if defined(__linux__)
#include <sys/ioctl.h>
#include <sys/syscall.h>
#if defined(__linux__)
#include <linux/fs.h>
#endif
#endif
#include <errno.h>
#include <fcntl.h>
#include <stdlib.h>
#include <string.h>
#include <sys/stat.h>
#include <sys/statvfs.h>
#if defined(__linux__)
// `makedev`, which `statx` needs to put a device number back together.
#include <sys/sysmacros.h>
#endif
#include <sys/uio.h>
#if defined(__linux__)
#include <sys/vfs.h>
#endif
#include <unistd.h>

#ifdef __wasi__
// What WASI preview 1 has not got, answered the way a filesystem that does
// not support the operation answers: there is no ownership to change, and
// there is no `mkdtemp`, so one is made here from the bytes `getentropy`
// gives, the way libc's is.
static int chown(const char *path, uid_t uid, gid_t gid) {
  (void)path;
  (void)uid;
  (void)gid;
  errno = ENOTSUP;
  return -1;
}
static int lchown(const char *path, uid_t uid, gid_t gid) { return chown(path, uid, gid); }
static int fchown(int fd, uid_t uid, gid_t gid) {
  (void)fd;
  (void)uid;
  (void)gid;
  errno = ENOTSUP;
  return -1;
}
// A WASI file has no mode to set: wasi-libc declares `chmod` and answers
// `ENOSYS`. Here one is accepted and changes nothing, which is what node
// does on the other platform without one, and a `stat` after it reports
// what the host reports.
static int wasi_chmod(const char *path, mode_t mode) {
  (void)path;
  (void)mode;
  return 0;
}
static int wasi_fchmod(int fd, mode_t mode) {
  (void)fd;
  (void)mode;
  return 0;
}
#define chmod wasi_chmod
#define fchmod wasi_fchmod
static char *mkdtemp(char *tpl) {
  size_t n = strlen(tpl);
  if (n < 6 || strcmp(tpl + n - 6, "XXXXXX") != 0) {
    errno = EINVAL;
    return NULL;
  }
  static const char alphabet[] =
      "abcdefghijklmnopqrstuvwxyzABCDEFGHIJKLMNOPQRSTUVWXYZ0123456789";
  for (int attempt = 0; attempt < 100; attempt++) {
    unsigned char r[6];
    if (getentropy(r, sizeof r) != 0) return NULL;
    for (size_t i = 0; i < 6; i++) tpl[n - 6 + i] = alphabet[r[i] % 62];
    if (mkdir(tpl, 0700) == 0) return tpl;
    if (errno != EEXIST) return NULL;
  }
  errno = EEXIST;
  return NULL;
}
#endif

// ------------------------------------------------------------ error text
//
// The text of an error a program can print is node's, and node's is libuv's
// rather than `strerror`'s. They disagree: `EEXIST` is "file already exists"
// there and "File exists" here, `EPERM` is lower case there and capitalised
// here. `util.getSystemErrorMap()` is where these came from.
//
// The socket errors are in the table too, because the message a failed connect
// prints is decided the same way.
typedef struct {
  int err;
  const char *code;
  const char *text;
} UvError;

// Node's whole list, which `util.getSystemErrorMap()` answers and which is
// where these came from. Guarded where the platform may not have the macro:
// four of them are Linux's alone, and a row for a number that does not exist
// would collide with whatever else has it.
static const UvError uv_errors[] = {
    {E2BIG, "E2BIG", "argument list too long"},
    {EACCES, "EACCES", "permission denied"},
    {EADDRINUSE, "EADDRINUSE", "address already in use"},
    {EADDRNOTAVAIL, "EADDRNOTAVAIL", "address not available"},
    {EAFNOSUPPORT, "EAFNOSUPPORT", "address family not supported"},
    {EAGAIN, "EAGAIN", "resource temporarily unavailable"},
    {EALREADY, "EALREADY", "connection already in progress"},
    {EBADF, "EBADF", "bad file descriptor"},
    {EBUSY, "EBUSY", "resource busy or locked"},
    {ECANCELED, "ECANCELED", "operation canceled"},
    {ECONNABORTED, "ECONNABORTED", "software caused connection abort"},
    {ECONNREFUSED, "ECONNREFUSED", "connection refused"},
    {ECONNRESET, "ECONNRESET", "connection reset by peer"},
    {EDESTADDRREQ, "EDESTADDRREQ", "destination address required"},
    {EEXIST, "EEXIST", "file already exists"},
    {EFBIG, "EFBIG", "file too large"},
    {EHOSTUNREACH, "EHOSTUNREACH", "host is unreachable"},
    {EINTR, "EINTR", "interrupted system call"},
    {EINVAL, "EINVAL", "invalid argument"},
    {EIO, "EIO", "i/o error"},
    {EISDIR, "EISDIR", "illegal operation on a directory"},
    {ELOOP, "ELOOP", "too many symbolic links encountered"},
    {EMFILE, "EMFILE", "too many open files"},
    {EMLINK, "EMLINK", "too many links"},
    {EMSGSIZE, "EMSGSIZE", "message too long"},
    {ENAMETOOLONG, "ENAMETOOLONG", "name too long"},
    {ENETUNREACH, "ENETUNREACH", "network is unreachable"},
    {ENFILE, "ENFILE", "file table overflow"},
    {ENOBUFS, "ENOBUFS", "no buffer space available"},
    {ENODEV, "ENODEV", "no such device"},
    {ENOENT, "ENOENT", "no such file or directory"},
    {ENOMEM, "ENOMEM", "not enough memory"},
    {ENOSPC, "ENOSPC", "no space left on device"},
    {ENOSYS, "ENOSYS", "function not implemented"},
    {ENOTCONN, "ENOTCONN", "socket is not connected"},
    {ENOTDIR, "ENOTDIR", "not a directory"},
    {ENOTEMPTY, "ENOTEMPTY", "directory not empty"},
    {ENOTSOCK, "ENOTSOCK", "socket operation on non-socket"},
    {ENXIO, "ENXIO", "no such device or address"},
    {EOVERFLOW, "EOVERFLOW", "value too large for defined data type"},
    {EPERM, "EPERM", "operation not permitted"},
    {EPIPE, "EPIPE", "broken pipe"},
    {EPROTONOSUPPORT, "EPROTONOSUPPORT", "protocol not supported"},
    {EROFS, "EROFS", "read-only file system"},
    {ESPIPE, "ESPIPE", "invalid seek"},
    {ESRCH, "ESRCH", "no such process"},
    {ETIMEDOUT, "ETIMEDOUT", "connection timed out"},
    {ETXTBSY, "ETXTBSY", "text file is busy"},
    {EXDEV, "EXDEV", "cross-device link not permitted"},
    // The rest of node's list, in the order the numbers fall rather than
    // alphabetically: each was read off `getSystemErrorMap()` and the text is
    // libuv's rather than `strerror`'s, the same way as above.
    {ENOEXEC, "ENOEXEC", "exec format error"},
    {EFAULT, "EFAULT", "bad address in system call argument"},
    {ENOTTY, "ENOTTY", "inappropriate ioctl for device"},
    {ERANGE, "ERANGE", "result too large"},
    {EPROTO, "EPROTO", "protocol error"},
    {EILSEQ, "EILSEQ", "illegal byte sequence"},
    {EPROTOTYPE, "EPROTOTYPE", "protocol wrong type for socket"},
    {ENOPROTOOPT, "ENOPROTOOPT", "protocol not available"},
#ifdef ESOCKTNOSUPPORT
    {ESOCKTNOSUPPORT, "ESOCKTNOSUPPORT", "socket type not supported"},
#endif
    {ENOTSUP, "ENOTSUP", "operation not supported on socket"},
    {ENETDOWN, "ENETDOWN", "network is down"},
    {EISCONN, "EISCONN", "socket is already connected"},
#ifdef ESHUTDOWN
    {ESHUTDOWN, "ESHUTDOWN", "cannot send after transport endpoint shutdown"},
#endif
#ifdef EHOSTDOWN
    {EHOSTDOWN, "EHOSTDOWN", "host is down"},
#endif
#ifdef EUNATCH
    {EUNATCH, "EUNATCH", "protocol driver not attached"},
#endif
#ifdef ENODATA
    {ENODATA, "ENODATA", "no data available"},
#endif
#ifdef ENONET
    {ENONET, "ENONET", "machine is not on the network"},
#endif
#ifdef EREMOTEIO
    {EREMOTEIO, "EREMOTEIO", "remote I/O error"},
#endif
#ifdef EFTYPE
    {EFTYPE, "EFTYPE", "inappropriate file type or format"},
#endif
};

// The five libuv has that no `errno` does, and the resolver's own set. Their
// numbers are libuv's own rather than a negated `errno`, so they are a list
// apart: nothing here answers one from a syscall, and what reads them is
// `util.getSystemErrorMap` and the two lookups beside it.
typedef struct {
  int value;
  const char *code;
  const char *text;
} UvOwn;

static const UvOwn uv_own[] = {
    {-3000, "EAI_ADDRFAMILY", "address family not supported"},
    {-3001, "EAI_AGAIN", "temporary failure"},
    {-3002, "EAI_BADFLAGS", "bad ai_flags value"},
    {-3003, "EAI_CANCELED", "request canceled"},
    {-3004, "EAI_FAIL", "permanent failure"},
    {-3005, "EAI_FAMILY", "ai_family not supported"},
    {-3006, "EAI_MEMORY", "out of memory"},
    {-3007, "EAI_NODATA", "no address"},
    {-3008, "EAI_NONAME", "unknown node or service"},
    {-3009, "EAI_OVERFLOW", "argument buffer overflow"},
    {-3010, "EAI_SERVICE", "service not available for socket type"},
    {-3011, "EAI_SOCKTYPE", "socket type not supported"},
    {-3013, "EAI_BADHINTS", "invalid value for hints"},
    {-3014, "EAI_PROTOCOL", "resolved protocol is unknown"},
    {-4080, "ECHARSET", "invalid Unicode character"},
    {-4094, "UNKNOWN", "unknown error"},
    {-4095, "EOF", "end of file"},
};

void tsi_uv_error(int err, const char **code, const char **text) {
  for (size_t i = 0; i < sizeof uv_errors / sizeof *uv_errors; i++) {
    if (uv_errors[i].err != err) continue;
    *code = uv_errors[i].code;
    *text = uv_errors[i].text;
    return;
  }
  *code = "UNKNOWN";
  *text = "unknown error";
}

// ------------------------------------------------------------ system errors
//
// What node throws when a call into the system fails: an `Error` whose
// message is `code: words, syscall 'path'` or the socket and lookup forms of
// it, carrying `errno`, `code` and `syscall` and whichever of a path and a
// destination, an address and a port, or a host name the call had. The class
// behind it and where it keeps each of those are the compiler's, which says
// once at startup; a program that reaches nothing raising one never does, and
// gets the message on a plain `Error`.
static int64_t errno_fields[9];
static int errno_ready;

void ts_set_errno_fields(const int64_t *offsets, int64_t n) {
  if (n != 9) return;
  memcpy(errno_fields, offsets, sizeof errno_fields);
  errno_ready = 1;
}

static void errno_number(void *e, int at, int present, double v) {
  uint64_t bits;
  if (present) {
    memcpy(&bits, &v, sizeof bits);
  } else {
    bits = TS_OPT_NUM_UNDEF;
  }
  memcpy((char *)e + errno_fields[at], &bits, sizeof bits);
}

static void errno_text(void *e, int at, const char *v) {
  if (!v) return;
  TsString *s = ts_str_new_lit(v);
  memcpy((char *)e + errno_fields[at], &s, sizeof s);
}

void *tsi_system_error(const char *message, int err, const TsSysCall *call) {
  if (!errno_ready) return tsi_error_new(message);
  TsString *name = ts_str_new_lit("Error");
  TsString *msg = ts_str_new_lit(message);
  void *e = tsi_error_strings("ErrnoException", name, msg);
  ts_str_drop(name);
  ts_str_drop(msg);
  if (!e) return NULL;
  const char *code;
  const char *text;
  tsi_uv_error(err, &code, &text);
  errno_number(e, 0, 1, (double)-err);
  errno_text(e, 1, call->code ? call->code : code);
  errno_text(e, 2, call->syscall);
  errno_text(e, 3, call->path);
  errno_text(e, 4, call->dest);
  errno_text(e, 5, call->address);
  errno_number(e, 6, call->has_port, (double)call->port);
  errno_text(e, 7, call->hostname);
  if (call->args) {
    ts_array_dup(call->args);
    memcpy((char *)e + errno_fields[8], &call->args, sizeof call->args);
  }
  return e;
}

[[noreturn]] void tsi_throw_system(const char *message, int err, const TsSysCall *call) {
  if (!tsi_error_size) tsi_throw_message(message);
  ts_throw(tsi_system_error(message, err, call), tsi_error_ops);
}

void *tsi_coded_error(const char *type, const char *code, const char *message) {
  void *e = tsi_error_named(type, message);
  if (e && errno_ready) errno_text(e, 1, code);
  return e;
}

[[noreturn]] void tsi_throw_coded(const char *type, const char *code, const char *message) {
  if (!tsi_error_size) tsi_throw_message(message);
  ts_throw(tsi_coded_error(type, code, message), tsi_error_ops);
}

void *tsi_status_error(const char *message, int status, const char *code) {
  void *e = tsi_coded_error("Error", code, message);
  if (e && errno_ready) errno_number(e, 0, 1, (double)status);
  return e;
}

// The number node's `ERR_OUT_OF_RANGE` ends with. A zero keeps its sign, which
// a number as JavaScript writes it does not, and an integer past 2^32 is
// grouped by node's `addNumericalSeparator`: an underscore before every three
// characters counted from the right, a leading sign left out of the count.
// That walks the text rather than the digits, so `1e+21` comes out `1e_+21`,
// and node prints exactly that.
static void out_of_range_received(double v, char *out, size_t cap) {
  if (v == 0) {
    snprintf(out, cap, "%s", signbit(v) ? "-0" : "0");
    return;
  }
  char text[40];
  size_t n = (size_t)tsi_num_to_buf(v, text);
  text[n] = 0;
  if (!(isfinite(v) && v == trunc(v) && fabs(v) > 4294967296.0)) {
    snprintf(out, cap, "%s", text);
    return;
  }
  size_t start = text[0] == '-' ? 1 : 0;
  size_t head = n;
  while (head >= start + 4) head -= 3;
  size_t at = 0;
  for (size_t i = 0; i < n && at + 2 < cap; i++) {
    if (i >= head && (i - head) % 3 == 0) out[at++] = '_';
    out[at++] = text[i];
  }
  out[at] = 0;
}

[[noreturn]] void tsi_throw_out_of_range(const char *name, const char *range, double received) {
  char got[64];
  out_of_range_received(received, got, sizeof got);
  char msg[256];
  snprintf(msg, sizeof msg, "The value of \"%s\" is out of range. It must be %s. Received %s", name,
           range, got);
  tsi_throw_coded("RangeError", "ERR_OUT_OF_RANGE", msg);
}

// ------------------------------------------------- the error list as a value
//
// `util.getSystemErrorName`, `getSystemErrorMessage` and `getSystemErrorMap`,
// which are the table above answered rather than thrown. Node numbers an entry
// by the negative of its `errno`, so `-2` is `ENOENT`; the ones libuv invents
// carry their own negative number and are the second list.
//
// A value that is not negative is a `RangeError` in node's words, and one that
// is negative and unknown is `Unknown system error -999` rather than a refusal:
// node answers that string for both members.
static int uv_lookup(double err, const char **code, const char **text) {
  for (size_t i = 0; i < sizeof uv_own / sizeof *uv_own; i++) {
    if ((double)uv_own[i].value != err) continue;
    *code = uv_own[i].code;
    *text = uv_own[i].text;
    return 1;
  }
  for (size_t i = 0; i < sizeof uv_errors / sizeof *uv_errors; i++) {
    if ((double)-uv_errors[i].err != err) continue;
    *code = uv_errors[i].code;
    *text = uv_errors[i].text;
    return 1;
  }
  return 0;
}

static void uv_want_negative(double err) {
  if (err < 0 && err == trunc(err)) return;
  TsString *n = ts_num_to_str(err);
  char msg[160];
  snprintf(msg, sizeof msg,
           "The value of \"err\" is out of range. It must be a negative integer. "
           "Received %s",
           tsi_cstr(n));
  ts_str_drop(n);
  tsi_throw_named("RangeError", msg);
}

// `want_text` picks which half of the row the caller asked for, so two members
// are one walk of one table.
TsString *ts_uv_error_text(double err, int32_t want_text) {
  uv_want_negative(err);
  const char *code;
  const char *text;
  if (!uv_lookup(err, &code, &text)) {
    char msg[64];
    TsString *n = ts_num_to_str(err);
    snprintf(msg, sizeof msg, "Unknown system error %s", tsi_cstr(n));
    ts_str_drop(n);
    return ts_str_new_lit(msg);
  }
  return ts_str_new_lit(want_text ? text : code);
}

// The whole list as a `Map`, keyed the way node keys it and holding the pair
// as a two-element array. An array rather than a tuple because a tuple is a
// layout the compiler owns and the runtime has never seen one.
//
// The value's counting pair is named here rather than passed: `Arg::Ops` reads
// the operations off the *result*, which for this member is the map, and what
// the entries need is an array's. Every value in it is one, whatever it holds,
// so there is nothing per-program to say.
TsMap *ts_uv_error_map(void) {
  TsMap *m = ts_map_new(0, NULL, &ts_elem_array);
  for (size_t i = 0; i < sizeof uv_errors / sizeof *uv_errors; i++) {
    // The pair the map owns: the array arrives with one reference and the
    // slot takes it, so nothing here drops one.
    TsArray *pair = ts_array_new(TS_PTR, 2, &ts_elem_str);
    ((TsString **)(void *)pair->data)[0] = ts_str_new_lit(uv_errors[i].code);
    ((TsString **)(void *)pair->data)[1] = ts_str_new_lit(uv_errors[i].text);
    *ts_map_insert(m, (double)-uv_errors[i].err, NULL) = (uint64_t)(uintptr_t)pair;
  }
  for (size_t i = 0; i < sizeof uv_own / sizeof *uv_own; i++) {
    TsArray *pair = ts_array_new(TS_PTR, 2, &ts_elem_str);
    ((TsString **)(void *)pair->data)[0] = ts_str_new_lit(uv_own[i].code);
    ((TsString **)(void *)pair->data)[1] = ts_str_new_lit(uv_own[i].text);
    *ts_map_insert(m, (double)uv_own[i].value, NULL) = (uint64_t)(uintptr_t)pair;
  }
  return m;
}

// -------------------------------------------------------------------- stat
//
// The order `crates/tsllvm/src/api/stats.rs` names them. That file and this one are the two
// halves of one list and the index is all that ties them, so a field added to
// either has to be added to both, in the same place.
enum {
  TS_STAT_DEV,
  TS_STAT_INO,
  TS_STAT_MODE,
  TS_STAT_NLINK,
  TS_STAT_UID,
  TS_STAT_GID,
  TS_STAT_RDEV,
  TS_STAT_SIZE,
  TS_STAT_BLKSIZE,
  TS_STAT_BLOCKS,
  TS_STAT_ATIME_MS,
  TS_STAT_MTIME_MS,
  TS_STAT_CTIME_MS,
  TS_STAT_BIRTHTIME_MS,
  TS_STAT_N
};

// The same four times again, as whole nanoseconds. The order `crates/tsllvm/src/api/stats.rs`
// names the `*Ns` members in.
enum {
  TS_STAT_NS_ATIME,
  TS_STAT_NS_MTIME,
  TS_STAT_NS_CTIME,
  TS_STAT_NS_BIRTHTIME,
  TS_STAT_NS_N
};

// A `*Ms` index less the first of them is the time it names, which is what
// lets one accessor answer both lists out of one store.
static_assert(TS_STAT_N - TS_STAT_ATIME_MS == TS_STAT_NS_N &&
                  TS_STAT_BIRTHTIME_MS - TS_STAT_ATIME_MS == TS_STAT_NS_BIRTHTIME,
              "the `*Ms` fields and the `*Ns` fields are the same four times");

// One object behind both of node's classes. `Stats` reads these as the
// `number`s node exposes and `BigIntStats` reads them as `bigint`s, and which
// of the two a value is was decided where `bigint: true` was written, so
// nothing here records it.
//
// What is kept is what the kernel answered rather than either reading of it:
// an inode number is 64 bits and a double holds 53, and a nanosecond count
// for a current date needs 61, so a store of doubles could answer the first
// class and not the second.
typedef struct TsStats {
  int32_t rc;
  int32_t kind;
  uint64_t i[TS_STAT_ATIME_MS];
  // Seconds and nanoseconds apart, as a `timespec` holds them. Their sum in
  // nanoseconds leaves 64 bits in the year 2262, which a file's time may be
  // past, and node's own `*Ns` is a `bigint` with no such edge.
  int64_t sec[TS_STAT_NS_N];
  int64_t nsec[TS_STAT_NS_N];
} TsStats;

// Milliseconds since the epoch with the fractional part the timespec carries,
// which is what node's `*Ms` fields hold.
static double ts_ms(int64_t sec, int64_t nsec) {
  return (double)sec * 1000.0 + (double)nsec / 1e6;
}

// One `stat` and the birth time beside it, which on Linux comes from a
// different call.
//
// `struct stat` has no field for it there and `statx` does, so libuv asks
// `statx` and node answers a creation time that is not the change time. This
// used to fall back to `st_ctim`, which made `birthtime` and `ctime` one
// number and was a divergence in every `Stats` this file built. `statx` is
// Linux 4.11 and a filesystem may still not carry the field, so the fallback
// stays for the case that was the only case before.
typedef struct {
  struct stat st;
  struct timespec btime;
  int has_btime;
} FsStat;

#if defined(__linux__) && defined(SYS_statx)
// `statx` called as the syscall it is, with the kernel's own structure written
// out here.
//
// glibc declares the wrapper only under `_GNU_SOURCE` and this runtime asks
// for POSIX 2008 instead, so it is not visible; musl grew one later than some
// of the systems this builds on. libuv writes the structure out for exactly
// that reason, and `copy_file_range` further down is already the same shape.
// The fields are `struct statx` from `linux/stat.h` as far as anything here
// reads, and the tail is what makes the size right.
#ifndef AT_EMPTY_PATH
#define AT_EMPTY_PATH 0x1000
#endif
#define TSI_STATX_BASIC 0x000007ffU
#define TSI_STATX_BTIME 0x00000800U

typedef struct {
  int64_t tv_sec;
  uint32_t tv_nsec;
  int32_t reserved;
} TsiStatxTime;

typedef struct {
  uint32_t stx_mask;
  uint32_t stx_blksize;
  uint64_t stx_attributes;
  uint32_t stx_nlink;
  uint32_t stx_uid;
  uint32_t stx_gid;
  uint16_t stx_mode;
  uint16_t spare0;
  uint64_t stx_ino;
  uint64_t stx_size;
  uint64_t stx_blocks;
  uint64_t stx_attributes_mask;
  TsiStatxTime stx_atime;
  TsiStatxTime stx_btime;
  TsiStatxTime stx_ctime;
  TsiStatxTime stx_mtime;
  uint32_t stx_rdev_major;
  uint32_t stx_rdev_minor;
  uint32_t stx_dev_major;
  uint32_t stx_dev_minor;
  uint64_t spare1[14];
} TsiStatx;

// `struct statx` back into a `struct stat`, which is `uv__statx_to_stat`'s
// job in libuv and is here for the same reason: one call answers every
// field this file reads, where asking `stat` and then `statx` would pay for
// two.
static void statx_to_stat(const TsiStatx *sx, struct stat *st) {
  memset(st, 0, sizeof *st);
  st->st_dev = makedev(sx->stx_dev_major, sx->stx_dev_minor);
  st->st_ino = (ino_t)sx->stx_ino;
  st->st_mode = (mode_t)sx->stx_mode;
  st->st_nlink = (nlink_t)sx->stx_nlink;
  st->st_uid = (uid_t)sx->stx_uid;
  st->st_gid = (gid_t)sx->stx_gid;
  st->st_rdev = makedev(sx->stx_rdev_major, sx->stx_rdev_minor);
  st->st_size = (off_t)sx->stx_size;
  st->st_blksize = (blksize_t)sx->stx_blksize;
  st->st_blocks = (blkcnt_t)sx->stx_blocks;
  st->st_atim.tv_sec = (time_t)sx->stx_atime.tv_sec;
  st->st_atim.tv_nsec = (long)sx->stx_atime.tv_nsec;
  st->st_mtim.tv_sec = (time_t)sx->stx_mtime.tv_sec;
  st->st_mtim.tv_nsec = (long)sx->stx_mtime.tv_nsec;
  st->st_ctim.tv_sec = (time_t)sx->stx_ctime.tv_sec;
  st->st_ctim.tv_nsec = (long)sx->stx_ctime.tv_nsec;
}
#endif

// `path` with a negative `fd` is `stat` or `lstat`; a descriptor is `fstat`.
static int fs_stat_of(const char *path, int fd, int nofollow, FsStat *out) {
  out->has_btime = 0;
#if defined(__linux__) && defined(SYS_statx)
  TsiStatx sx;
  memset(&sx, 0, sizeof sx);
  int flags = fd >= 0 ? AT_EMPTY_PATH : (nofollow ? AT_SYMLINK_NOFOLLOW : 0);
  if (syscall(SYS_statx, fd >= 0 ? fd : AT_FDCWD, fd >= 0 ? "" : path, flags,
              TSI_STATX_BASIC | TSI_STATX_BTIME, &sx) == 0) {
    statx_to_stat(&sx, &out->st);
    if (sx.stx_mask & TSI_STATX_BTIME) {
      out->btime.tv_sec = (time_t)sx.stx_btime.tv_sec;
      out->btime.tv_nsec = (long)sx.stx_btime.tv_nsec;
      out->has_btime = 1;
    }
    return 0;
  }
  // A kernel without the call, a seccomp filter that refuses it and a
  // filesystem that does not implement it all leave the answer `stat` gives.
  // Anything else is this path's own error and is reported as one.
  if (errno != ENOSYS && errno != EPERM && errno != EINVAL && errno != EOPNOTSUPP)
    return -1;
#endif
  if (fd >= 0) return fstat(fd, &out->st);
  return nofollow ? lstat(path, &out->st) : stat(path, &out->st);
}

static TsStats *stats_new(const FsStat *fs) {
  const struct stat *st = &fs->st;
  TsStats *s = ts_alloc((int64_t)sizeof(TsStats));
  s->rc = 1;
  s->kind = TS_OBJ_STATS;
  s->i[TS_STAT_DEV] = (uint64_t)st->st_dev;
  s->i[TS_STAT_INO] = (uint64_t)st->st_ino;
  s->i[TS_STAT_MODE] = (uint64_t)st->st_mode;
  s->i[TS_STAT_NLINK] = (uint64_t)st->st_nlink;
  s->i[TS_STAT_UID] = (uint64_t)st->st_uid;
  s->i[TS_STAT_GID] = (uint64_t)st->st_gid;
  s->i[TS_STAT_RDEV] = (uint64_t)st->st_rdev;
  s->i[TS_STAT_SIZE] = (uint64_t)st->st_size;
  s->i[TS_STAT_BLKSIZE] = (uint64_t)st->st_blksize;
  s->i[TS_STAT_BLOCKS] = (uint64_t)st->st_blocks;
#if defined(__APPLE__)
  struct timespec at = st->st_atimespec, mt = st->st_mtimespec;
  struct timespec ct = st->st_ctimespec, bt = st->st_birthtimespec;
#else
  struct timespec at = st->st_atim, mt = st->st_mtim;
  struct timespec ct = st->st_ctim, bt = fs->has_btime ? fs->btime : st->st_ctim;
#endif
  const struct timespec spec[TS_STAT_NS_N] = {
      [TS_STAT_NS_ATIME] = at,
      [TS_STAT_NS_MTIME] = mt,
      [TS_STAT_NS_CTIME] = ct,
      [TS_STAT_NS_BIRTHTIME] = bt,
  };
  for (int t = 0; t < TS_STAT_NS_N; t++) {
    s->sec[t] = spec[t].tv_sec;
    s->nsec[t] = spec[t].tv_nsec;
  }
  return s;
}

// A field as the `number` node's `Stats` holds it. libuv's own structure is
// unsigned throughout and node converts each field to a double from that.
double ts_stats_field(TsStats *s, int64_t index) {
  if (index < 0 || index >= TS_STAT_N) trap("stat field out of range");
  if (index < TS_STAT_ATIME_MS) return (double)s->i[index];
  int64_t t = index - TS_STAT_ATIME_MS;
  return ts_ms(s->sec[t], s->nsec[t]);
}

// One of the ten integers as the `bigint` node's `BigIntStats` holds it. Node
// fills a `BigInt64Array` there, so the 64 bits are read signed.
TsBigInt *ts_stats_big(TsStats *s, int64_t index) {
  if (index < 0 || index >= TS_STAT_ATIME_MS) trap("stat field out of range");
  return ts_bigint_from_i64((int64_t)s->i[index]);
}

static TsBigInt *stats_big_of(__int128 v) {
  return ts_bigint_from_i128_words((int64_t)v, (int64_t)(v >> 64));
}

// The same four times a `*Ms` field holds, as a `bigint` of whole nanoseconds.
//
// node has these under `bigint: true` alone and they are on both classes here.
// `atimeInstant` and its three siblings are built on them: `Temporal.Instant`
// holds nanoseconds, and a `*Ms` double is short of about 400 of them for any
// date since 1970.
TsBigInt *ts_stats_ns(TsStats *s, int64_t index) {
  if (index < 0 || index >= TS_STAT_NS_N) trap("stat field out of range");
  return stats_big_of((__int128)s->sec[index] * 1000000000 + s->nsec[index]);
}

// A `*Ms` field of `BigIntStats`, which node computes as the nanoseconds over
// a million and a `bigint` division truncates toward zero. A time before 1970
// is negative seconds and a positive remainder, so toward zero is up there.
TsBigInt *ts_stats_big_ms(TsStats *s, int64_t index) {
  if (index < 0 || index >= TS_STAT_NS_N) trap("stat field out of range");
  int64_t sec = s->sec[index], nsec = s->nsec[index];
  int64_t part = sec < 0 ? (nsec + 999999) / 1000000 : nsec / 1000000;
  return stats_big_of((__int128)sec * 1000 + part);
}

// `(mode & S_IFMT) == kind`, with the kind a constant the table passes.
int32_t ts_stats_mode_is(TsStats *s, int64_t kind) {
  unsigned mode = (unsigned)s->i[TS_STAT_MODE];
  return (mode & (unsigned)S_IFMT) == (unsigned)kind;
}

void ts_stats_dup(TsStats *s) {
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a Stats whose count is already negative", s);
  if (s->kind != TS_OBJ_STATS)
    rc_fail("dup of a Stats with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_stats_drop(TsStats *s) {
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a Stats whose count is already negative", s);
  if (s->kind != TS_OBJ_STATS)
    rc_fail("drop of a Stats with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  ts_free(s, (int64_t)sizeof(TsStats));
}

TS_ELEM_OPS(ts_elem_stats, TsStats, ts_stats_dup, ts_stats_drop);

// ------------------------------------------------------------------ statfs

// Alphabetical, which is the layout order and not node's enumeration order.
// `crates/tsllvm/src/api/record.rs` carries the other one, and `abi-check` compares the two.
typedef struct {
  double bavail;
  double bfree;
  double blocks;
  double bsize;
  double ffree;
  double files;
  double frsize;
  double type;
} TsRecStatFs;

// ------------------------------------------- positioned reads and writes
//
// What a `FileHandle`'s `read`, `write`, `readv` and `writev` answer: the
// count, and the buffer it went into or came out of. Node hands the caller's
// own object back rather than a copy, so
// `(await fh.read(b, 0, 8, 0)).buffer === b`, and the record holds a reference
// to it for exactly that reason.
//
// Alphabetical, which is the layout order and not node's enumeration order.
// `crates/tsllvm/src/api/record.rs` carries the other one, and `abi-check` compares the two.
typedef struct {
  TsArray *buffer;
  double bytesRead;
} TsRecFhRead;

typedef struct {
  TsArray *buffers;
  double bytesRead;
} TsRecFhReadv;

typedef struct {
  TsArray *buffer;
  double bytesWritten;
} TsRecFhWrite;

typedef struct {
  TsString *buffer;
  double bytesWritten;
} TsRecFhWriteText;

typedef struct {
  TsArray *buffers;
  double bytesWritten;
} TsRecFhWritev;

// ------------------------------------------------------------------ Dirent
//
// What `readdir` answers under `withFileTypes`. Three things: the name, the
// directory it was found in, and its kind.
//
// The kind is the `S_IFMT` bits rather than a `Stats`, because that is all
// `readdir` itself reports: `d_type` comes back with the entry and costs
// nothing, where a `Stats` for each name would be a `stat` per entry. Where
// the filesystem does not fill it in -- some do not, and answer `DT_UNKNOWN`
// -- one `lstat` for that entry is what fills the gap.
typedef struct TsDirent {
  int32_t rc;
  int32_t kind;
  // The `S_IFMT` bits, which is what every `isX()` question reads.
  int32_t mode;
  int32_t pad;
  TsString *name;
  TsString *parent;
} TsDirent;

static TsDirent *dirent_new(const char *name, const char *parent, int mode) {
  TsDirent *d = ts_alloc((int64_t)sizeof(TsDirent));
  d->rc = 1;
  d->kind = TS_OBJ_DIRENT;
  d->mode = mode;
  d->pad = 0;
  d->name = ts_str_new_lit(name);
  d->parent = ts_str_new_lit(parent);
  return d;
}

void ts_dirent_dup(TsDirent *d) {
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("dup of a Dirent whose count is already negative", d);
  if (d->kind != TS_OBJ_DIRENT)
    rc_fail("dup of a Dirent with a corrupt kind, probably already freed", d);
#endif
  d->rc++;
}

void ts_dirent_drop(TsDirent *d) {
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("drop of a Dirent whose count is already negative", d);
  if (d->kind != TS_OBJ_DIRENT)
    rc_fail("drop of a Dirent with a corrupt kind, probably already freed", d);
#endif
  if (--d->rc > 0) return;
  ts_str_drop(d->name);
  ts_str_drop(d->parent);
  ts_free(d, (int64_t)sizeof(TsDirent));
}

TS_ELEM_OPS(ts_elem_dirent, TsDirent, ts_dirent_dup, ts_dirent_drop);

TsString *ts_dirent_name(TsDirent *d) {
  ts_str_dup(d->name);
  return d->name;
}

TsString *ts_dirent_parent(TsDirent *d) {
  ts_str_dup(d->parent);
  return d->parent;
}

int32_t ts_dirent_mode_is(TsDirent *d, int64_t ifmt) {
  return (d->mode & S_IFMT) == (int)ifmt;
}

// -------------------------------------------------------------- FileHandle

typedef struct TsFileHandle {
  int32_t rc;
  int32_t kind;
  // -1 once closed. Closing twice is not an error under node and the second
  // one resolves, which is what this is for.
  int32_t fd;
} TsFileHandle;

static TsFileHandle *fh_new(int fd) {
  TsFileHandle *h = ts_alloc((int64_t)sizeof(TsFileHandle));
  h->rc = 1;
  h->kind = TS_OBJ_FH;
  h->fd = fd;
  return h;
}

double ts_fh_fd(TsFileHandle *h) { return (double)h->fd; }

// The descriptor, handed over. `fs.h` says why this and not a `dup`.
int tsi_fh_take(TsFileHandle *h) {
  if (!h) return -1;
  int fd = h->fd;
  h->fd = -1;
  return fd;
}

void ts_fh_dup(TsFileHandle *h) {
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("dup of a FileHandle whose count is already negative", h);
  if (h->kind != TS_OBJ_FH)
    rc_fail("dup of a FileHandle with a corrupt kind, probably already freed", h);
#endif
  h->rc++;
}

// The descriptor goes back here if `close` did not take it, which is what
// makes a handle owned rather than a number that happens to be open: a program
// that forgets to close one does not leak a descriptor per call.
void ts_fh_drop(TsFileHandle *h) {
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("drop of a FileHandle whose count is already negative", h);
  if (h->kind != TS_OBJ_FH)
    rc_fail("drop of a FileHandle with a corrupt kind, probably already freed", h);
#endif
  if (--h->rc > 0) return;
  if (h->fd >= 0) close(h->fd);
  ts_free(h, (int64_t)sizeof(TsFileHandle));
}

TS_ELEM_OPS(ts_elem_fh, TsFileHandle, ts_fh_dup, ts_fh_drop);

// ------------------------------------------------------------- work items

// How an error message names what it was doing. Node prints the path for most
// syscalls, both paths for the two that take two, and no path at all for a
// failed `read`, which is the shape a directory hits.
enum FsForm {
  FS_ONE_PATH,
  FS_TWO_PATHS,
  FS_BARE,
  FS_RM_DIR,
  FS_CP_DIR,
  FS_CP_EXISTS,
  // `errorOnExist` met where node's own JavaScript checks it rather than its
  // C++ walk: a file, or the destination directory itself.
  FS_CP_TARGET,
  FS_CP_CYCLE,
  FS_CLOSED
};

// Which of those two, as `crates/tsllvm/src/api/fs_promises.rs` numbers them.
enum { TS_ON_DIR_RM = 1, TS_ON_DIR_CP = 2 };

typedef struct TsDir TsDir;
void ts_dir_drop(TsDir *d);

typedef struct {
  TsWork w;
  TsPromise *promise;
  // Everything from here down is plain memory this owns and frees. A pool
  // thread reads and writes it; nothing here is counted.
  char *path;
  char *dest;
  char *data;
  int64_t len;
  char **names;
  int64_t count;
  // The one counted value a pool thread may see, and only ever by reading its
  // bytes. See `ts_write_file_async` for why that is safe and why nothing else
  // here does it.
  TsString *payload;
  // What a `readdir` walked, which the completion turns into names or into
  // `Dirent`s. Plain memory the pool thread filled, freed with the work.
  void *walked;
  // The same, for a write whose data is a typed array rather than a string.
  // A `TsArray` has no rope to flatten first, so there is nothing to prepare;
  // what holds is the same rule, that the pool thread reads its bytes and
  // touches nothing else. A program that mutates the array while the write is
  // in flight sees whichever half reached the descriptor, exactly as node
  // documents for its own.
  TsArray *bytes;
  // How the bytes are to be spelled, for a read that answers a string in
  // something other than UTF-8. Read on the loop thread in the completion,
  // never on the pool thread.
  TsString *enc;
  // The directory an `opendir` call belongs to, held for the same reason and
  // given back the same way. `ent` is the entry a pool thread read, copied
  // while `struct dirent` was still valid: what `readdir` answers is good
  // until the next call, and the completion runs a turn later.
  TsDir *dir;
  int32_t ent_mode;
  int32_t ent_end;
  // The next read waiting on this handle, which is how one directory stream
  // stays one reader. `dest` holds the entry's name.
  void *queued;
  // Read after the handle was closed, which is node's own error rather than a
  // syscall's and so is not an `errno` the rejection can be built from.
  int32_t closed;
  // The handle a descriptor-based call belongs to. A reference is held across
  // the work so the descriptor cannot be closed underneath the pool thread,
  // and given back in `fs_free` on the loop thread.
  TsFileHandle *handle;
  // What the completion has to build, filled by the work.
  FsStat st;
  // The eight numbers `statfs` answers, in the record's own layout order.
  double vfs[8];
  int descriptor;
  // The numbers a call takes: a mode, a pair of ids, a pair of times, a
  // length. Which two are used is the call's own business.
  double a;
  double b;
  double c;
  // Follows the link or does not: `stat` against `lstat`, `link` against
  // `symlink`, `utimes` against `lutimes`.
  int32_t nofollow;
  // Which of node's own errors this call raises when handed a directory.
  int32_t on_dir;
  // The UTF-16 length of `data`, counted on the pool thread while the bytes
  // were still in cache. The loop thread would otherwise walk the whole buffer
  // again to answer `.length`.
  int64_t u16;
  int32_t append;
  // Whether the read owes the UTF-8 pass. A `Buffer` is handed back as it
  // lies, so it does not.
  int32_t raw;
  int err;
  const char *call;
  enum FsForm form;
} FsWork;

// Defined with the sync half further down and used by both, so that there is
// one recursive delete, one recursive make and one in-kernel copy rather than
// a second of each on the pool thread.
static int copy_bytes(int in, int out, off_t size);
static void rm_tree(const char *p);
static int mkdir_p(const char *p, mode_t mode);
static int cp_one(const char *from, const char *to, const struct stat *st,
                  int force, int eexist, char *bad, size_t bad_n, char *bad2,
                  size_t bad2_n, enum FsForm *form);
static int cp_tree(const char *root_from, const char *root_to, int force,
                   int eexist, char *bad, size_t bad_n, char *bad2,
                   size_t bad2_n, enum FsForm *form);

// What a `readdir` walked. Defined with the walk further down and named here
// because the work carries one and `fs_free` gives it back.
typedef struct DirList DirList;
static DirList *dirlist_new(void);
static void dirlist_free(DirList *l);
static int walk_dir(const char *root, int recursive, DirList *out);
static TsArray *dirlist_names(const DirList *l);
static TsArray *dirlist_dirents(const DirList *l);

// Called on the loop thread, which is where the payload's reference has to go
// back.
static void fs_free(FsWork *f) {
  for (int64_t i = 0; i < f->count; i++) free(f->names[i]);
  free(f->names);
  free(f->path);
  free(f->dest);
  if (f->data) tsi_big_free(f->data, (size_t)f->len + 1);
  if (f->payload) ts_str_drop(f->payload);
  if (f->walked) {
    dirlist_free(f->walked);
    free(f->walked);
  }
  if (f->bytes) ts_array_drop(f->bytes);
  if (f->enc) ts_str_drop(f->enc);
  if (f->handle) ts_fh_drop(f->handle);
  if (f->dir) ts_dir_drop(f->dir);
  free(f);
}

static void fs_fail(FsWork *f, const char *call, enum FsForm form) {
  f->err = errno ? errno : EIO;
  f->call = call;
  f->form = form;
}

// True when the work failed, in which case the promise has been rejected with
// the message node would have printed and there is nothing left to build.
static int fs_rejected(FsWork *f) {
  if (!f->err) return 0;
  const char *code;
  const char *text;
  tsi_uv_error(f->err, &code, &text);
  char msg[4096];
  switch (f->form) {
    case FS_TWO_PATHS:
      snprintf(msg, sizeof msg, "%s: %s, %s '%s' -> '%s'", code, text, f->call,
               f->path, f->dest ? f->dest : "");
      break;
    case FS_BARE:
      snprintf(msg, sizeof msg, "%s: %s, %s", code, text, f->call);
      break;
    // The two messages that are not built this way: node raises its own error
    // for a directory rather than passing the syscall's through, and the two
    // are not worded alike.
    case FS_RM_DIR:
      snprintf(msg, sizeof msg,
               "Path is a directory: rm returned EISDIR (is a directory) %s",
               f->path);
      break;
    // Every operation on a handle whose `close` already ran. Node answers its
    // own two words rather than the syscall's, with EBADF behind them.
    case FS_CLOSED:
      snprintf(msg, sizeof msg, "file closed");
      break;
    // **Node words these two differently in its two halves**, and the
    // contract is node's rather than consistency: `cpSync` says "Recursive
    // option not enabled" and names the source with a trailing slash, and
    // `fs/promises`'s `cp` says this. The same is true of the one below, which
    // names the destination root here and the file that already exists there.
    case FS_CP_DIR:
      snprintf(msg, sizeof msg,
               "Path is a directory: cp returned EISDIR (%s is a directory "
               "(not copied)) %s",
               f->path, f->path);
      break;
    // `errorOnExist` with `force` off, which is node's own error rather than
    // a syscall's: nothing failed, the caller asked to be told.
    case FS_CP_EXISTS:
      snprintf(msg, sizeof msg,
               "Target already exists: cp returned EEXIST (%s already exists) %s",
               f->dest, f->dest);
      break;
    case FS_CP_CYCLE:
      snprintf(msg, sizeof msg, "cannot overwrite %s with %s", f->path,
               f->dest);
      break;
    default:
      snprintf(msg, sizeof msg, "%s: %s, %s '%s'", code, text, f->call, f->path);
      break;
  }
  if (f->form == FS_ONE_PATH || f->form == FS_TWO_PATHS || f->form == FS_BARE) {
    const TsSysCall call = {
        .syscall = f->call,
        .path = f->form == FS_BARE ? NULL : f->path,
        .dest = f->form == FS_TWO_PATHS ? f->dest : NULL,
    };
    void *err = tsi_system_error(msg, f->err, &call);
    if (err) {
      tsi_promise_reject_owned(f->promise, err);
      return 1;
    }
  }
  tsi_promise_settle_error(f->promise, msg);
  return 1;
}

static char *fs_dup(TsString *s) {
  const char *p = s ? tsi_cstr(s) : "";
  char *out = strdup(p ? p : "");
  if (!out) trap("out of memory starting a file operation");
  return out;
}

// The work item, its promise, and the reference the awaiter gets. One
// reference is the work's and one is the caller's, exactly as a settled
// promise expects.
static FsWork *fs_new(TsPromise *promise) {
  FsWork *f = calloc(1, sizeof *f);
  if (!f) trap("out of memory starting a file operation");
  f->promise = promise;
  ts_promise_dup(promise);
  return f;
}

static TsPromise *fs_start(FsWork *f, void (*run)(TsWork *),
                           void (*done)(TsWork *)) {
  f->w.run = run;
  f->w.done = done;
  TsPromise *p = f->promise;
  if (!tsi_loop_submit(&f->w)) {
    tsi_promise_settle_error(p, "could not start a file operation");
    ts_promise_drop(p);
    fs_free(f);
  }
  return p;
}

// The completion every call that answers `Promise<void>` shares: there is
// nothing to build, so all that is left is which way it settles.
static void void_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) tsi_promise_settle_void(f->promise);
  ts_promise_drop(f->promise);
  fs_free(f);
}

// ---------------------------------------------------------------- readFile

// The pass a string read owes and a byte read does not.
//
// Bytes that are not UTF-8 become U+FFFD the way node's do, and the walk that
// finds them is the walk that counts the UTF-16 length, so a file that is
// valid pays for one and gets the other. A `Buffer` is handed back as it lies,
// so `raw` skips both: `readFile` with no encoding is one pass over the bytes
// rather than two.
//
// Answers the buffer to keep, or NULL where a repair could not be allocated,
// having recorded the failure. The buffer it answers is always exactly
// `*got + 1` long, which is what lets `fs_free` give it back knowing only the
// length.
static char *fs_decoded(FsWork *f, char *buf, size_t cap, size_t *got) {
  if (f->raw) {
    f->u16 = 0;
    return buf;
  }
  int64_t u16 = tsi_utf8_measure(buf, *got);
  if (u16 >= 0) {
    f->u16 = u16;
    return buf;
  }
  size_t fixed_n = 0;
  int64_t fixed_u = 0;
  char *fixed = tsi_utf8_repair(buf, *got, &fixed_n, &fixed_u);
  tsi_big_free(buf, cap + 1);
  if (!fixed) {
    f->err = ENOMEM;
    f->call = "read";
    f->form = FS_BARE;
    return NULL;
  }
  *got = fixed_n;
  f->u16 = fixed_u;
  return fixed;
}

// What a write is writing: a string's UTF-8 or a typed array's bytes. Both are
// counted values the loop thread put here and holds a reference to; the pool
// thread reads the bytes and nothing else.
static const char *fs_payload(const FsWork *f) {
  if (f->bytes) return f->bytes->data;
  return f->payload ? tsi_utf8(f->payload) : "";
}

static void read_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  int fd = open(f->path, O_RDONLY | O_CLOEXEC);
  if (fd < 0) {
    fs_fail(f, "open", FS_ONE_PATH);
    return;
  }
  struct stat st;
  if (fstat(fd, &st) != 0) {
    fs_fail(f, "fstat", FS_ONE_PATH);
    close(fd);
    return;
  }
  // Read start to end, which on Linux is worth telling the kernel: it is one
  // cheap call and the readahead it turns on is measurable on a cold file.
  // macOS spells the same thing `F_RDAHEAD`, and there it is not worth it: no
  // measurable gain, against a syscall that costs as much as the read.
#if defined(POSIX_FADV_SEQUENTIAL)
  posix_fadvise(fd, 0, 0, POSIX_FADV_SEQUENTIAL);
#endif
  // A regular file with a size is read in one call and believed. Anything
  // else has no size to believe: a pipe reports none, and a Linux `/proc`
  // entry reports zero and then hands over kilobytes, so those grow instead.
  //
  // Believing it is worth two syscalls and two copies of the file, which is
  // not a figure of speech. Reading until `read` answers zero means one more
  // `read` than there were bytes to get, and making room for that read grows
  // the buffer to twice the file and then trims it back, copying the whole
  // thing each way. `fstat` is what buys all of that back.
  //
  // One `read` for the whole of it rather than a chunk at a time, too:
  // chunking to keep the scan that follows in cache was measured and is
  // slower, because the scan runs at 400 GB/s against the read's 9 and has
  // nothing to buy back.
  int sized = S_ISREG(st.st_mode) && st.st_size > 0;
  size_t cap = sized ? (size_t)st.st_size : 4096;
  char *buf = tsi_big_alloc(cap + 1);
  if (!buf) {
    f->err = ENOMEM;
    f->call = "read";
    f->form = FS_BARE;
    close(fd);
    return;
  }
  size_t got = 0;
  for (;;) {
    if (got == cap) {
      // The size was authoritative and has been read, so the `read` that would
      // only confirm the end is skipped.
      if (sized) break;
      size_t next = cap * 2;
      char *bigger = realloc(buf, next + 1);
      if (!bigger) {
        tsi_big_free(buf, cap + 1);
        f->err = ENOMEM;
        f->call = "read";
        f->form = FS_BARE;
        close(fd);
        return;
      }
      buf = bigger;
      cap = next;
    }
    ssize_t n = read(fd, buf + got, cap - got);
    if (n < 0) {
      if (errno == EINTR) continue;
      // Named, which is the shape reading a directory takes:
      // `EISDIR: illegal operation on a directory, read 'dir'`. Node printed
      // that one without the path until 26, and the same failure through a
      // `FileHandle` still has none, because there a descriptor is all there
      // is to name.
      fs_fail(f, "read", FS_ONE_PATH);
      tsi_big_free(buf, cap + 1);
      close(fd);
      return;
    }
    if (n == 0) break;
    got += (size_t)n;
  }
  // Only the grown path can be holding more than it filled, and it is trimmed
  // to what was actually read. Every owned string's buffer is exactly its
  // length plus a terminator, which is what lets the release give back what
  // was taken without carrying a second size around.
  if (cap != got) {
    char *fitted = realloc(buf, got + 1);
    if (fitted) buf = fitted;
    cap = got;
  }
  buf[got] = 0;
  close(fd);
  // Decoded here rather than on the loop thread. It is plain memory, so it
  // belongs on this thread exactly as the read does, and it leaves the loop
  // thread with nothing to do but wrap a pointer.
  buf = fs_decoded(f, buf, cap, &got);
  if (!buf) return;
  f->data = buf;
  f->len = (int64_t)got;
}

static void read_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) {
    // Adopted rather than copied. The bytes are already in a block of their
    // own and the string can own that block directly, so the loop thread does
    // no work here at all beyond wrapping a pointer.
    TsString *s = tsi_str_own(f->data, f->len, f->u16);
    f->data = NULL;
    tsi_promise_settle_str(f->promise, s);
  }
  ts_promise_drop(f->promise);
  fs_free(f);
}

TsPromise *ts_read_file_async(TsString *path) {
  FsWork *f = fs_new(tsi_promise_for_str());
  f->path = fs_dup(path);
  return fs_start(f, read_run, read_done);
}

// The completion both byte-shaped reads share: a `Buffer` where no encoding
// was asked for, and that `Buffer`'s spelling where one was.
//
// Copied here rather than adopted, which the string form above does not have
// to do. A `TsArray`'s payload is the allocator's and a pool thread may not
// call it, so the bytes are read into a block of plain memory there and moved
// into a counted one here. That is one pass, and the pass the string form
// spends measuring UTF-16 is the pass this one spends copying.
static void read_bytes_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) {
    TsArray *a = ts_array_new(1, f->len, NULL);
    if (f->len > 0) memcpy(a->data, f->data, (size_t)f->len);
    if (f->enc) {
      TsString *s = ts_buf_to_str(a, f->enc, 0, (double)f->len);
      ts_array_drop(a);
      tsi_promise_settle_str(f->promise, s);
    } else {
      tsi_promise_settle_array(f->promise, a);
    }
  }
  ts_promise_drop(f->promise);
  fs_free(f);
}

// `readFile(path)` with no encoding, which node answers with a `Buffer`.
TsPromise *ts_read_file_bytes_async(TsString *path) {
  FsWork *f = fs_new(tsi_promise_for_array());
  f->path = fs_dup(path);
  f->raw = 1;
  return fs_start(f, read_run, read_bytes_done);
}

// And with one that is not UTF-8. The decode is
// `Buffer.prototype.toString`'s, so hex, base64, latin1 and UTF-16 all read
// the way node reads them without a second implementation of any of them.
TsPromise *ts_read_file_enc_async(TsString *path, TsString *enc) {
  FsWork *f = fs_new(tsi_promise_for_str());
  f->path = fs_dup(path);
  f->raw = 1;
  if (enc) {
    ts_str_dup(enc);
    f->enc = enc;
  }
  return fs_start(f, read_run, read_bytes_done);
}

// ------------------------------------------------- writeFile / appendFile

// Overwritten in place and shortened only if there is something to shorten,
// rather than emptied first by `O_TRUNC`.
//
// `O_TRUNC` frees every page the file had before a single byte is written, and
// the write then allocates them all again. Overwriting touches each page once,
// and the old length says whether anything is left over to cut. Measured at
// 4 MB a write, a hundred writes: 95 ms for `O_TRUNC`, 58 for truncating
// afterwards unconditionally, 52 for asking first. The file that results is
// byte for byte the same, and none of the three is atomic against another
// process reading, which node does not promise either.
static void write_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  int flags = O_WRONLY | O_CREAT | O_CLOEXEC | (f->append ? O_APPEND : 0);
  int fd = open(f->path, flags, 0666);
  if (fd < 0) {
    fs_fail(f, "open", FS_ONE_PATH);
    return;
  }
  // Appending never shortens anything, so it is the one form with no tail to
  // think about.
  off_t before = 0;
  if (!f->append) {
    struct stat st;
    if (fstat(fd, &st) == 0) before = st.st_size;
  }
  const char *bytes = fs_payload(f);
  size_t off = 0;
  while (off < (size_t)f->len) {
    ssize_t n = write(fd, bytes + off, (size_t)f->len - off);
    if (n < 0) {
      if (errno == EINTR) continue;
      fs_fail(f, "write", FS_BARE);
      close(fd);
      return;
    }
    off += (size_t)n;
  }
  if (before > (off_t)f->len && ftruncate(fd, (off_t)f->len) != 0) {
    fs_fail(f, "ftruncate", FS_ONE_PATH);
  }
  close(fd);
}

// The one place a pool thread reads through a counted pointer, and the reason
// it is allowed here and nowhere else: the string is flattened and its count
// raised on this thread, before the work is handed over, so the pool thread
// only ever loads bytes from a buffer that cannot move or be freed underneath
// it. The reference goes back in `fs_free`, on the loop thread.
//
// What the rule in `pool.h` forbids is *allocating* off the loop thread, the
// bump allocator being one unlocked global. Copying the payload to obey the
// letter of it would double the cost of every large write.
// `writeFile`/`appendFile` given a typed array rather than a string, which is
// what a program with bytes in hand has. The reference is held across the work
// so the array cannot be collected underneath the pool thread.
TsPromise *ts_write_file_bytes_async(TsString *path, TsArray *data, int32_t append) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  f->append = append;
  f->len = data ? data->len * data->elem_size : 0;
  if (data) {
    ts_array_dup(data);
    f->bytes = data;
  }
  return fs_start(f, write_run, void_done);
}

TsPromise *ts_write_file_async(TsString *path, TsString *data, int32_t append) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  f->append = append;
  f->len = data ? data->len : 0;
  if (data) {
    // Flattened here: a rope has no bytes to point at until it is, and
    // flattening allocates.
    // What is written is UTF-8, made here where the string was handed over
    // rather than on the thread that writes it.
    tsi_utf8(data);
    ts_str_dup(data);
    f->payload = data;
  }
  return fs_start(f, write_run, void_done);
}

// --------------------------------------------- unlink / rm / rmdir / mkdir

static void unlink_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (unlink(f->path) != 0) fs_fail(f, "unlink", FS_ONE_PATH);
}

TsPromise *ts_unlink_async(TsString *path) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  return fs_start(f, unlink_run, void_done);
}

// `rm` is not `unlink` with another name: node stats first, so a missing path
// is reported against `lstat`, and a directory without `recursive` is an error
// of node's own rather than the one the syscall would have given.
// `recursive` travels as `append` and `force` as `nofollow`, both being spare
// flags on the work. The sync half's tree walk is what does the deleting, so
// there is one recursive delete here rather than two.
static void rm_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  struct stat st;
  if (lstat(f->path, &st) != 0) {
    if (f->nofollow && errno == ENOENT) return;
    fs_fail(f, "lstat", FS_ONE_PATH);
    return;
  }
  if (S_ISDIR(st.st_mode)) {
    if (!f->append) {
      f->err = EISDIR;
      f->call = "rm";
      f->form = FS_RM_DIR;
      return;
    }
    rm_tree(f->path);
    return;
  }
  if (unlink(f->path) != 0 && !(f->nofollow && errno == ENOENT))
    fs_fail(f, "unlink", FS_ONE_PATH);
}

TsPromise *ts_rm_async(TsString *path, int64_t on_dir, int32_t recursive,
                       int32_t force) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  f->on_dir = (int32_t)on_dir;
  f->append = recursive;
  f->nofollow = force;
  return fs_start(f, rm_run, void_done);
}

static void rmdir_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (rmdir(f->path) != 0) fs_fail(f, "rmdir", FS_ONE_PATH);
}

TsPromise *ts_rmdir_async(TsString *path) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  return fs_start(f, rmdir_run, void_done);
}

// Node's `mkdir` without `recursive` reports EEXIST rather than swallowing it,
// so this does not take the flag `mkdirSync` does.
static void mkdir_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  mode_t m = (mode_t)f->a;
  if (f->append) {
    if (mkdir_p(f->path, m) != 0) fs_fail(f, "mkdir", FS_ONE_PATH);
    return;
  }
  if (mkdir(f->path, m) != 0) fs_fail(f, "mkdir", FS_ONE_PATH);
}

TsPromise *ts_mkdir_async(TsString *path, int32_t recursive, double mode) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  f->append = recursive;
  f->a = mode;
  return fs_start(f, mkdir_run, void_done);
}

static void access_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (access(f->path, F_OK) != 0) fs_fail(f, "access", FS_ONE_PATH);
}

TsPromise *ts_access_async(TsString *path) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  return fs_start(f, access_run, void_done);
}

// ------------------------------------------------------- rename / copyFile

static void rename_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (rename(f->path, f->dest) != 0) fs_fail(f, "rename", FS_TWO_PATHS);
}

TsPromise *ts_rename_async(TsString *from, TsString *to) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(from);
  f->dest = fs_dup(to);
  return fs_start(f, rename_run, void_done);
}

// The same copy the sync half does, and for the same two reasons it was not:
// the destination takes the **source's** mode rather than a fixed `0666`,
// which is what node's `copyFile` promises, and the bytes go through
// `copy_bytes` so that the in-kernel copy is tried here too. This used to be
// its own read and write loop at `0666`.

static void copy_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  int in = open(f->path, O_RDONLY | O_CLOEXEC);
  if (in < 0) {
    fs_fail(f, "copyfile", FS_TWO_PATHS);
    return;
  }
  struct stat st;
  if (fstat(in, &st) != 0) {
    fs_fail(f, "copyfile", FS_TWO_PATHS);
    close(in);
    return;
  }
  int out = open(f->dest, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC,
                 st.st_mode & 0777);
  if (out < 0) {
    fs_fail(f, "copyfile", FS_TWO_PATHS);
    close(in);
    return;
  }
  if (copy_bytes(in, out, st.st_size) != 0) fs_fail(f, "copyfile", FS_TWO_PATHS);
  close(in);
  close(out);
}

TsPromise *ts_copy_file_async(TsString *from, TsString *to) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(from);
  f->dest = fs_dup(to);
  return fs_start(f, copy_run, void_done);
}

// ----------------------------------------------------------------- readdir

// The pool thread walks; the completion builds. Which of the two shapes it
// builds is `f->raw`, reused here as "answer `Dirent`s": both halves of
// `readdir` take the same two options and the walk is the same walk, so this
// is the same code the sync half runs with a different consumer at the end.
static void readdir_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  DirList *l = dirlist_new();
  if (!l) {
    f->err = ENOMEM;
    f->call = "scandir";
    f->form = FS_ONE_PATH;
    return;
  }
  int err = walk_dir(f->path, f->append, l);
  if (err) {
    dirlist_free(l);
    free(l);
    f->err = err;
    f->call = "scandir";
    f->form = FS_ONE_PATH;
    return;
  }
  f->walked = l;
}

static void readdir_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) {
    TsArray *out = f->raw ? dirlist_dirents(f->walked) : dirlist_names(f->walked);
    tsi_promise_settle_array(f->promise, out);
  }
  ts_promise_drop(f->promise);
  fs_free(f);
}

// `recursive` travels as `append` and `withFileTypes` as `raw`, both being
// spare flags on the work rather than two more fields for one call.
TsPromise *ts_readdir_async(TsString *path, int32_t recursive, int32_t types) {
  FsWork *f = fs_new(tsi_promise_for_array());
  f->path = fs_dup(path);
  f->append = recursive;
  f->raw = types;
  return fs_start(f, readdir_run, readdir_done);
}

// ------------------------------------------------------- the metadata half

static void stat_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fs_stat_of(f->path, -1, f->nofollow, &f->st) != 0)
    fs_fail(f, f->nofollow ? "lstat" : "stat", FS_ONE_PATH);
}

static void stats_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) tsi_promise_settle_ptr(f->promise, stats_new(&f->st));
  ts_promise_drop(f->promise);
  fs_free(f);
}

TsPromise *ts_stat_async(TsString *path, int32_t nofollow) {
  FsWork *f = fs_new(tsi_promise_for(&ts_elem_stats));
  f->path = fs_dup(path);
  f->nofollow = nofollow;
  return fs_start(f, stat_run, stats_done);
}

// ------------------------------------------------------------------ open
//
// Node's own flag spellings, which are what a program writes. An unknown one
// is its own error rather than whatever `open` would have made of it.
static int open_flags(const char *flag, int *out) {
  if (!strcmp(flag, "r")) return *out = O_RDONLY, 1;
  if (!strcmp(flag, "r+")) return *out = O_RDWR, 1;
  if (!strcmp(flag, "rs") || !strcmp(flag, "sr"))
    return *out = O_RDONLY | O_SYNC, 1;
  if (!strcmp(flag, "rs+") || !strcmp(flag, "sr+"))
    return *out = O_RDWR | O_SYNC, 1;
  if (!strcmp(flag, "w")) return *out = O_TRUNC | O_CREAT | O_WRONLY, 1;
  if (!strcmp(flag, "wx") || !strcmp(flag, "xw"))
    return *out = O_TRUNC | O_CREAT | O_WRONLY | O_EXCL, 1;
  if (!strcmp(flag, "w+")) return *out = O_TRUNC | O_CREAT | O_RDWR, 1;
  if (!strcmp(flag, "wx+") || !strcmp(flag, "xw+"))
    return *out = O_TRUNC | O_CREAT | O_RDWR | O_EXCL, 1;
  if (!strcmp(flag, "a")) return *out = O_APPEND | O_CREAT | O_WRONLY, 1;
  if (!strcmp(flag, "ax") || !strcmp(flag, "xa"))
    return *out = O_APPEND | O_CREAT | O_WRONLY | O_EXCL, 1;
  if (!strcmp(flag, "a+")) return *out = O_APPEND | O_CREAT | O_RDWR, 1;
  if (!strcmp(flag, "ax+") || !strcmp(flag, "xa+"))
    return *out = O_APPEND | O_CREAT | O_RDWR | O_EXCL, 1;
  return 0;
}

static void open_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  int fd = open(f->path, (int)f->a | O_CLOEXEC, 0666);
  if (fd < 0) {
    fs_fail(f, "open", FS_ONE_PATH);
    return;
  }
  f->descriptor = fd;
}

static void handle_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) {
    tsi_promise_settle_ptr(f->promise, fh_new(f->descriptor));
  } else if (f->descriptor >= 0) {
    close(f->descriptor);
  }
  ts_promise_drop(f->promise);
  fs_free(f);
}

TsPromise *ts_open_async(TsString *path, TsString *flag) {
  FsWork *f = fs_new(tsi_promise_for(&ts_elem_fh));
  f->path = fs_dup(path);
  f->descriptor = -1;
  int flags = 0;
  const char *spelling = flag ? tsi_cstr(flag) : "r";
  if (!open_flags(spelling ? spelling : "r", &flags)) {
    char msg[256];
    snprintf(msg, sizeof msg, "Unknown file open flag: %s",
             spelling ? spelling : "");
    TsPromise *p = f->promise;
    tsi_promise_settle_error(p, msg);
    ts_promise_drop(p);
    fs_free(f);
    return p;
  }
  f->a = (double)flags;
  return fs_start(f, open_run, handle_done);
}

// -------------------------------------------------- the rest of the surface

static void chmod_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (chmod(f->path, (mode_t)f->a) != 0) fs_fail(f, "chmod", FS_ONE_PATH);
}

TsPromise *ts_chmod_async(TsString *path, double mode) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  f->a = mode;
  return fs_start(f, chmod_run, void_done);
}

static void chown_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  int ok = f->nofollow ? lchown(f->path, (uid_t)f->a, (gid_t)f->b)
                       : chown(f->path, (uid_t)f->a, (gid_t)f->b);
  if (ok != 0) fs_fail(f, f->nofollow ? "lchown" : "chown", FS_ONE_PATH);
}

TsPromise *ts_chown_async(TsString *path, double uid, double gid,
                          int32_t nofollow) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  f->a = uid;
  f->b = gid;
  f->nofollow = nofollow;
  return fs_start(f, chown_run, void_done);
}

// `link(existing, new)` and `symlink(target, path)` take their two arguments
// in the same order, so one work item serves both.
static void link_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  int ok = f->nofollow ? symlink(f->path, f->dest) : link(f->path, f->dest);
  if (ok != 0) fs_fail(f, f->nofollow ? "symlink" : "link", FS_TWO_PATHS);
}

TsPromise *ts_link_async(TsString *from, TsString *to, int32_t symbolic) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(from);
  f->dest = fs_dup(to);
  f->nofollow = symbolic;
  return fs_start(f, link_run, void_done);
}

// The completion for the two that answer a path: `readlink` and `realpath`.
// The bytes crossed as plain memory and become a string here.
static void path_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) {
    tsi_promise_settle_str(f->promise, ts_str_new_lit(f->data ? f->data : ""));
  }
  ts_promise_drop(f->promise);
  fs_free(f);
}

static void readlink_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  size_t cap = 256;
  for (;;) {
    char *buf = malloc(cap + 1);
    if (!buf) {
      f->err = ENOMEM;
      f->call = "readlink";
      f->form = FS_ONE_PATH;
      return;
    }
    ssize_t n = readlink(f->path, buf, cap);
    if (n < 0) {
      free(buf);
      fs_fail(f, "readlink", FS_ONE_PATH);
      return;
    }
    // A result that exactly fills the buffer may have been truncated, and
    // `readlink` has no way to say which, so it is read again with room.
    if ((size_t)n < cap) {
      buf[n] = 0;
      f->data = buf;
      f->len = n;
      return;
    }
    free(buf);
    cap *= 2;
  }
}

TsPromise *ts_readlink_async(TsString *path) {
  FsWork *f = fs_new(tsi_promise_for_str());
  f->path = fs_dup(path);
  return fs_start(f, readlink_run, path_done);
}

static void realpath_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  char *resolved = realpath(f->path, NULL);
  if (!resolved) {
    fs_fail(f, "realpath", FS_ONE_PATH);
    return;
  }
  f->data = resolved;
  f->len = (int64_t)strlen(resolved);
}

TsPromise *ts_realpath_async(TsString *path) {
  FsWork *f = fs_new(tsi_promise_for_str());
  f->path = fs_dup(path);
  return fs_start(f, realpath_run, path_done);
}

// Node opens the path and truncates the descriptor, so a failure to reach the
// file is reported against `open` rather than against `truncate`.
static void truncate_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  int fd = open(f->path, O_WRONLY | O_CLOEXEC);
  if (fd < 0) {
    fs_fail(f, "open", FS_ONE_PATH);
    return;
  }
  if (ftruncate(fd, (off_t)f->a) != 0) fs_fail(f, "ftruncate", FS_ONE_PATH);
  close(fd);
}

TsPromise *ts_truncate_async(TsString *path, double length) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  f->a = length;
  return fs_start(f, truncate_run, void_done);
}

// Seconds since the epoch, which is what node takes when it is handed numbers.
// `utimensat` covers both forms, which `utimes` and `lutimes` do not: the
// second of those is not POSIX and is missing on some platforms.
static void utimes_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  struct timespec times[2];
  times[0].tv_sec = (time_t)f->a;
  times[0].tv_nsec = (long)((f->a - (double)(time_t)f->a) * 1e9);
  times[1].tv_sec = (time_t)f->b;
  times[1].tv_nsec = (long)((f->b - (double)(time_t)f->b) * 1e9);
  int flags = f->nofollow ? AT_SYMLINK_NOFOLLOW : 0;
  if (utimensat(AT_FDCWD, f->path, times, flags) != 0)
    fs_fail(f, f->nofollow ? "lutime" : "utime", FS_ONE_PATH);
}

TsPromise *ts_utimes_async(TsString *path, double atime, double mtime,
                           int32_t nofollow) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(path);
  f->a = atime;
  f->b = mtime;
  f->nofollow = nofollow;
  return fs_start(f, utimes_run, void_done);
}

// Six `X`s are what `mkdtemp` replaces, and the directory that was made is
// what comes back. The error names the generated path rather than the prefix,
// which is what node prints too.
static void mkdtemp_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  size_t n = strlen(f->path);
  char *tpl = malloc(n + 7);
  if (!tpl) {
    f->err = ENOMEM;
    f->call = "mkdtemp";
    f->form = FS_ONE_PATH;
    return;
  }
  memcpy(tpl, f->path, n);
  memcpy(tpl + n, "XXXXXX", 7);
  if (!mkdtemp(tpl)) {
    // The template has been overwritten with the name that was tried, which is
    // the one node names in the message.
    free(f->path);
    f->path = tpl;
    fs_fail(f, "mkdtemp", FS_ONE_PATH);
    return;
  }
  f->data = tpl;
  f->len = (int64_t)strlen(tpl);
}

TsPromise *ts_mkdtemp_async(TsString *prefix) {
  FsWork *f = fs_new(tsi_promise_for_str());
  f->path = fs_dup(prefix);
  return fs_start(f, mkdtemp_run, path_done);
}

// `cp` is `copyFile` that stats first, so a directory is refused the way node
// refuses it rather than however `open` happens to fail, and a missing source
// is reported against `lstat`.
// The same tree the sync half copies, on a pool thread. `recursive` travels as
// `append`, `force` as `nofollow` and `errorOnExist` as `raw`, all being spare
// flags on the work; the walk itself is `cp_tree` and there is one of it.
static void cp_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  struct stat st;
  if (lstat(f->path, &st) != 0) {
    fs_fail(f, "lstat", FS_ONE_PATH);
    return;
  }
  if (S_ISDIR(st.st_mode) && !f->append) {
    f->err = EISDIR;
    f->call = "cp";
    f->form = FS_CP_DIR;
    return;
  }
  if (!f->append) {
    copy_run(w);
    return;
  }
  char bad[4096] = {0};
  char bad2[4096] = {0};
  enum FsForm form = FS_ONE_PATH;
  int err = S_ISDIR(st.st_mode)
                ? cp_tree(f->path, f->dest, f->nofollow, f->raw, bad, sizeof bad,
                          bad2, sizeof bad2, &form)
                : cp_one(f->path, f->dest, &st, f->nofollow, f->raw, bad,
                         sizeof bad, bad2, sizeof bad2, &form);
  if (!err) return;
  f->err = err;
  f->call = "cp";
  f->form = form;
  // The two forms below print a path each from the work rather than from the
  // walk, so what the walk found is put where they read it.
  if (form == FS_CP_EXISTS) {
    // Node names the destination it was given rather than the file inside it
    // that already existed, which is the other half of the wording note above.
  } else if (form == FS_CP_CYCLE) {
    free(f->dest);
    f->dest = strdup(bad2);
    free(f->path);
    f->path = strdup(bad);
  } else if (bad[0]) {
    free(f->path);
    f->path = strdup(bad);
  }
}

TsPromise *ts_cp_async(TsString *from, TsString *to, int64_t on_dir,
                       int32_t recursive, int32_t force, int32_t error_on_exist) {
  FsWork *f = fs_new(tsi_promise_for_void());
  f->path = fs_dup(from);
  f->dest = fs_dup(to);
  f->on_dir = (int32_t)on_dir;
  f->append = recursive;
  f->nofollow = force;
  f->raw = error_on_exist;
  return fs_start(f, cp_run, void_done);
}

// ---------------------------------------------------- the descriptor half
//
// The same operations against an open descriptor rather than a path. A
// reference to the handle is held across the work, so the descriptor cannot be
// closed underneath the pool thread, and given back on the loop thread.

static FsWork *fh_work(TsFileHandle *h, TsPromise *promise) {
  FsWork *f = fs_new(promise);
  ts_fh_dup(h);
  f->handle = h;
  f->descriptor = h->fd;
  return f;
}

// Every one of these reports against a closed handle the way node does, which
// is not the way a syscall would: the message is two words of node's own.
static int fh_closed(FsWork *f) {
  if (f->descriptor >= 0) return 0;
  f->err = EBADF;
  f->call = "read";
  f->form = FS_CLOSED;
  return 1;
}

static void fh_close_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (f->descriptor < 0) return;
  if (close(f->descriptor) != 0) fs_fail(f, "close", FS_BARE);
}

static void fh_close_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  // Taken here rather than in the work: the handle is a counted value and the
  // loop thread is the only one that may touch one.
  if (f->handle) f->handle->fd = -1;
  void_done(w);
}

// Closing twice is not an error under node and the second one resolves.
TsPromise *ts_fh_close(TsFileHandle *h) {
  FsWork *f = fh_work(h, tsi_promise_for_void());
  return fs_start(f, fh_close_run, fh_close_done);
}

static void fh_read_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  struct stat st;
  if (fstat(f->descriptor, &st) != 0) {
    fs_fail(f, "fstat", FS_BARE);
    return;
  }
  size_t cap = S_ISREG(st.st_mode) && st.st_size > 0 ? (size_t)st.st_size : 4096;
  char *buf = tsi_big_alloc(cap + 1);
  if (!buf) {
    f->err = ENOMEM;
    f->call = "read";
    f->form = FS_BARE;
    return;
  }
  size_t got = 0;
  for (;;) {
    if (got == cap) {
      size_t next = cap * 2;
      char *bigger = realloc(buf, next + 1);
      if (!bigger) {
        tsi_big_free(buf, cap + 1);
        f->err = ENOMEM;
        f->call = "read";
        f->form = FS_BARE;
        return;
      }
      buf = bigger;
      cap = next;
    }
    ssize_t n = read(f->descriptor, buf + got, cap - got);
    if (n < 0) {
      if (errno == EINTR) continue;
      fs_fail(f, "read", FS_BARE);
      tsi_big_free(buf, cap + 1);
      return;
    }
    if (n == 0) break;
    got += (size_t)n;
  }
  if (cap != got) {
    char *fitted = realloc(buf, got + 1);
    if (fitted) buf = fitted;
    cap = got;
  }
  buf[got] = 0;
  buf = fs_decoded(f, buf, cap, &got);
  if (!buf) return;
  f->data = buf;
  f->len = (int64_t)got;
}

TsPromise *ts_fh_read_file(TsFileHandle *h) {
  FsWork *f = fh_work(h, tsi_promise_for_str());
  return fs_start(f, fh_read_run, read_done);
}

TsPromise *ts_fh_read_file_bytes(TsFileHandle *h) {
  FsWork *f = fh_work(h, tsi_promise_for_array());
  f->raw = 1;
  return fs_start(f, fh_read_run, read_bytes_done);
}

TsPromise *ts_fh_read_file_enc(TsFileHandle *h, TsString *enc) {
  FsWork *f = fh_work(h, tsi_promise_for_str());
  f->raw = 1;
  if (enc) {
    ts_str_dup(enc);
    f->enc = enc;
  }
  return fs_start(f, fh_read_run, read_bytes_done);
}

// Defined with the synchronous scatter-gather pair further down and used by
// both, so that there is one place that turns an array of buffers into an
// `iovec` list.
static int iov_of(TsArray *bufs, struct iovec *v, int max);

// The offset and length a positioned read or write was given, in node's own
// words: it checks the offset against the whole safe-integer range and the
// length against what is left of the buffer, and says which of the two failed
// and what it saw. The synchronous pair goes through this too, so the eight
// calls cannot word the same failure differently.
static void tsi_check_range(TsArray *buf, double offset, double length) {
  int64_t cap = buf ? buf->len * buf->elem_size : 0;
  char saw[40];
  char msg[160];
  // The number as JavaScript writes it, which is what node prints: `1e+21`
  // rather than the twenty-two digits `%f` would give.
  TsString *n = ts_num_to_str(!(offset >= 0) || offset > 9007199254740991.0
                                  ? offset
                                  : length);
  snprintf(saw, sizeof saw, "%s", tsi_cstr(n));
  ts_str_drop(n);
  if (!(offset >= 0) || offset > 9007199254740991.0) {
    snprintf(msg, sizeof msg,
             "The value of \"offset\" is out of range. It must be >= 0 && <= "
             "9007199254740991. Received %s",
             saw);
    tsi_throw_named("RangeError", msg);
  }
  int64_t left = cap - (int64_t)offset;
  if (!(length >= 0) || length > (double)left) {
    snprintf(msg, sizeof msg,
             "The value of \"length\" is out of range. It must be <= %lld. "
             "Received %s",
             (long long)left, saw);
    tsi_throw_named("RangeError", msg);
  }
}

// The four positioned calls. Each is one syscall on a pool thread, and the
// record the completion builds holds the caller's own buffer: the reference is
// taken on the loop thread, where taking one is safe.
//
// `a` is the offset into the buffer, `b` the length, `c` the position in the
// file, and `len` comes back holding what the syscall moved. `c < 0` is node's
// `null`: wherever the descriptor is, rather than a fixed offset.
static void fh_pread_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  int64_t off = (int64_t)f->a;
  int64_t want = (int64_t)f->b;
  ssize_t n;
  for (;;) {
    n = f->c < 0 ? read(f->descriptor, f->bytes->data + off, (size_t)want)
                 : pread(f->descriptor, f->bytes->data + off, (size_t)want,
                         (off_t)f->c);
    if (n >= 0) break;
    if (errno == EINTR) continue;
    fs_fail(f, "read", FS_BARE);
    return;
  }
  f->len = n;
}

static void fh_pwrite_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  int64_t off = (int64_t)f->a;
  int64_t want = (int64_t)f->b;
  const char *base =
      f->payload ? tsi_utf8(f->payload) + off : f->bytes->data + off;
  ssize_t n;
  for (;;) {
    n = f->c < 0 ? write(f->descriptor, base, (size_t)want)
                 : pwrite(f->descriptor, base, (size_t)want, (off_t)f->c);
    if (n >= 0) break;
    if (errno == EINTR) continue;
    fs_fail(f, "write", FS_BARE);
    return;
  }
  f->len = n;
}

// Reading the inner buffers' pointers is reading bytes, which is what a pool
// thread is allowed to do with a counted value; the outer array is held for
// the length of the work and holds them.
static void fh_readv_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  struct iovec v[64];
  int n = iov_of(f->bytes, v, 64);
  ssize_t got = f->c < 0 ? readv(f->descriptor, v, n)
                         : preadv(f->descriptor, v, n, (off_t)f->c);
  if (got < 0) {
    fs_fail(f, "read", FS_BARE);
    return;
  }
  f->len = got;
}

static void fh_writev_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  struct iovec v[64];
  int n = iov_of(f->bytes, v, 64);
  ssize_t put = f->c < 0 ? writev(f->descriptor, v, n)
                         : pwritev(f->descriptor, v, n, (off_t)f->c);
  if (put < 0) {
    fs_fail(f, "write", FS_BARE);
    return;
  }
  f->len = put;
}

#define FH_MOVED_DONE(fn, rec, field, count, src, dup)                        \
  static void fn(TsWork *w) {                                                 \
    FsWork *f = (FsWork *)w;                                                  \
    if (!fs_rejected(f)) {                                                    \
      rec *r = ts_alloc((int64_t)sizeof *r);                                  \
      r->field = f->src;                                                      \
      if (f->src) dup(f->src);                                                \
      r->count = (double)f->len;                                              \
      tsi_promise_settle_ptr(f->promise, r);                                  \
    }                                                                         \
    ts_promise_drop(f->promise);                                              \
    fs_free(f);                                                               \
  }

FH_MOVED_DONE(fh_read_done, TsRecFhRead, buffer, bytesRead, bytes, ts_array_dup)
FH_MOVED_DONE(fh_readv_done, TsRecFhReadv, buffers, bytesRead, bytes, ts_array_dup)
FH_MOVED_DONE(fh_write_done, TsRecFhWrite, buffer, bytesWritten, bytes, ts_array_dup)
FH_MOVED_DONE(fh_writev_done, TsRecFhWritev, buffers, bytesWritten, bytes,
              ts_array_dup)
FH_MOVED_DONE(fh_write_text_done, TsRecFhWriteText, buffer, bytesWritten,
              payload, ts_str_dup)

static TsPromise *fh_moved(TsFileHandle *h, TsArray *buf, double offset,
                           double length, double position,
                           const TsElemOps *ops, void (*run)(TsWork *),
                           void (*done)(TsWork *)) {
  tsi_check_range(buf, offset, length);
  FsWork *f = fh_work(h, tsi_promise_for(ops));
  int64_t off = (int64_t)offset;
  int64_t want = (int64_t)length;
  ts_array_dup(buf);
  f->bytes = buf;
  f->a = (double)off;
  f->b = (double)want;
  f->c = position;
  return fs_start(f, run, done);
}

TsPromise *ts_fh_read(TsFileHandle *h, TsArray *buf, double offset,
                      double length, double position, const TsElemOps *ops) {
  return fh_moved(h, buf, offset, length, position, ops, fh_pread_run,
                  fh_read_done);
}

TsPromise *ts_fh_write(TsFileHandle *h, TsArray *buf, double offset,
                       double length, double position, const TsElemOps *ops) {
  return fh_moved(h, buf, offset, length, position, ops, fh_pwrite_run,
                  fh_write_done);
}

// A string is written whole, its UTF-8 bytes being what node writes for the
// default encoding and the only one this spells.
TsPromise *ts_fh_write_text(TsFileHandle *h, TsString *data, double position,
                            const TsElemOps *ops) {
  FsWork *f = fh_work(h, tsi_promise_for(ops));
  if (data) {
    // What is written is UTF-8, made here where the string was handed over
    // rather than on the thread that writes it.
    tsi_utf8(data);
    ts_str_dup(data);
    f->payload = data;
  }
  f->a = 0;
  f->b = data ? (double)data->len : 0;
  f->c = position;
  return fs_start(f, fh_pwrite_run, fh_write_text_done);
}

static TsPromise *fh_vector(TsFileHandle *h, TsArray *bufs, double position,
                            const TsElemOps *ops, void (*run)(TsWork *),
                            void (*done)(TsWork *)) {
  FsWork *f = fh_work(h, tsi_promise_for(ops));
  if (bufs) {
    ts_array_dup(bufs);
    f->bytes = bufs;
  }
  f->c = position;
  return fs_start(f, run, done);
}

TsPromise *ts_fh_readv(TsFileHandle *h, TsArray *bufs, double position,
                       const TsElemOps *ops) {
  return fh_vector(h, bufs, position, ops, fh_readv_run, fh_readv_done);
}

TsPromise *ts_fh_writev(TsFileHandle *h, TsArray *bufs, double position,
                        const TsElemOps *ops) {
  return fh_vector(h, bufs, position, ops, fh_writev_run, fh_writev_done);
}

static void fh_write_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  // An append writes where the file ends now; a write puts the bytes where the
  // handle is and leaves whatever follows, which is what node does with a
  // descriptor rather than a path.
  if (f->append && (lseek)(f->descriptor, 0, SEEK_END) < 0) {
    fs_fail(f, "write", FS_BARE);
    return;
  }
  const char *bytes = fs_payload(f);
  size_t off = 0;
  while (off < (size_t)f->len) {
    ssize_t n = write(f->descriptor, bytes + off, (size_t)f->len - off);
    if (n < 0) {
      if (errno == EINTR) continue;
      fs_fail(f, "write", FS_BARE);
      return;
    }
    off += (size_t)n;
  }
}

TsPromise *ts_fh_write_file_bytes(TsFileHandle *h, TsArray *data, int32_t append) {
  FsWork *f = fh_work(h, tsi_promise_for_void());
  f->append = append;
  f->len = data ? data->len * data->elem_size : 0;
  if (data) {
    ts_array_dup(data);
    f->bytes = data;
  }
  return fs_start(f, fh_write_run, void_done);
}

TsPromise *ts_fh_write_file(TsFileHandle *h, TsString *data, int32_t append) {
  FsWork *f = fh_work(h, tsi_promise_for_void());
  f->append = append;
  f->len = data ? data->len : 0;
  if (data) {
    // What is written is UTF-8, made here where the string was handed over
    // rather than on the thread that writes it.
    tsi_utf8(data);
    ts_str_dup(data);
    f->payload = data;
  }
  return fs_start(f, fh_write_run, void_done);
}

static void fh_stat_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  if (fs_stat_of(NULL, f->descriptor, 0, &f->st) != 0) fs_fail(f, "fstat", FS_BARE);
}

TsPromise *ts_fh_stat(TsFileHandle *h) {
  FsWork *f = fh_work(h, tsi_promise_for(&ts_elem_stats));
  return fs_start(f, fh_stat_run, stats_done);
}

static void fh_truncate_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  if (ftruncate(f->descriptor, (off_t)f->a) != 0)
    fs_fail(f, "ftruncate", FS_BARE);
}

TsPromise *ts_fh_truncate(TsFileHandle *h, double length) {
  FsWork *f = fh_work(h, tsi_promise_for_void());
  f->a = length;
  return fs_start(f, fh_truncate_run, void_done);
}

static void fh_chmod_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  if (fchmod(f->descriptor, (mode_t)f->a) != 0) fs_fail(f, "fchmod", FS_BARE);
}

TsPromise *ts_fh_chmod(TsFileHandle *h, double mode) {
  FsWork *f = fh_work(h, tsi_promise_for_void());
  f->a = mode;
  return fs_start(f, fh_chmod_run, void_done);
}

static void fh_chown_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  if (fchown(f->descriptor, (uid_t)f->a, (gid_t)f->b) != 0)
    fs_fail(f, "fchown", FS_BARE);
}

TsPromise *ts_fh_chown(TsFileHandle *h, double uid, double gid) {
  FsWork *f = fh_work(h, tsi_promise_for_void());
  f->a = uid;
  f->b = gid;
  return fs_start(f, fh_chown_run, void_done);
}

static void fh_utimes_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  struct timespec times[2];
  times[0].tv_sec = (time_t)f->a;
  times[0].tv_nsec = (long)((f->a - (double)(time_t)f->a) * 1e9);
  times[1].tv_sec = (time_t)f->b;
  times[1].tv_nsec = (long)((f->b - (double)(time_t)f->b) * 1e9);
  if (futimens(f->descriptor, times) != 0) fs_fail(f, "futime", FS_BARE);
}

TsPromise *ts_fh_utimes(TsFileHandle *h, double atime, double mtime) {
  FsWork *f = fh_work(h, tsi_promise_for_void());
  f->a = atime;
  f->b = mtime;
  return fs_start(f, fh_utimes_run, void_done);
}

static void fh_sync_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (fh_closed(f)) return;
  // `fdatasync` writes the data without the metadata that only describes when
  // it was written. macOS spells it `F_FULLFSYNC` or not at all, so the plain
  // one stands in there.
#if defined(__linux__)
  int ok = f->append ? fdatasync(f->descriptor) : fsync(f->descriptor);
#else
  int ok = fsync(f->descriptor);
#endif
  if (ok != 0) fs_fail(f, f->append ? "fdatasync" : "fsync", FS_BARE);
}

TsPromise *ts_fh_sync(TsFileHandle *h, int32_t data_only) {
  FsWork *f = fh_work(h, tsi_promise_for_void());
  f->append = data_only;
  return fs_start(f, fh_sync_run, void_done);
}

// ------------------------------------------------------------- the sync half
//
// The same syscalls the promise half runs on a pool thread, run here on the
// one that asked, and the same messages: a failure is a thrown `Error` whose
// text is `code: words, syscall 'path'`, which is node's. The sync surface
// used to be four functions in `sys.c` with messages of their own
// ("ENOENT: cannot open '/x': No such file or directory"), so the same missing
// file read differently depending on which half of `fs` a program used.

// The failure, as node words it. `dest` is for the two-path calls and NULL
// otherwise; `form` picks between the shapes `fs_rejected` builds.
[[noreturn]] static void fs_throw(int err, const char *call, enum FsForm form,
                                  const char *path, const char *dest) {
  const char *code;
  const char *text;
  tsi_uv_error(err ? err : EIO, &code, &text);
  char msg[4096];
  switch (form) {
    case FS_TWO_PATHS:
      snprintf(msg, sizeof msg, "%s: %s, %s '%s' -> '%s'", code, text, call,
               path, dest ? dest : "");
      break;
    case FS_BARE:
      snprintf(msg, sizeof msg, "%s: %s, %s", code, text, call);
      break;
    case FS_RM_DIR:
      snprintf(msg, sizeof msg,
               "Path is a directory: rm returned EISDIR (is a directory) %s",
               path);
      break;
    case FS_CP_DIR:
      snprintf(msg, sizeof msg,
               "Recursive option not enabled, cannot copy a directory: %s/",
               path);
      break;
    case FS_CP_EXISTS:
      snprintf(msg, sizeof msg,
               "[ERR_FS_CP_EEXIST]: Target already exists: cp returned EEXIST "
               "(%s already exists)",
               dest ? dest : path);
      break;
    case FS_CP_TARGET:
      snprintf(msg, sizeof msg,
               "Target already exists: cp returned EEXIST (%s already exists) %s",
               path, path);
      break;
    // A link in the destination pointing at somewhere the source is inside of.
    // Replacing it would put the copy under its own source, which is a cycle,
    // so node refuses it by name and so does this.
    case FS_CP_CYCLE:
      snprintf(msg, sizeof msg, "cannot overwrite %s with %s", path,
               dest ? dest : "");
      break;
    default:
      snprintf(msg, sizeof msg, "%s: %s, %s '%s'", code, text, call, path);
      break;
  }
  if (form == FS_ONE_PATH || form == FS_TWO_PATHS || form == FS_BARE) {
    const TsSysCall sys = {
        .syscall = call,
        .path = form == FS_BARE ? NULL : path,
        .dest = form == FS_TWO_PATHS ? dest : NULL,
    };
    tsi_throw_system(msg, err ? err : EIO, &sys);
  }
  tsi_throw_named("Error", msg);
}

#define FS_FAIL(call, path) fs_throw(errno, (call), FS_ONE_PATH, (path), NULL)

TsString *ts_read_file(TsString *path) {
  const char *p = tsi_cstr(path);
  int fd = open(p, O_RDONLY | O_CLOEXEC);
  if (fd < 0) FS_FAIL("open", p);
  struct stat st;
  if (fstat(fd, &st) != 0) {
    int e = errno;
    close(fd);
    fs_throw(e, "fstat", FS_ONE_PATH, p, NULL);
  }
  // A directory opens and then reads EISDIR, which is what node reports
  // against `read`; asking here rather than finding out at the read is what
  // makes the message name the same call node's does.
  if (S_ISDIR(st.st_mode)) {
    close(fd);
    fs_throw(EISDIR, "read", FS_ONE_PATH, p, NULL);
  }
  // `st_size` is a hint rather than an answer: a file under `/proc` reports
  // zero and still reads, and one being written to grows. The buffer doubles
  // from whichever of the two is larger.
  size_t cap = st.st_size > 0 ? (size_t)st.st_size + 1 : 8192;
  char *buf = tsi_big_alloc(cap);
  if (!buf) {
    close(fd);
    fs_throw(ENOMEM, "read", FS_ONE_PATH, p, NULL);
  }
  size_t len = 0;
  for (;;) {
    if (len + 1 >= cap) {
      size_t next = cap * 2;
      char *bigger = tsi_big_alloc(next);
      if (!bigger) {
        tsi_big_free(buf, cap);
        close(fd);
        fs_throw(ENOMEM, "read", FS_ONE_PATH, p, NULL);
      }
      memcpy(bigger, buf, len);
      tsi_big_free(buf, cap);
      buf = bigger;
      cap = next;
    }
    ssize_t n = read(fd, buf + len, cap - len - 1);
    if (n < 0) {
      if (errno == EINTR) continue;
      int e = errno;
      tsi_big_free(buf, cap);
      close(fd);
      fs_throw(e, "read", FS_ONE_PATH, p, NULL);
    }
    if (n == 0) break;
    len += (size_t)n;
  }
  close(fd);
  buf[len] = 0;
  return tsi_str_own(buf, (int64_t)len, u16_len_of(buf, (int64_t)len));
}

// `readFileSync(path)` with no encoding, which node answers with a `Buffer`.
//
// Read **into the array's own payload** rather than through a staging buffer.
// `fstat` says how big the file is, the allocator hands back pages that are
// already zero for anything large enough to be worth mmapping, and the two
// passes the string form owes -- measuring the UTF-16 length and repairing
// what is not UTF-8 -- a `Buffer` does not owe at all. So this is one
// allocation, one `read`, and no copy, where the string form is one
// allocation, one `read`, one walk and an adopt.
// `process.loadEnvFile([path])`, which is `util.parseEnv` over a file with the
// result put into `process.env`.
//
// A name the environment already carries wins, which is what makes a `.env` a
// default rather than an override and is node's own answer: setting
// `process.env.X` and then loading a file that names `X` leaves the first
// value there. A missing file is the syscall's error the way every other read
// here reports one.
TsMap *ts_env(void);
TsMap *ts_parse_env(TsString *text);

void ts_load_env_file(TsString *path) {
  TsString *text = ts_read_file(path);
  TsMap *parsed = ts_parse_env(text);
  ts_str_drop(text);
  TsMap *env = ts_env();
  for (int64_t i = 0; i < tsi_map_slots(parsed); i++) {
    TsString *key = NULL;
    void *value = NULL;
    if (!tsi_map_at(parsed, i, &key, &value)) continue;
    if (ts_map_slot(env, 0, key)) continue;
    ts_str_dup(key);
    ts_str_dup((TsString *)value);
    uint64_t *slot = ts_map_insert(env, 0, key);
    if (slot) *slot = tsi_ptr_word(value);
    else ts_str_drop((TsString *)value);
    ts_str_drop(key);
  }
  ts_map_drop(parsed);
}

TsArray *ts_read_file_bytes(TsString *path) {
  const char *p = tsi_cstr(path);
  int fd = open(p, O_RDONLY | O_CLOEXEC);
  if (fd < 0) FS_FAIL("open", p);
  struct stat st;
  if (fstat(fd, &st) != 0) {
    int e = errno;
    close(fd);
    fs_throw(e, "fstat", FS_ONE_PATH, p, NULL);
  }
  // A directory opens and then reads EISDIR, which is what node reports
  // against `read`; asking here is what makes the message name the same call.
  if (S_ISDIR(st.st_mode)) {
    close(fd);
    fs_throw(EISDIR, "read", FS_ONE_PATH, p, NULL);
  }
#if defined(POSIX_FADV_SEQUENTIAL)
  posix_fadvise(fd, 0, 0, POSIX_FADV_SEQUENTIAL);
#endif
  // A regular file with a size is read in one call and believed; anything
  // else -- a pipe, a device, a file under `/proc` that reports zero -- grows
  // from a page and is read until it ends.
  int sized = S_ISREG(st.st_mode) && st.st_size > 0;
  int64_t want = sized ? (int64_t)st.st_size : 4096;
  TsArray *a = ts_array_new(1, want, NULL);
  int64_t got = 0;
  for (;;) {
    if (got == a->cap) {
      // The size was authoritative and has been read, so the `read` that would
      // only confirm the end is skipped.
      if (sized) break;
      tsi_array_reserve(a, a->cap * 2);
    }
    ssize_t n = read(fd, a->data + got, (size_t)(a->cap - got));
    if (n < 0) {
      if (errno == EINTR) continue;
      int e = errno;
      ts_array_drop(a);
      close(fd);
      fs_throw(e, "read", FS_ONE_PATH, p, NULL);
    }
    if (n == 0) break;
    got += n;
  }
  close(fd);
  a->len = got;
  return a;
}

// The bytes, written. `n` is the array's byte length rather than its element
// count: node writes any typed array's underlying bytes, so a `Float32Array`
// of ten is forty bytes and not ten.
//
// **Overwritten in place and shortened only if there is something to shorten**,
// rather than emptied first by `O_TRUNC`, which is what `write_run` does on the
// pool thread and for the same reason. `O_TRUNC` frees every page the file had
// before a single byte is written, and the write then allocates them all again;
// overwriting touches each page once. Measured here at 4 MB a write, a hundred
// writes, against the same loop in C: 35 ms for `O_TRUNC` and 11 for this. The
// file that results is byte for byte the same, and neither is atomic against
// another process reading, which node does not promise either.
static void write_bytes(const char *p, const char *bytes, size_t n,
                        int32_t append, TsArray *release) {
  int flags = O_WRONLY | O_CREAT | O_CLOEXEC | (append ? O_APPEND : 0);
  int fd = open(p, flags, 0666);
  if (fd < 0) {
    int e = errno;
    if (release) ts_array_drop(release);
    fs_throw(e, "open", FS_ONE_PATH, p, NULL);
  }
  // Appending never shortens anything, so it is the one form with no tail to
  // think about.
  off_t before = 0;
  if (!append) {
    struct stat st;
    if (fstat(fd, &st) == 0) before = st.st_size;
  }
  size_t off = 0;
  while (off < n) {
    ssize_t k = write(fd, bytes + off, n - off);
    if (k < 0) {
      if (errno == EINTR) continue;
      int e = errno;
      close(fd);
      if (release) ts_array_drop(release);
      fs_throw(e, "write", FS_ONE_PATH, p, NULL);
    }
    off += (size_t)k;
  }
  if (before > (off_t)n && ftruncate(fd, (off_t)n) != 0) {
    int e = errno;
    close(fd);
    if (release) ts_array_drop(release);
    fs_throw(e, "ftruncate", FS_ONE_PATH, p, NULL);
  }
  close(fd);
}

void ts_write_file_bytes(TsString *path, TsArray *data, int32_t append) {
  write_bytes(tsi_cstr(path), data ? data->data : "",
              data ? (size_t)(data->len * data->elem_size) : 0, append, NULL);
}

// A read whose encoding is not UTF-8, and a write whose string is spelled in
// one. Both are the bytes plus `Buffer`'s own conversion, composed here so
// that the intermediate never reaches the program and there is one
// implementation of hex, base64, latin1 and UTF-16 rather than two.
TsString *ts_read_file_enc(TsString *path, TsString *enc) {
  TsArray *a = ts_read_file_bytes(path);
  TsString *out = ts_buf_to_str(a, enc, 0, (double)a->len);
  ts_array_drop(a);
  return out;
}

void ts_write_file_enc(TsString *path, TsString *data, TsString *enc,
                       int32_t append) {
  TsArray *a = ts_buf_from_str(data, enc);
  write_bytes(tsi_cstr(path), a->data, (size_t)a->len, append, a);
  ts_array_drop(a);
}

// A string's UTF-8, through the same write as everything else: what a string
// and a typed array differ in is where the bytes are, and that is one argument
// rather than a second copy of the loop.
void ts_write_file(TsString *path, TsString *data, int32_t append) {
  const char *p = tsi_cstr(path);
  write_bytes(p, tsi_utf8(data), (size_t)data->len, append, NULL);
}

int32_t ts_exists(TsString *path) { return access(tsi_cstr(path), F_OK) == 0; }

// One entry: the name, and the kind `readdir` reported with it.
//
// The kind is carried because `withFileTypes` wants it and it arrives free:
// asking `lstat` per entry afterwards is a syscall per name for something the
// directory already said. `DT_UNKNOWN` is what a filesystem that does not fill
// it in answers, and that is the one case that pays for a `lstat`.
typedef struct {
  char *name;
  // The block every name of this directory is in, kept on the first entry so
  // that freeing is one call rather than one per name.
  char *owner;
  // Measured while the name was being copied, so nothing measures it again.
  int len;
  unsigned char type;
} DirEntry;

static int entry_cmp(const void *a, const void *b) {
  const DirEntry *x = a;
  const DirEntry *y = b;
  return strcmp(x->name, y->name);
}

// Every name of one directory lives in a single block, and an entry points
// into it. A `strdup` per name is a malloc per file, which on a tree of twenty
// thousand is twenty thousand of them for a walk that does nothing else with
// the heap; this is two allocations per directory however many names it holds.
//
// The pointers are taken after the block has stopped growing, for the reason
// that block moves when it does.
static void entries_free(DirEntry *e, size_t n) {
  (void)n;
  if (e) free(e[0].owner);
  free(e);
}

// The kind of one entry, defined with the `Dirent` walk below and used by both.
static int entry_mode(const char *dir, const char *name, int d_type);

// One directory's entries, sorted. A failure answers NULL having set `*err`.
//
// Split out because both walks below read a directory per level and need the
// same sort and the same error each time.
static DirEntry *dir_entries(const char *p, size_t *out_n, int *err) {
  *err = 0;
  DIR *d = opendir(p);
  if (!d) {
    *err = errno;
    return NULL;
  }
  size_t cap = 32, n = 0;
  size_t blob_cap = 1024, blob_n = 0;
  size_t *off = malloc(cap * sizeof *off);
  unsigned char *kind = malloc(cap);
  char *blob = malloc(blob_cap);
  if (!off || !kind || !blob) {
    free(off);
    free(kind);
    free(blob);
    closedir(d);
    *err = ENOMEM;
    return NULL;
  }
  struct dirent *e;
  errno = 0;
  while ((e = readdir(d))) {
    if (e->d_name[0] == '.' &&
        (!e->d_name[1] || (e->d_name[1] == '.' && !e->d_name[2]))) {
      continue;
    }
    size_t len = strlen(e->d_name) + 1;
    if (blob_n + len > blob_cap) {
      size_t want = blob_cap * 2;
      while (blob_n + len > want) want *= 2;
      char *grown = realloc(blob, want);
      if (!grown) break;
      blob = grown;
      blob_cap = want;
    }
    if (n == cap) {
      size_t want = cap * 2;
      size_t *o = realloc(off, want * sizeof *o);
      if (!o) break;
      off = o;
      unsigned char *k = realloc(kind, want);
      if (!k) break;
      kind = k;
      cap = want;
    }
    memcpy(blob + blob_n, e->d_name, len);
    off[n] = blob_n;
    blob_n += len;
#ifdef DT_UNKNOWN
    kind[n] = e->d_type;
#else
    kind[n] = 0;
#endif
    n++;
    errno = 0;
  }
  *err = errno;
  closedir(d);
  DirEntry *out = *err ? NULL : malloc((n ? n : 1) * sizeof *out);
  if (!out) {
    free(off);
    free(kind);
    free(blob);
    if (!*err) *err = ENOMEM;
    return NULL;
  }
  // The pointers are taken here, the block having stopped growing.
  for (size_t i = 0; i < n; i++) {
    out[i].name = blob + off[i];
    out[i].owner = blob;
    out[i].len = (int)(i + 1 < n ? off[i + 1] - off[i] - 1 : blob_n - off[i] - 1);
    out[i].type = kind[i];
  }
  if (n == 0) out[0].owner = blob;
  free(off);
  free(kind);
  // Node's order, which is not the directory's: libuv sorts the names with
  // `strcmp`, so handing back the order the filesystem stored them in is a
  // different line on another machine.
  qsort(out, n, sizeof *out, entry_cmp);
  *out_n = n;
  return out;
}

// The kind of one entry, from `readdir` where the filesystem filled it in and
// from `lstat` where it did not. `DT_UNKNOWN` is not rare enough to ignore:
// some filesystems answer it for everything, and one `lstat` for that entry is
// what fills the gap.
static int entry_mode(const char *dir, const char *name, int d_type) {
  switch (d_type) {
#ifdef DT_UNKNOWN
    case DT_DIR: return S_IFDIR;
    case DT_REG: return S_IFREG;
    case DT_LNK: return S_IFLNK;
    case DT_FIFO: return S_IFIFO;
    case DT_SOCK: return S_IFSOCK;
    case DT_CHR: return S_IFCHR;
    case DT_BLK: return S_IFBLK;
#endif
    default: break;
  }
  char full[4096];
  snprintf(full, sizeof full, "%s/%s", dir, name);
  struct stat st;
  if (lstat(full, &st) != 0) return 0;
  return st.st_mode & S_IFMT;
}

// ------------------------------------------------------------------ Dir
//
// What `opendir` answers: a directory read one entry at a time rather than all
// at once. `readdir` builds the whole list, which is what a program that wants
// the names should ask for; this is what a program walking a directory of a
// million entries wants instead, and what `for await (const e of dir)` steps.
//
// The handle is counted like everything else, so a `Dir` that goes out of
// scope closes its descriptor rather than leaking one, exactly as a
// `FileHandle` does.
struct TsDir {
  int32_t rc;
  int32_t kind;
  // One read at a time, and the rest in the order they were asked for. Node
  // serialises overlapping `read()` calls on one handle and hands the entries
  // out in call order; two pool threads on one directory stream would answer
  // the same set in whichever order they happened to finish, and the two libcs
  // this builds for lock the stream rather than crash, so the divergence is
  // the order and not a fault.
  int32_t reading;
  void *waiting_head;
  void *waiting_tail;
  DIR *d;
  TsString *path;
};

void ts_dir_dup(TsDir *d) {
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("dup of a Dir whose count is already negative", d);
  if (d->kind != TS_OBJ_DIR)
    rc_fail("dup of a Dir with a corrupt kind, probably already freed", d);
#endif
  d->rc++;
}

void ts_dir_drop(TsDir *d) {
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("drop of a Dir whose count is already negative", d);
  if (d->kind != TS_OBJ_DIR)
    rc_fail("drop of a Dir with a corrupt kind, probably already freed", d);
#endif
  if (--d->rc > 0) return;
  if (d->d) closedir(d->d);
  ts_str_drop(d->path);
  ts_free(d, (int64_t)sizeof(TsDir));
}

TS_ELEM_OPS(ts_elem_dir, TsDir, ts_dir_dup, ts_dir_drop);

// A reference goes with it: a helper answering something its receiver holds
// hands the caller a share of it, and without the dup the caller's release
// frees what the handle still points at. `ts_dirent_name` is the same line.
TsString *ts_dir_path(TsDir *d) {
  ts_str_dup(d->path);
  return d->path;
}

// Node's own words for reading a handle that was closed, which is not a
// syscall failure: `readdir` would answer `EBADF` and node never asks it.
static void dir_open_check(TsDir *d) {
  if (!d->d) tsi_throw_named("Error", "Directory handle was closed");
}

// One entry, or null at the end. `.` and `..` are skipped the way `readdir`
// skips them, so the two surfaces answer the same set.
static TsDirent *dir_next(TsDir *d) {
  const char *parent = tsi_cstr(d->path);
  for (;;) {
    errno = 0;
    struct dirent *e = readdir(d->d);
    if (!e) {
      if (errno) FS_FAIL("readdir", parent);
      return NULL;
    }
    if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
    return dirent_new(e->d_name, parent,
                      entry_mode(parent, e->d_name,
#ifdef DT_UNKNOWN
                                 e->d_type
#else
                                 0
#endif
                                 ));
  }
}

// `null` here is the singleton the emitter compares against and not a null
// pointer: a null pointer already means `undefined`, and node answers `null`
// at the end of a directory. `rt.h` carries the same note for `tsi_null`.
void *ts_dir_read_sync(TsDir *d) {
  dir_open_check(d);
  TsDirent *e = dir_next(d);
  return e ? (void *)e : tsi_null;
}

void ts_dir_close_sync(TsDir *d) {
  if (!d->d) return;
  DIR *h = d->d;
  d->d = NULL;
  if (closedir(h) != 0) FS_FAIL("close", tsi_cstr(d->path));
}

TsDir *ts_opendir(TsString *path) {
  const char *p = tsi_cstr(path);
  DIR *h = opendir(p);
  // Node reports this one without the path, where every other `fs` failure
  // carries it. `node -e 'fs.opendirSync("./nope")'` is where that came from.
  if (!h) fs_throw(errno, "opendir", FS_BARE, "", NULL);
  TsDir *d = ts_alloc((int64_t)sizeof(TsDir));
  d->rc = 1;
  d->kind = TS_OBJ_DIR;
  d->d = h;
  d->path = path;
  ts_str_dup(path);
  return d;
}

// ----------------------------------------------- the asynchronous half of Dir
//
// One entry per step, on a pool thread. What `readdir` answers is good until
// the next call, so the name and the kind are copied out there and the
// `Dirent` is built on the loop thread, where building a counted value is
// safe.
//
// `dir.read()` settles with the entry or with `null`, and the same read ends
// the promise instead where `for await` is the caller: `ts_dir_step_done` is
// what tells the two apart, which is the pair a stream and an async generator
// answer too.
static void dir_read_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  TsDir *d = f->dir;
  if (!d->d) {
    // Node's own words for reading a handle that was closed, which is not a
    // syscall failure: `readdir` would answer `EBADF` and node never asks it.
    // The synchronous half says the same thing through `dir_open_check`.
    f->ent_end = 1;
    f->closed = 1;
    return;
  }
  for (;;) {
    errno = 0;
    struct dirent *e = readdir(d->d);
    if (!e) {
      if (errno) {
        fs_fail(f, "readdir", FS_ONE_PATH);
        return;
      }
      f->ent_end = 1;
      return;
    }
    if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
    f->dest = strdup(e->d_name);
    f->ent_mode = entry_mode(f->path, e->d_name,
#ifdef DT_UNKNOWN
                             e->d_type
#else
                             0
#endif
    );
    return;
  }
}

// The next read waiting on this handle, defined below with the queue it pops
// from and used by every completion that took the handle.
static void dir_release(FsWork *f);

// `dir.read()`: the entry, or `null` at the end.
static void dir_read_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (f->closed) {
    tsi_promise_settle_error(f->promise, "Directory handle was closed");
  } else if (!fs_rejected(f)) {
    if (f->ent_end) {
      tsi_promise_settle_ptr(f->promise, tsi_null);
    } else {
      tsi_promise_settle_ptr(f->promise,
                             dirent_new(f->dest, f->path, f->ent_mode));
    }
  }
  dir_release(f);
  ts_promise_drop(f->promise);
  fs_free(f);
}

// The same read as the loop's step: the end is the end of the iteration rather
// than a value, which is what `for await` reads through `ts_dir_step_done`.
static void dir_step_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (f->closed) {
    tsi_promise_settle_error(f->promise, "Directory handle was closed");
  } else if (!fs_rejected(f)) {
    if (f->ent_end) {
      tsi_promise_end(f->promise);
    } else {
      tsi_promise_settle_ptr(f->promise,
                             dirent_new(f->dest, f->path, f->ent_mode));
    }
  }
  dir_release(f);
  ts_promise_drop(f->promise);
  fs_free(f);
}

// The next read on this handle, or none. Called by every completion that took
// the handle, before it lets its reference go.
static void dir_release(FsWork *f) {
  TsDir *d = f->dir;
  if (!d) return;
  FsWork *next = d->waiting_head;
  if (!next) {
    d->reading = 0;
    return;
  }
  d->waiting_head = next->queued;
  if (!d->waiting_head) d->waiting_tail = NULL;
  next->queued = NULL;
  fs_start(next, next->w.run, next->w.done);
}

// A read, either now or when the one in flight finishes. The work item carries
// what it will run so that the queue can start it without knowing which of the
// two completions it wanted.
static TsPromise *dir_queue(TsDir *d, void (*run)(TsWork *),
                            void (*done)(TsWork *), TsPromise *promise) {
  FsWork *f = fs_new(promise);
  ts_dir_dup(d);
  f->dir = d;
  f->path = fs_dup(d->path);
  f->w.run = run;
  f->w.done = done;
  if (!d->reading) {
    d->reading = 1;
    return fs_start(f, run, done);
  }
  f->queued = NULL;
  if (d->waiting_tail) {
    ((FsWork *)d->waiting_tail)->queued = f;
  } else {
    d->waiting_head = f;
  }
  d->waiting_tail = f;
  return f->promise;
}

static TsPromise *dir_read(TsDir *d, void (*done)(TsWork *)) {
  return dir_queue(d, dir_read_run, done, tsi_promise_for(&ts_elem_dirent));
}

TsPromise *ts_dir_read(TsDir *d) { return dir_read(d, dir_read_done); }
TsPromise *ts_dir_step(TsDir *d) { return dir_read(d, dir_step_done); }
int32_t ts_dir_step_done(TsPromise *p) { return tsi_promise_ended(p); }

static void dir_close_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  TsDir *d = f->dir;
  if (!d->d) return;
  DIR *h = d->d;
  d->d = NULL;
  if (closedir(h) != 0) fs_fail(f, "close", FS_ONE_PATH);
}

// Through the same queue, so a close cannot take the stream out from under a
// read that is already on a pool thread.
static void dir_close_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) tsi_promise_settle_void(f->promise);
  dir_release(f);
  ts_promise_drop(f->promise);
  fs_free(f);
}

TsPromise *ts_dir_close(TsDir *d) {
  return dir_queue(d, dir_close_run, dir_close_done, tsi_promise_for_void());
}

static void opendir_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  DIR *h = opendir(f->path);
  if (!h) {
    // With the path, where the synchronous half reports without it. That is
    // node's own inconsistency between the two and not this one's: both were
    // read off the engine.
    fs_fail(f, "opendir", FS_ONE_PATH);
    return;
  }
  f->walked = h;
}

static void opendir_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) {
    TsDir *d = ts_alloc((int64_t)sizeof(TsDir));
    d->rc = 1;
    d->kind = TS_OBJ_DIR;
    d->d = f->walked;
    f->walked = NULL;
    d->path = ts_str_new_lit(f->path);
    tsi_promise_settle_ptr(f->promise, d);
  }
  ts_promise_drop(f->promise);
  fs_free(f);
}

TsPromise *ts_opendir_async(TsString *path) {
  FsWork *f = fs_new(tsi_promise_for(&ts_elem_dir));
  f->path = fs_dup(path);
  return fs_start(f, opendir_run, opendir_done);
}

// The walk both halves of `readdir` share, in every shape it takes.
//
// One list of entries, filled breadth first, which is node's order under
// `{ recursive: true }`: the whole of one level sorted, then the whole of the
// next. Depth first answers the same set in a different order and the order is
// observable. Each entry keeps the directory it was found in as well as its
// name, because that is what a `Dirent` carries and what the string form folds
// into a relative path.
//
// Plain memory, so a pool thread may fill it: the counted values both
// completions build are built from it afterwards, on the thread that may.
typedef struct {
  char *name;
  char *parent;
  char *rel;
  int mode;
} Walked;

struct DirList {
  Walked *at;
  size_t n, cap;
};

// Allocated through here because the work carries one and the struct is not
// complete where that happens.
static DirList *dirlist_new(void) {
  return calloc(1, sizeof(DirList));
}

static void dirlist_free(DirList *l) {
  for (size_t i = 0; i < l->n; i++) {
    free(l->at[i].name);
    free(l->at[i].parent);
    free(l->at[i].rel);
  }
  free(l->at);
  l->at = NULL;
  l->n = l->cap = 0;
}

static int dirlist_push(DirList *l, const char *name, const char *parent,
                        const char *rel, int mode) {
  if (l->n == l->cap) {
    size_t next = l->cap ? l->cap * 2 : 16;
    Walked *bigger = realloc(l->at, next * sizeof *bigger);
    if (!bigger) return 0;
    l->at = bigger;
    l->cap = next;
  }
  Walked *w = &l->at[l->n];
  w->name = strdup(name);
  w->parent = strdup(parent);
  w->rel = strdup(rel);
  w->mode = mode;
  if (!w->name || !w->parent || !w->rel) {
    free(w->name);
    free(w->parent);
    free(w->rel);
    return 0;
  }
  l->n++;
  return 1;
}

// One level. A directory found here is queued rather than descended into, so
// the whole of this level is answered before any of the next.
static void walk_level(DirList *out, const char *root, const char *prefix,
                       DirList *queue, int recursive, int *err) {
  char here[4096];
  if (prefix[0]) snprintf(here, sizeof here, "%s/%s", root, prefix);
  else snprintf(here, sizeof here, "%s", root);
  size_t n = 0;
  DirEntry *names = dir_entries(here, &n, err);
  if (!names) return;
  for (size_t i = 0; i < n; i++) {
    char rel[4096];
    if (prefix[0]) snprintf(rel, sizeof rel, "%s/%s", prefix, names[i].name);
    else snprintf(rel, sizeof rel, "%s", names[i].name);
    int mode = entry_mode(here, names[i].name, names[i].type);
    if (!dirlist_push(out, names[i].name, here, rel, mode)) {
      *err = ENOMEM;
      break;
    }
    // A symbolic link to a directory is a name and not a level: following one
    // is how a walk finds a cycle. `entry_mode` reports the link itself, which
    // is what `lstat` would.
    if (recursive && S_ISDIR(mode) && !dirlist_push(queue, "", "", rel, mode)) {
      *err = ENOMEM;
      break;
    }
  }
  entries_free(names, n);
}

static int walk_dir(const char *root, int recursive, DirList *out) {
  int err = 0;
  DirList queue = {NULL, 0, 0};
  walk_level(out, root, "", &queue, recursive, &err);
  for (size_t at = 0; !err && at < queue.n; at++) {
    walk_level(out, root, queue.at[at].rel, &queue, recursive, &err);
  }
  dirlist_free(&queue);
  return err;
}

// The two things a walk is answered as. Both are counted, so both are built on
// the thread that may build one.
static TsArray *dirlist_names(const DirList *l) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (size_t i = 0; i < l->n; i++) {
    TsString *s = ts_str_new_lit(l->at[i].rel);
    ts_store_ptr(ts_array_push_slot(out), s);
  }
  return out;
}

static TsArray *dirlist_dirents(const DirList *l) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_dirent);
  for (size_t i = 0; i < l->n; i++) {
    TsDirent *d = dirent_new(l->at[i].name, l->at[i].parent, l->at[i].mode);
    ts_store_ptr(ts_array_push_slot(out), d);
  }
  return out;
}

// ---------------------------------------------------------------- glob
//
// The matcher node's `glob` is written against: `*` and `?` inside one
// segment, `**` across any number of them, `[...]` a class, `{a,b}` an
// alternation, and everything else a literal.
//
// **A wildcard never matches a leading dot.** `*` answers `plain` and not
// `.hidden`, and `.*` answers the second, because the dot there is written
// rather than matched. That is the rule every glob has and it is why `**`
// does not descend into a dotted directory.

// One `[...]`, answering the character after it or NULL where the class does
// not close. `[!...]` and `[^...]` are both the negation, and a `]` first is a
// literal.
static const char *class_match(const char *p, char c, int *hit) {
  int negate = 0;
  p++;
  if (*p == '!' || *p == '^') {
    negate = 1;
    p++;
  }
  int found = 0;
  int first = 1;
  for (; *p && (*p != ']' || first); p++, first = 0) {
    if (p[1] == '-' && p[2] && p[2] != ']') {
      if (c >= p[0] && c <= p[2]) found = 1;
      p += 2;
      continue;
    }
    if (*p == c) found = 1;
  }
  if (*p != ']') return NULL;
  *hit = negate ? !found : found;
  return p + 1;
}

// Whether every segment left is one a wildcard may enter, which is every
// segment that does not begin with a dot.
static int open_segments(const char *s) {
  for (int start = 1; *s; s++) {
    if (start && *s == '.') return 0;
    start = *s == '/';
  }
  return 1;
}

// `start` says whether the string is at the beginning of a segment, which is
// where the leading-dot rule applies.
static int glob_here(const char *p, const char *s, int start) {
  while (*p) {
    // `/**` at the end of the pattern also matches the path that stops before
    // it: `a/**` answers `a` as well as everything under it, which is what
    // makes `**` alone answer the directory the walk started in.
    // The trailing `/` a directories-only pattern carries, which the path it
    // is matched against does not.
    if (p[0] == '/' && !p[1] && !*s) return 1;
    if (p[0] == '/' && p[1] == '*' && p[2] == '*' && !*s) {
      const char *tail = p + 3;
      while (*tail == '/') tail++;
      if (!*tail) return 1;
    }
    if (p[0] == '*' && p[1] == '*') {
      const char *rest = p + 2;
      while (*rest == '/') rest++;
      // A trailing `**` takes whatever is left, so long as a wildcard may
      // enter every segment of it.
      if (!*rest) return open_segments(s);
      for (const char *q = s;; q++) {
        // Only at a segment boundary: `**` spans segments and not their parts.
        if (q == s || q[-1] == '/') {
          if (*q != '.' && glob_here(rest, q, 1)) return 1;
        }
        if (!*q) return 0;
      }
    }
    if (start && *s == '.' && *p != '.') return 0;
    switch (*p) {
      case '?':
        if (!*s || *s == '/') return 0;
        s++;
        p++;
        start = 0;
        break;
      case '*': {
        p++;
        for (const char *q = s;; q++) {
          if (glob_here(p, q, 0)) return 1;
          if (!*q || *q == '/') return 0;
        }
      }
      case '[': {
        if (!*s || *s == '/') return 0;
        int hit = 0;
        const char *next = class_match(p, *s, &hit);
        // An unclosed class is a literal bracket, which is what a shell does.
        if (!next) {
          if (*s != '[') return 0;
          s++;
          p++;
          start = 0;
          break;
        }
        if (!hit) return 0;
        p = next;
        s++;
        start = 0;
        break;
      }
      default:
        if (*s != *p) return 0;
        start = *p == '/';
        s++;
        p++;
        break;
    }
  }
  return !*s;
}

// `{a,b}` as the patterns it stands for. One level at a time and recursive, so
// `{a,b}{c,d}` is four. Answers how many were written, and stops at `max`.
static int glob_expand(const char *p, char **out, int n, int max) {
  const char *open = NULL;
  int depth = 0;
  for (const char *c = p; *c; c++) {
    if (*c == '{') {
      if (!depth) open = c;
      depth++;
    } else if (*c == '}') {
      depth--;
      if (depth == 0) {
        // One alternation, split on the commas at this depth.
        size_t head = (size_t)(open - p);
        const char *tail = c + 1;
        const char *from = open + 1;
        int inner = 0;
        for (const char *q = from;; q++) {
          if (*q == '{') inner++;
          if (*q == '}' && inner) inner--;
          else if ((*q == ',' && !inner) || q == c) {
            char buf[4096];
            size_t mid = (size_t)(q - from);
            if (head + mid + strlen(tail) + 1 < sizeof buf) {
              memcpy(buf, p, head);
              memcpy(buf + head, from, mid);
              snprintf(buf + head + mid, sizeof buf - head - mid, "%s", tail);
              n = glob_expand(buf, out, n, max);
            }
            if (q == c) break;
            from = q + 1;
          }
        }
        return n;
      }
    }
  }
  if (n < max) {
    out[n] = strdup(p);
    if (out[n]) n++;
  }
  return n;
}

// Where a walk starts: the longest leading run of the pattern with no magic in
// it. `/tmp/x/*.txt` is walked from `/tmp/x`, and a relative pattern from the
// directory the call named.
static void glob_base(const char *pattern, const char *cwd, char *base,
                      size_t base_n, const char **rest) {
  const char *last = NULL;
  for (const char *c = pattern; *c; c++) {
    if (*c == '*' || *c == '?' || *c == '[' || *c == '{') break;
    if (*c == '/') last = c;
  }
  if (pattern[0] == '/') {
    if (last) {
      size_t n = (size_t)(last - pattern);
      snprintf(base, base_n, "%.*s", (int)(n ? n : 1), pattern);
      *rest = last + 1;
    } else {
      snprintf(base, base_n, "/");
      *rest = pattern + 1;
    }
    return;
  }
  snprintf(base, base_n, "%s", cwd);
  *rest = pattern;
}

// ------------------------------------------------- the pattern as a machine
//
// **The pattern prunes the walk.** Matching whole paths against a tree that
// was walked in full is the obvious way to write this and it is the wrong one:
// `src/*.ts` in a project with a `node_modules` beside it reads every
// dependency to answer about forty files. Measured on a tree of 20,000 files
// with a tenth of them under `src`, twenty runs: 121 ms that way against 1 ms
// for node, which does prune.
//
// So the pattern is a machine over path segments and the walk carries its
// state. A directory is opened only where some pattern could still reach
// through it, so the pattern above never reads `node_modules` at all.
//
// The state is a bitset of segment indices, one word per pattern, and `**` is
// what makes it a set rather than a counter: it may consume any number of
// segments, so `a/**/b` is at two positions at once inside `a`.
#define GLOB_MAX_PATTERNS 16
#define GLOB_MAX_SEGMENTS 63

// What one segment is, decided once. The general matcher is a recursive scan
// and most segments never need it: `src` is a comparison and `*.ts` is a
// suffix, and between them they are nearly every pattern anyone writes.
enum SegKind { SEG_STAR, SEG_LITERAL, SEG_SUFFIX, SEG_ANY, SEG_GENERAL };

typedef struct {
  char *seg[GLOB_MAX_SEGMENTS];
  unsigned char kind[GLOB_MAX_SEGMENTS];
  // The length of the literal part, for the two kinds that have one.
  int len[GLOB_MAX_SEGMENTS];
  // Whether each segment is `**`, decided once rather than by `strcmp` per
  // set bit per entry: the inner loop runs once for every name in the tree.
  unsigned char star[GLOB_MAX_SEGMENTS];
  int nseg;
  // A pattern ending in `/` wants directories alone, which is what the slash
  // means in every glob: `**/` answers the tree's directories.
  int dirs_only;
} GlobPat;

// Which of the five a segment is, and how long its literal part is.
static void seg_classify(GlobPat *p, int k) {
  const char *g = p->seg[k];
  size_t n = strlen(g);
  p->len[k] = (int)n;
  p->star[k] = g[0] == '*' && g[1] == '*' && !g[2];
  if (p->star[k]) {
    p->kind[k] = SEG_STAR;
    return;
  }
  if (n == 1 && g[0] == '*') {
    p->kind[k] = SEG_ANY;
    return;
  }
  int magic = 0;
  for (size_t i = 0; i < n; i++) {
    if (g[i] == '*' || g[i] == '?' || g[i] == '[') magic = 1;
  }
  if (!magic) {
    p->kind[k] = SEG_LITERAL;
    return;
  }
  // `*` and then no more magic at all, which is `*.ts` and every pattern like
  // it: a name matches where it ends with the rest and is not a dotted one.
  if (g[0] == '*') {
    int rest_magic = 0;
    for (size_t i = 1; i < n; i++) {
      if (g[i] == '*' || g[i] == '?' || g[i] == '[') rest_magic = 1;
    }
    if (!rest_magic) {
      p->kind[k] = SEG_SUFFIX;
      p->len[k] = (int)n - 1;
      return;
    }
  }
  p->kind[k] = SEG_GENERAL;
}

// One name against one segment.
static int seg_match(const GlobPat *p, int k, const char *name, size_t len) {
  switch (p->kind[k]) {
    case SEG_LITERAL:
      return (int)len == p->len[k] && !memcmp(name, p->seg[k], len);
    // A wildcard never matches a leading dot, which is the whole of what these
    // two have to remember beyond their shape.
    case SEG_ANY:
      return name[0] != '.';
    case SEG_SUFFIX:
      return name[0] != '.' && (int)len >= p->len[k] &&
             !memcmp(name + len - p->len[k], p->seg[k] + 1, (size_t)p->len[k]);
    default:
      return glob_here(p->seg[k], name, 1);
  }
}

// `**` may consume nothing, so a state holding one also holds what follows it.
static uint64_t glob_closure(const GlobPat *p, uint64_t st) {
  for (;;) {
    uint64_t add = 0;
    for (int k = 0; k < p->nseg; k++) {
      if (!(st & (1ull << k))) continue;
      if (p->star[k]) add |= 1ull << (k + 1);
    }
    if ((st | add) == st) return st;
    st |= add;
  }
}

// Where one entry takes the machine. `**` eats the segment and stays; anything
// else has to match it and moves on.
static uint64_t glob_step(const GlobPat *p, uint64_t st, const char *name,
                          size_t len, int *named) {
  uint64_t next = 0;
  int dotted = name[0] == '.';
  for (int k = 0; k < p->nseg; k++) {
    if (!(st & (1ull << k))) continue;
    if (p->star[k]) {
      // A wildcard never enters a dotted segment, and `**` is a wildcard.
      if (!dotted) next |= 1ull << k;
      continue;
    }
    if (!seg_match(p, k, name, len)) continue;
    next |= 1ull << (k + 1);
    // Whether the pattern *named* this entry rather than matching it with a
    // wildcard, which is what decides whether a link is walked through.
    if (p->kind[k] == SEG_LITERAL) *named = 1;
  }
  return glob_closure(p, next);
}

// One directory still to read, and where each pattern stands in it.
//
// There is no cycle guard here and none is needed. A link is walked through
// only where the pattern **named** it, and a pattern has finitely many named
// segments, so a named walk is finite however the links point; `**`, which is
// the part that could go on for ever, does not traverse a link at all. A guard
// on resolved paths was written first and refused `a/b/loop/**` outright,
// where node follows the name once and then stops for the same reason this
// does.
typedef struct {
  char *path;
  char *rel;
  uint64_t st[GLOB_MAX_PATTERNS];
} GlobDir;

static int glob_split(char *pattern, GlobPat *out) {
  out->nseg = 0;
  out->dirs_only = 0;
  size_t n = strlen(pattern);
  while (n && pattern[n - 1] == '/') {
    pattern[--n] = 0;
    out->dirs_only = 1;
  }
  char *from = pattern;
  for (;;) {
    char *slash = strchr(from, '/');
    if (out->nseg == GLOB_MAX_SEGMENTS) return 0;
    if (!slash) {
      out->seg[out->nseg] = from;
      seg_classify(out, out->nseg++);
      return 1;
    }
    *slash = 0;
    // `a//b` and `a/./b` are `a/b`, which is what every path layer answers.
    if (*from && strcmp(from, ".")) {
      out->seg[out->nseg] = from;
      seg_classify(out, out->nseg++);
    }
    from = slash + 1;
  }
}

// `path.matchesGlob`: the same matcher `ts_glob` walks a tree with, asked
// about one path. Each `{a,b}` alternative is tried in turn, and a trailing
// `/` on the path is the directory it names.
int32_t ts_path_matches_glob(TsString *path, TsString *pattern) {
  const char *pat = ts_str_flatten(pattern);
  char *raw[GLOB_MAX_PATTERNS];
  int np = glob_expand(pat, raw, 0, GLOB_MAX_PATTERNS);
  const char *s = ts_str_flatten(path);
  size_t n = strlen(s);
  char *trimmed = NULL;
  if (n > 1 && s[n - 1] == '/') {
    trimmed = strndup(s, n - 1);
    s = trimmed;
  }
  int hit = 0;
  for (int i = 0; i < np; i++) {
    if (!hit && glob_here(raw[i], s, 1)) hit = 1;
    free(raw[i]);
  }
  free(trimmed);
  return hit;
}

TsArray *ts_glob(TsString *pattern, TsString *cwd, int32_t types,
                 const TsElemOps *ops) {
  (void)ops;
  const char *pat = tsi_cstr(pattern);
  char here[4096];
  const char *dir = cwd && cwd->len ? tsi_cstr(cwd) : ".";
  const char *rest = pat;
  glob_base(pat, dir, here, sizeof here, &rest);

  char *raw[GLOB_MAX_PATTERNS];
  int np = glob_expand(rest, raw, 0, GLOB_MAX_PATTERNS);
  GlobPat pats[GLOB_MAX_PATTERNS];
  int kept = 0;
  for (int i = 0; i < np; i++) {
    if (glob_split(raw[i], &pats[kept])) kept++;
  }
  int absolute = pat[0] == '/';

  TsArray *out = types ? ts_array_new(TS_PTR, 0, &ts_elem_dirent)
                       : ts_array_new(TS_PTR, 0, &ts_elem_str);

  GlobDir *queue = calloc(1, sizeof *queue);
  size_t qn = 0, qcap = 1, at = 0;
  int err = 0;
  if (queue) {
    queue[0].path = strdup(here);
    queue[0].rel = strdup("");
    for (int i = 0; i < kept; i++) queue[0].st[i] = glob_closure(&pats[i], 1);
    qn = 1;
    // The directory the walk starts in, which `**` names because `**` may
    // consume nothing. It is a path no entry answers to, so it is asked here
    // rather than in the loop.
    for (int i = 0; i < kept && !types; i++) {
      if (queue[0].st[i] & (1ull << pats[i].nseg)) {
        TsString *str = ts_str_new_lit(absolute ? here : ".");
        ts_store_ptr(ts_array_push_slot(out), str);
        break;
      }
    }
  }

  while (!err && at < qn) {
    GlobDir *d = &queue[at];
    size_t n = 0;
    // The prefix every name in this directory carries, measured once rather
    // than once per name.
    size_t head0 = strlen(d->rel);
    DirEntry *names = dir_entries(d->path, &n, &err);
    // A directory that cannot be read is skipped rather than fatal, unless it
    // is the one the walk started in: node answers what it could reach.
    if (!names) {
      if (at == 0) break;
      err = 0;
      at++;
      continue;
    }
    for (size_t e = 0; e < n; e++) {
      uint64_t next[GLOB_MAX_PATTERNS];
      int hit = 0, reach = 0, named = 0;
      size_t tail = (size_t)names[e].len;
      for (int i = 0; i < kept; i++) {
        next[i] = d->st[i]
                      ? glob_step(&pats[i], d->st[i], names[e].name, tail, &named)
                      : 0;
        if (next[i] & (1ull << pats[i].nseg)) hit = 1;
        // Any position short of the end is a reason to go deeper.
        if (next[i] & ~(1ull << pats[i].nseg)) reach = 1;
      }
      if (!hit && !reach) continue;
      int mode = entry_mode(d->path, names[e].name, names[e].type);
      // A link to a directory is walked through where the pattern **named**
      // it, and not where a wildcard reached it. `link/*` lists what the link
      // points at and `*/*` does not, which is node's answer for both.
      //
      // Node's own `**/*` is the one case this does not reproduce: it lists a
      // link's children there while `*/*` and `**/*.ts` do not, over the same
      // paths. That is node contradicting itself rather than a rule, so what
      // is followed here is the reading that holds for every other pattern.
      // What a link stays is a link, so `withFileTypes` still answers one and
      // a pattern ending in `/` still passes it over.
      int through = S_ISDIR(mode);
      if (S_ISLNK(mode) && named) {
        char linked[4096];
        snprintf(linked, sizeof linked, "%s/%s", d->path, names[e].name);
        struct stat ls;
        through = stat(linked, &ls) == 0 && S_ISDIR(ls.st_mode);
      }
      // The path is built only where it is used: a match needs it and a
      // directory to descend into needs it, and under `**` everything else
      // reaches without being either. That is seventeen of every twenty names
      // on a tree like this one.
      char rel[4096];
      int is_dir = S_ISDIR(mode);
      if (!hit && !through) continue;
      // Joined rather than printed: `snprintf` parses its format for every
      // name in the tree, and this is two copies and a separator.
      size_t head = head0;
      if (head + tail + 2 > sizeof rel) continue;
      if (head) {
        memcpy(rel, d->rel, head);
        rel[head++] = '/';
      }
      memcpy(rel + head, names[e].name, tail + 1);
      if (hit) {
        int only_dirs = 1;
        for (int i = 0; i < kept; i++) {
          if ((next[i] & (1ull << pats[i].nseg)) && !pats[i].dirs_only) only_dirs = 0;
        }
        if (!only_dirs || is_dir) {
          if (types) {
            TsDirent *de = dirent_new(names[e].name, d->path, mode);
            ts_store_ptr(ts_array_push_slot(out), de);
          } else if (absolute) {
            char full[4096];
            snprintf(full, sizeof full, "%s/%s", here, rel);
            TsString *str = ts_str_new_lit(full);
            ts_store_ptr(ts_array_push_slot(out), str);
          } else {
            // The relative path is already the answer, so it is not copied
            // into a second buffer first.
            TsString *str = ts_str_new_lit(rel);
            ts_store_ptr(ts_array_push_slot(out), str);
          }
        }
      }
      if (!reach || !through) continue;
      // Built **before** the queue may grow: `realloc` moves the block and
      // `d` points into it, so reading `d->path` afterwards is a read of freed
      // memory. It answered an empty walk rather than crashing, which is the
      // kind of bug that looks like a wrong pattern.
      char deeper[4096];
      snprintf(deeper, sizeof deeper, "%s/%s", d->path, names[e].name);
      if (qn == qcap) {
        size_t bigger = qcap * 2;
        GlobDir *grown = realloc(queue, bigger * sizeof *grown);
        if (!grown) {
          err = ENOMEM;
          break;
        }
        queue = grown;
        qcap = bigger;
        d = &queue[at];
      }
      queue[qn].path = strdup(deeper);
      queue[qn].rel = strdup(rel);
      memcpy(queue[qn].st, next, sizeof next);
      if (!queue[qn].path || !queue[qn].rel) {
        err = ENOMEM;
        break;
      }
      qn++;
    }
    entries_free(names, n);
    at++;
  }

  for (size_t i = 0; i < qn; i++) {
    free(queue[i].path);
    free(queue[i].rel);
  }
  free(queue);
  for (int i = 0; i < np; i++) free(raw[i]);
  if (err) {
    ts_array_drop(out);
    fs_throw(err, "scandir", FS_ONE_PATH, here, NULL);
  }
  return out;
}

TsArray *ts_readdir_types(TsString *path, int32_t recursive) {
  const char *p = tsi_cstr(path);
  DirList l = {NULL, 0, 0};
  int err = walk_dir(p, recursive, &l);
  if (err) {
    dirlist_free(&l);
    fs_throw(err, "scandir", FS_ONE_PATH, p, NULL);
  }
  TsArray *out = dirlist_dirents(&l);
  dirlist_free(&l);
  return out;
}

TsArray *ts_readdir(TsString *path, int32_t recursive) {
  const char *p = tsi_cstr(path);
  DirList l = {NULL, 0, 0};
  int err = walk_dir(p, recursive, &l);
  if (err) {
    dirlist_free(&l);
    fs_throw(err, "scandir", FS_ONE_PATH, p, NULL);
  }
  TsArray *out = dirlist_names(&l);
  dirlist_free(&l);
  return out;
}

// `mkdirSync(path, { recursive })`. Without the flag node reports EEXIST
// rather than swallowing it, which is what this used to do unconditionally.
// Every missing parent, then the path itself. Shared with the promise half,
// which used to make only the leaf and so could not take `recursive` at all.
static int mkdir_p(const char *p, mode_t mode) {
  char buf[4096];
  if (snprintf(buf, sizeof buf, "%s", p) >= (int)sizeof buf) {
    errno = ENAMETOOLONG;
    return -1;
  }
  for (char *c = buf + 1; *c; c++) {
    if (*c != '/') continue;
    *c = 0;
    if (mkdir(buf, mode) != 0 && errno != EEXIST) return -1;
    *c = '/';
  }
  if (mkdir(buf, mode) != 0 && errno != EEXIST) return -1;
  return 0;
}

void ts_mkdir(TsString *path, int32_t recursive, double mode) {
  const char *p = tsi_cstr(path);
  // Node's own default, and it is a default rather than the mode: `mkdir`
  // takes it through the umask either way, so `0o777` here is `0o755` on a
  // usual login.
  mode_t m = (mode_t)mode;
  if (!recursive) {
    if (mkdir(p, m) != 0) FS_FAIL("mkdir", p);
    return;
  }
  if (mkdir_p(p, m) != 0) FS_FAIL("mkdir", p);
}

void ts_unlink(TsString *path) {
  const char *p = tsi_cstr(path);
  if (unlink(p) != 0) FS_FAIL("unlink", p);
}

void ts_rmdir(TsString *path) {
  const char *p = tsi_cstr(path);
  if (rmdir(p) != 0) FS_FAIL("rmdir", p);
}

// Everything under a directory, depth first. Node's `rmSync` with `recursive`
// does this and reports the path it stopped on.
static void rm_tree(const char *path) {
  struct stat st;
  if (lstat(path, &st) != 0) {
    if (errno == ENOENT) return;
    FS_FAIL("lstat", path);
  }
  if (!S_ISDIR(st.st_mode)) {
    if (unlink(path) != 0) FS_FAIL("unlink", path);
    return;
  }
  // The names are read out first and the handle given up before anything is
  // removed, so a deep tree holds one descriptor at a time rather than one
  // per level, and the listing is never resumed through a cookie after the
  // directory changed under it. `telldir` and `seekdir` around each child
  // did that, and a WASI host answers a resumed listing with what it likes.
  DIR *d = opendir(path);
  if (!d) FS_FAIL("scandir", path);
  size_t n = 0, cap = 0;
  char **names = NULL;
  struct dirent *e;
  while ((e = readdir(d))) {
    if (!strcmp(e->d_name, ".") || !strcmp(e->d_name, "..")) continue;
    if (n == cap) {
      cap = cap ? cap * 2 : 16;
      char **grown = realloc(names, cap * sizeof *names);
      if (!grown) {
        closedir(d);
        for (size_t i = 0; i < n; i++) free(names[i]);
        free(names);
        fs_throw(ENOMEM, "scandir", FS_ONE_PATH, path, NULL);
      }
      names = grown;
    }
    names[n] = strdup(e->d_name);
    if (!names[n]) {
      closedir(d);
      for (size_t i = 0; i < n; i++) free(names[i]);
      free(names);
      fs_throw(ENOMEM, "scandir", FS_ONE_PATH, path, NULL);
    }
    n++;
  }
  closedir(d);
  for (size_t i = 0; i < n; i++) {
    char child[4096];
    int fits = snprintf(child, sizeof child, "%s/%s", path, names[i]) < (int)sizeof child;
    if (!fits) {
      for (size_t k = i; k < n; k++) free(names[k]);
      free(names);
      fs_throw(ENAMETOOLONG, "unlink", FS_ONE_PATH, path, NULL);
    }
    free(names[i]);
    rm_tree(child);
  }
  free(names);
  if (rmdir(path) != 0) FS_FAIL("rmdir", path);
}

void ts_rm(TsString *path, int32_t recursive, int32_t force) {
  const char *p = tsi_cstr(path);
  struct stat st;
  if (lstat(p, &st) != 0) {
    if (force && errno == ENOENT) return;
    FS_FAIL("lstat", p);
  }
  if (S_ISDIR(st.st_mode)) {
    // Node's own error rather than the syscall's, worded as `rm` words it.
    if (!recursive) fs_throw(EISDIR, "rm", FS_RM_DIR, p, NULL);
    rm_tree(p);
    return;
  }
  if (unlink(p) != 0 && !(force && errno == ENOENT)) FS_FAIL("unlink", p);
}

// What filesystem a path is on, as the eight numbers node reports. `statvfs`
// rather than `statfs`, POSIX having the first and only Linux the second, and
// the magic number node calls `type` comes from `f_fsid`'s neighbour where the
// platform has one.
TsRecStatFs *ts_statfs(TsString *path, const TsElemOps *ops) {
  (void)ops;
  const char *p = tsi_cstr(path);
  struct statvfs sv;
  if (statvfs(p, &sv) != 0) FS_FAIL("statfs", p);
  TsRecStatFs *r = ts_alloc((int64_t)sizeof *r);
  r->bsize = (double)sv.f_bsize;
  r->frsize = (double)sv.f_frsize;
  r->blocks = (double)sv.f_blocks;
  r->bfree = (double)sv.f_bfree;
  r->bavail = (double)sv.f_bavail;
  r->files = (double)sv.f_files;
  r->ffree = (double)sv.f_ffree;
  // `statvfs` has no filesystem type at all, so the one number node reports
  // that POSIX does not carry comes from the Linux-only call beside it.
  r->type = 0;
#if defined(__linux__)
  struct statfs sf;
  if (statfs(p, &sf) == 0) r->type = (double)sf.f_type;
#endif
  return r;
}

// The same eight numbers on a pool thread. The record is counted, so the
// syscall fills plain doubles here and the completion builds from them.
enum { VFS_BAVAIL, VFS_BFREE, VFS_BLOCKS, VFS_BSIZE, VFS_FFREE, VFS_FILES,
       VFS_FRSIZE, VFS_TYPE };

static void statfs_fill(double *out, const struct statvfs *sv) {
  out[VFS_BSIZE] = (double)sv->f_bsize;
  out[VFS_FRSIZE] = (double)sv->f_frsize;
  out[VFS_BLOCKS] = (double)sv->f_blocks;
  out[VFS_BFREE] = (double)sv->f_bfree;
  out[VFS_BAVAIL] = (double)sv->f_bavail;
  out[VFS_FILES] = (double)sv->f_files;
  out[VFS_FFREE] = (double)sv->f_ffree;
  out[VFS_TYPE] = 0;
}

static void statfs_run(TsWork *w) {
  FsWork *f = (FsWork *)w;
  struct statvfs sv;
  if (statvfs(f->path, &sv) != 0) {
    fs_fail(f, "statfs", FS_ONE_PATH);
    return;
  }
  statfs_fill(f->vfs, &sv);
#if defined(__linux__)
  struct statfs sf;
  if (statfs(f->path, &sf) == 0) f->vfs[VFS_TYPE] = (double)sf.f_type;
#endif
}

static void statfs_done(TsWork *w) {
  FsWork *f = (FsWork *)w;
  if (!fs_rejected(f)) {
    TsRecStatFs *r = ts_alloc((int64_t)sizeof *r);
    r->bavail = f->vfs[VFS_BAVAIL];
    r->bfree = f->vfs[VFS_BFREE];
    r->blocks = f->vfs[VFS_BLOCKS];
    r->bsize = f->vfs[VFS_BSIZE];
    r->ffree = f->vfs[VFS_FFREE];
    r->files = f->vfs[VFS_FILES];
    r->frsize = f->vfs[VFS_FRSIZE];
    r->type = f->vfs[VFS_TYPE];
    tsi_promise_settle_ptr(f->promise, r);
  }
  ts_promise_drop(f->promise);
  fs_free(f);
}

// The record's own counting operations arrive as an argument, the compiler
// emitting them per call: a shape's id is interning order and the runtime has
// never seen one.
TsPromise *ts_statfs_async(TsString *path, const TsElemOps *ops) {
  FsWork *f = fs_new(tsi_promise_for(ops));
  f->path = fs_dup(path);
  return fs_start(f, statfs_run, statfs_done);
}

// -------------------------------------------------- scatter and gather
//
// `readvSync` and `writevSync`, which move one descriptor's bytes into or out
// of several buffers in one syscall. What they save is the syscall: three
// writes of a header, a body and a terminator are one `writev`.
//
// `position` is `-1` for "wherever the descriptor is", which is node's `null`,
// and anything else seeks first: `preadv` and `pwritev` take one and POSIX's
// plain pair does not.
static int iov_of(TsArray *bufs, struct iovec *v, int max) {
  int n = 0;
  for (int64_t i = 0; i < bufs->len && n < max; i++) {
    TsArray *b = ((TsArray **)(void *)bufs->data)[i];
    if (!b) continue;
    v[n].iov_base = b->data;
    v[n].iov_len = (size_t)(b->len * b->elem_size);
    n++;
  }
  return n;
}

double ts_readv_sync(double fd, TsArray *bufs, double position) {
  struct iovec v[64];
  int n = iov_of(bufs, v, 64);
  ssize_t got = position < 0 ? readv((int)fd, v, n)
                             : preadv((int)fd, v, n, (off_t)position);
  if (got < 0) fs_throw(errno, "read", FS_BARE, "", NULL);
  return (double)got;
}

double ts_writev_sync(double fd, TsArray *bufs, double position) {
  struct iovec v[64];
  int n = iov_of(bufs, v, 64);
  ssize_t put = position < 0 ? writev((int)fd, v, n)
                             : pwritev((int)fd, v, n, (off_t)position);
  if (put < 0) fs_throw(errno, "write", FS_BARE, "", NULL);
  return (double)put;
}

void ts_access(TsString *path, double mode) {
  const char *p = tsi_cstr(path);
  if (access(p, (int)mode) != 0) FS_FAIL("access", p);
}

void ts_rename(TsString *from, TsString *to) {
  const char *a = tsi_cstr(from);
  char b[4096];
  snprintf(b, sizeof b, "%s", tsi_cstr(to));
  if (rename(a, b) != 0) fs_throw(errno, "rename", FS_TWO_PATHS, a, b);
}

// The bytes, through whichever of the three fast paths the platform has.
// Node's `copyFileSync` is `uv_fs_copyfile`, which tries the same ones.
static int copy_bytes(int in, int out, off_t size) {
#if defined(__linux__) && defined(SYS_copy_file_range)
  // The in-kernel copy, through the raw syscall: the wrapper is behind
  // `_GNU_SOURCE` and the runtime is compiled without it. A filesystem that
  // does not support it answers ENOSYS or EXDEV, which is what the read and
  // write loop below is still here for.
  off_t done = 0;
  while (done < size) {
    long k = syscall(SYS_copy_file_range, in, NULL, out, NULL,
                     (size_t)(size - done), 0u);
    if (k > 0) {
      done += k;
      continue;
    }
    if (k < 0 && errno == EINTR) continue;
    break;
  }
  if (done >= size) return 0;
  if (lseek(in, done, SEEK_SET) < 0 || lseek(out, done, SEEK_SET) < 0) return -1;
#else
  (void)size;
#endif
  char buf[65536];
  for (;;) {
    ssize_t n = read(in, buf, sizeof buf);
    if (n == 0) return 0;
    if (n < 0) {
      if (errno == EINTR) continue;
      return -1;
    }
    ssize_t off = 0;
    while (off < n) {
      ssize_t k = write(out, buf + off, (size_t)(n - off));
      if (k < 0) {
        if (errno == EINTR) continue;
        return -1;
      }
      off += k;
    }
  }
}

// `mode` is node's `COPYFILE_*` set: `EXCL` refuses an existing destination,
// and the two `FICLONE` bits ask for a reflink. Linux spells that `FICLONE`,
// and the difference between the two is what happens when the filesystem
// cannot: the plain one falls back to a copy and the forced one fails, which
// is what `uv_fs_copyfile` does with them too.
#define TS_COPYFILE_EXCL 1
#define TS_COPYFILE_FICLONE 2
#define TS_COPYFILE_FICLONE_FORCE 4

// Every failure here reports against `copyfile`, whichever syscall actually
// failed, because that is what node reports: `uv_fs_copyfile` is one operation
// to a caller and naming the `open` inside it would say where this
// implementation put its steps rather than what the program asked for.
void ts_copy_file(TsString *from, TsString *to, double mode) {
  const char *a = tsi_cstr(from);
  char b[4096];
  snprintf(b, sizeof b, "%s", tsi_cstr(to));
  int flags = (int)mode;
  int in = open(a, O_RDONLY | O_CLOEXEC);
  if (in < 0) fs_throw(errno, "copyfile", FS_TWO_PATHS, a, b);
  struct stat st;
  if (fstat(in, &st) != 0) {
    int e = errno;
    close(in);
    fs_throw(e, "copyfile", FS_TWO_PATHS, a, b);
  }
  int excl = (flags & TS_COPYFILE_EXCL) ? O_EXCL : 0;
  int out = open(b, O_WRONLY | O_CREAT | O_TRUNC | excl | O_CLOEXEC,
                 st.st_mode & 0777);
  if (out < 0) {
    int e = errno;
    close(in);
    fs_throw(e, "copyfile", FS_TWO_PATHS, a, b);
  }
  // The reflink, where it was asked for and the filesystem has it: no bytes
  // move at all, the two files sharing their extents until one is written to.
  if (flags & (TS_COPYFILE_FICLONE | TS_COPYFILE_FICLONE_FORCE)) {
    int cloned = -1;
#if defined(__linux__) && defined(FICLONE)
    cloned = ioctl(out, FICLONE, in);
#endif
    if (cloned == 0) {
      close(in);
      close(out);
      return;
    }
    if (flags & TS_COPYFILE_FICLONE_FORCE) {
      int e = errno ? errno : ENOTSUP;
      close(in);
      close(out);
      fs_throw(e, "copyfile", FS_TWO_PATHS, a, b);
    }
  }
  if (copy_bytes(in, out, st.st_size) != 0) {
    int e = errno;
    close(in);
    close(out);
    fs_throw(e, "copyfile", FS_TWO_PATHS, a, b);
  }
  close(in);
  close(out);
}

// One entry of a tree that is not a directory: a symbolic link is remade as a
// link rather than followed, and anything else is copied with its mode.
//
// Answers 0, or an errno having left `*form` saying which of node's own errors
// this is. `errorOnExist` is not a syscall failing; it is the caller asking to
// be told.
static int cp_one(const char *from, const char *to, const struct stat *st,
                  int force, int eexist, char *bad, size_t bad_n, char *bad2,
                  size_t bad2_n, enum FsForm *form) {
  struct stat there;
  int exists = lstat(to, &there) == 0;
  // A link is remade rather than copied, and **neither `force` nor
  // `errorOnExist` applies to one**: node replaces an existing link whatever
  // either says, and only refuses the one case where replacing it would put
  // the copy inside its own source.
  if (S_ISLNK(st->st_mode)) {
    char target[4096];
    ssize_t n = readlink(from, target, sizeof target - 1);
    if (n < 0) {
      snprintf(bad, bad_n, "%s", from);
      return errno;
    }
    target[n] = 0;
    if (exists && S_ISLNK(there.st_mode)) {
      char had[4096];
      ssize_t m = readlink(to, had, sizeof had - 1);
      if (m >= 0) {
        had[m] = 0;
        if (!strcmp(had, target)) return 0;
        // The destination's link points at a directory the source is inside
        // of, so following it would copy the tree into itself.
        size_t k = strlen(had);
        if (k > 0 && !strncmp(target, had, k) && target[k] == '/') {
          snprintf(bad, bad_n, "%s", had);
          snprintf(bad2, bad2_n, "%s", target);
          *form = FS_CP_CYCLE;
          return EINVAL;
        }
      }
    }
    if (exists) unlink(to);
    if (symlink(target, to) != 0) {
      snprintf(bad, bad_n, "%s", to);
      return errno;
    }
    return 0;
  }
  if (exists && eexist) {
    snprintf(bad, bad_n, "%s", to);
    *form = FS_CP_EXISTS;
    return EEXIST;
  }
  if (exists && !force) return 0;
  int in = open(from, O_RDONLY | O_CLOEXEC);
  if (in < 0) {
    snprintf(bad, bad_n, "%s", from);
    return errno;
  }
  int out = open(to, O_WRONLY | O_CREAT | O_TRUNC | O_CLOEXEC, st->st_mode & 0777);
  if (out < 0) {
    int e = errno;
    close(in);
    snprintf(bad, bad_n, "%s", to);
    return e;
  }
  int e = copy_bytes(in, out, st->st_size) != 0 ? errno : 0;
  // A destination that already existed keeps the mode it had unless it is set
  // here, which is what `open` with a mode does and does not.
  if (!e) fchmod(out, st->st_mode & 0777);
  close(in);
  close(out);
  if (e) snprintf(bad, bad_n, "%s", to);
  return e;
}

// A pair of directories still to walk. The queue makes the walk **breadth
// first**, which is node's: with two destinations already present, one at the
// top level and one below it, node reports the shallow one. Recursing into a
// directory as it is met would report the deep one, and `errorOnExist` is
// where that shows.
typedef struct {
  char *from;
  char *to;
} CpPair;

static int cp_tree(const char *root_from, const char *root_to, int force,
                   int eexist, char *bad, size_t bad_n, char *bad2,
                   size_t bad2_n, enum FsForm *form) {
  CpPair *queue = malloc(sizeof *queue);
  if (!queue) return ENOMEM;
  queue[0].from = strdup(root_from);
  queue[0].to = strdup(root_to);
  size_t n = 1, cap = 1, at = 0;
  int err = queue[0].from && queue[0].to ? 0 : ENOMEM;
  while (!err && at < n) {
    const char *from = queue[at].from;
    const char *to = queue[at].to;
    struct stat st;
    if (lstat(from, &st) != 0) {
      snprintf(bad, bad_n, "%s", from);
      err = errno;
      break;
    }
    if (mkdir(to, st.st_mode & 0777) != 0 && errno != EEXIST) {
      snprintf(bad, bad_n, "%s", to);
      err = errno;
      break;
    }
    size_t count = 0;
    DirEntry *names = dir_entries(from, &count, &err);
    if (!names) {
      snprintf(bad, bad_n, "%s", from);
      break;
    }
    for (size_t i = 0; i < count && !err; i++) {
      char a[4096];
      char b[4096];
      snprintf(a, sizeof a, "%s/%s", from, names[i].name);
      snprintf(b, sizeof b, "%s/%s", to, names[i].name);
      struct stat es;
      if (lstat(a, &es) != 0) {
        snprintf(bad, bad_n, "%s", a);
        err = errno;
        break;
      }
      if (S_ISDIR(es.st_mode)) {
        if (n == cap) {
          size_t next = cap * 2;
          CpPair *bigger = realloc(queue, next * sizeof *bigger);
          if (!bigger) {
            err = ENOMEM;
            break;
          }
          queue = bigger;
          cap = next;
        }
        queue[n].from = strdup(a);
        queue[n].to = strdup(b);
        if (!queue[n].from || !queue[n].to) {
          err = ENOMEM;
          break;
        }
        n++;
        continue;
      }
      err = cp_one(a, b, &es, force, eexist, bad, bad_n, bad2, bad2_n, form);
    }
    entries_free(names, count);
    at++;
  }
  for (size_t i = 0; i < n; i++) {
    free(queue[i].from);
    free(queue[i].to);
  }
  free(queue);
  return err;
}

// `cpSync` stats first, so a directory is refused the way node refuses it
// rather than however `open` happens to fail, and copied the way node copies
// it where `recursive` says to.
void ts_cp(TsString *from, TsString *to, int32_t recursive, int32_t force,
           int32_t error_on_exist) {
  const char *a = tsi_cstr(from);
  char b[4096];
  snprintf(b, sizeof b, "%s", tsi_cstr(to));
  struct stat st;
  if (lstat(a, &st) != 0) FS_FAIL("lstat", a);
  if (S_ISDIR(st.st_mode) && !recursive) {
    fs_throw(EISDIR, "cp", FS_CP_DIR, a, NULL);
  }
  // What is already at the destination, asked first as node asks it. A file
  // there is kept without `force` and refused with `errorOnExist`; from node
  // 26.10 a directory there is refused as well before anything is copied into
  // it, where the refusal used to come from the first file inside.
  struct stat there;
  if (!force && lstat(b, &there) == 0) {
    if (error_on_exist && (S_ISDIR(st.st_mode) || !S_ISLNK(st.st_mode))) {
      fs_throw(EEXIST, "cp", FS_CP_TARGET, b, NULL);
    }
    if (!S_ISDIR(st.st_mode) && !S_ISLNK(st.st_mode)) return;
  }
  if (!S_ISDIR(st.st_mode) && !recursive) {
    ts_copy_file(from, to, 0);
    return;
  }
  char bad[4096] = {0};
  enum FsForm form = FS_ONE_PATH;
  char bad2[4096] = {0};
  int err = S_ISDIR(st.st_mode)
                ? cp_tree(a, b, force, error_on_exist, bad, sizeof bad, bad2,
                          sizeof bad2, &form)
                : cp_one(a, b, &st, force, error_on_exist, bad, sizeof bad,
                         bad2, sizeof bad2, &form);
  if (err) {
    if (form == FS_CP_EXISTS) fs_throw(err, "cp", FS_CP_EXISTS, a, bad);
    if (form == FS_CP_CYCLE) fs_throw(err, "cp", FS_CP_CYCLE, bad, bad2);
    fs_throw(err, "cp", FS_ONE_PATH, bad[0] ? bad : a, NULL);
  }
}

// `throwIfNoEntry: false` answers nothing for a path that is not there, which
// is node's way of asking the question without a `try` around it. Only for a
// missing path: every other failure still throws, because a directory that
// cannot be read is not the same answer as a file that is not there.
TsStats *ts_stat(TsString *path, int32_t nofollow, int32_t throw_missing) {
  const char *p = tsi_cstr(path);
  FsStat st;
  if (fs_stat_of(p, -1, nofollow, &st) != 0) {
    if (!throw_missing && (errno == ENOENT || errno == ENOTDIR)) return NULL;
    FS_FAIL(nofollow ? "lstat" : "stat", p);
  }
  return stats_new(&st);
}

void ts_chmod(TsString *path, double mode) {
  const char *p = tsi_cstr(path);
  if (chmod(p, (mode_t)mode) != 0) FS_FAIL("chmod", p);
}

void ts_chown(TsString *path, double uid, double gid, int32_t nofollow) {
  const char *p = tsi_cstr(path);
  int ok = nofollow ? lchown(p, (uid_t)uid, (gid_t)gid)
                    : chown(p, (uid_t)uid, (gid_t)gid);
  if (ok != 0) FS_FAIL(nofollow ? "lchown" : "chown", p);
}

void ts_link(TsString *from, TsString *to, int32_t symbolic) {
  const char *a = tsi_cstr(from);
  char b[4096];
  snprintf(b, sizeof b, "%s", tsi_cstr(to));
  int ok = symbolic ? symlink(a, b) : link(a, b);
  if (ok != 0) fs_throw(errno, symbolic ? "symlink" : "link", FS_TWO_PATHS, a, b);
}

TsString *ts_readlink(TsString *path) {
  const char *p = tsi_cstr(path);
  char buf[4096];
  ssize_t n = readlink(p, buf, sizeof buf - 1);
  if (n < 0) FS_FAIL("readlink", p);
  buf[n] = 0;
  return ts_str_new_lit(buf);
}

TsString *ts_realpath(TsString *path) {
  const char *p = tsi_cstr(path);
  char buf[4096];
  if (!realpath(p, buf)) FS_FAIL("lstat", p);
  return ts_str_new_lit(buf);
}

// Node opens the path and truncates the descriptor, so a failure is reported
// against `open` rather than against `truncate`.
void ts_truncate(TsString *path, double len) {
  const char *p = tsi_cstr(path);
  int fd = open(p, O_WRONLY | O_CLOEXEC);
  if (fd < 0) FS_FAIL("open", p);
  int ok = ftruncate(fd, (off_t)len);
  int e = errno;
  close(fd);
  if (ok != 0) fs_throw(e, "ftruncate", FS_ONE_PATH, p, NULL);
}

void ts_utimes(TsString *path, double atime, double mtime, int32_t nofollow) {
  const char *p = tsi_cstr(path);
  struct timespec times[2];
  times[0].tv_sec = (time_t)atime;
  times[0].tv_nsec = (long)((atime - (double)(time_t)atime) * 1e9);
  times[1].tv_sec = (time_t)mtime;
  times[1].tv_nsec = (long)((mtime - (double)(time_t)mtime) * 1e9);
  if (utimensat(AT_FDCWD, p, times, nofollow ? AT_SYMLINK_NOFOLLOW : 0) != 0)
    FS_FAIL(nofollow ? "lutime" : "utime", p);
}

TsString *ts_mkdtemp(TsString *prefix) {
  char buf[4096];
  const char *p = tsi_cstr(prefix);
  if (snprintf(buf, sizeof buf, "%sXXXXXX", p) >= (int)sizeof buf)
    fs_throw(ENAMETOOLONG, "mkdtemp", FS_ONE_PATH, p, NULL);
  if (!mkdtemp(buf)) FS_FAIL("mkdtemp", p);
  return ts_str_new_lit(buf);
}

// ------------------------------------------------------ the descriptor half
//
// `openSync` answers a number rather than a `FileHandle`: node's sync surface
// is written against raw descriptors and its promise surface against handles,
// and a program that mixes them is using two different APIs.

double ts_open_sync(TsString *path, TsString *flag, double mode) {
  const char *p = tsi_cstr(path);
  const char *spelling = flag ? tsi_cstr(flag) : "r";
  int flags = 0;
  if (!open_flags(spelling ? spelling : "r", &flags)) {
    char msg[256];
    snprintf(msg, sizeof msg, "Unknown file open flag: %s", spelling ? spelling : "");
    tsi_throw_named("TypeError", msg);
  }
  int fd = open(p, flags | O_CLOEXEC, (mode_t)mode);
  if (fd < 0) FS_FAIL("open", p);
  return (double)fd;
}

// The three node has for a descriptor that this had only for a path. Each is
// the `f` form of the syscall beside it, and each reports against its own name
// the way node does: `fchmod` and not `chmod`.
void ts_fchmod_sync(double fd, double mode) {
  if (fchmod((int)fd, (mode_t)mode) != 0)
    fs_throw(errno, "fchmod", FS_BARE, "", NULL);
}

void ts_fchown_sync(double fd, double uid, double gid) {
  if (fchown((int)fd, (uid_t)uid, (gid_t)gid) != 0)
    fs_throw(errno, "fchown", FS_BARE, "", NULL);
}

void ts_futimes_sync(double fd, double atime, double mtime) {
  struct timespec times[2];
  times[0].tv_sec = (time_t)atime;
  times[0].tv_nsec = (long)((atime - (double)(time_t)atime) * 1e9);
  times[1].tv_sec = (time_t)mtime;
  times[1].tv_nsec = (long)((mtime - (double)(time_t)mtime) * 1e9);
  if (futimens((int)fd, times) != 0)
    fs_throw(errno, "futime", FS_BARE, "", NULL);
}

void ts_close_sync(double fd) {
  if (close((int)fd) != 0) fs_throw(errno, "close", FS_BARE, "", NULL);
}

TsStats *ts_fstat_sync(double fd) {
  FsStat st;
  if (fs_stat_of(NULL, (int)fd, 0, &st) != 0)
    fs_throw(errno, "fstat", FS_BARE, "", NULL);
  return stats_new(&st);
}

void ts_ftruncate_sync(double fd, double len) {
  if (ftruncate((int)fd, (off_t)len) != 0)
    fs_throw(errno, "ftruncate", FS_BARE, "", NULL);
}

void ts_fsync_sync(double fd, int32_t data_only) {
#if defined(__APPLE__)
  (void)data_only;
  int ok = fsync((int)fd);
#else
  int ok = data_only ? fdatasync((int)fd) : fsync((int)fd);
#endif
  if (ok != 0) fs_throw(errno, data_only ? "fdatasync" : "fsync", FS_BARE, "", NULL);
}

// `readSync(fd, buffer, offset, length, position)`. A position below zero is
// node's `null`: read from wherever the descriptor is.
double ts_read_sync(double fd, TsArray *into, double offset, double length,
                    double position) {
  tsi_check_range(into, offset, length);
  int64_t off = (int64_t)offset;
  int64_t want = (int64_t)length;
  ssize_t n;
  for (;;) {
    n = position < 0 ? read((int)fd, into->data + off, (size_t)want)
                     : pread((int)fd, into->data + off, (size_t)want,
                             (off_t)position);
    if (n >= 0) break;
    if (errno == EINTR) continue;
    fs_throw(errno, "read", FS_BARE, "", NULL);
  }
  return (double)n;
}

double ts_write_sync(double fd, TsArray *from, double offset, double length,
                     double position) {
  tsi_check_range(from, offset, length);
  int64_t off = (int64_t)offset;
  int64_t want = (int64_t)length;
  ssize_t n;
  for (;;) {
    n = position < 0 ? write((int)fd, from->data + off, (size_t)want)
                     : pwrite((int)fd, from->data + off, (size_t)want,
                              (off_t)position);
    if (n >= 0) break;
    if (errno == EINTR) continue;
    fs_throw(errno, "write", FS_BARE, "", NULL);
  }
  return (double)n;
}

// ---------------------------------------------------------- `fs.watchFile`
//
// A stat every interval rather than a notification, which is node's own shape
// and not a shortcut around one. `uv_fs_poll` has no descriptor for a poller
// to hold, and that is why node documents this one as reporting a change up to
// `interval` late and `fs.watch` as the one to prefer. So it is a repeating
// timer of the loop's own, and what it compares is the stat it took last time.
//
// One watcher per path however many listeners it has, because node keys them
// that way: a second `watchFile` over a path joins the first, and
// `unwatchFile` with no listener stops the lot.

typedef struct TsStatWatcher {
  int32_t rc;
  int32_t kind;
  // The live list, which is how a path finds the watcher it already has.
  // Borrowed both ways: an entry takes itself off at its stop and at its free.
  struct TsStatWatcher *next;
  char *path;
  // Borrowed. The timer holds a reference to this watcher, so a count that
  // reached zero means the timer has already gone.
  void *timer;
  // What the previous poll saw. A path that is not there answers zeroes rather
  // than nothing: node hands a listener a `Stats` either way, and the fields
  // are what say which it was.
  TsStats *last;
  int32_t stopped;
  TsListener *on_change;
} TsStatWatcher;

static TsStatWatcher *sw_live;

void ts_statwatcher_dup(void *p) {
  TsStatWatcher *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("dup of a StatWatcher whose count is already negative", w);
  if (w->kind != TS_OBJ_STATWATCHER)
    rc_fail("dup of a StatWatcher with a corrupt kind, probably already freed", w);
#endif
  w->rc++;
}

static void sw_unlink(TsStatWatcher *w) {
  for (TsStatWatcher **at = &sw_live; *at; at = &(*at)->next) {
    if (*at == w) {
      *at = w->next;
      w->next = NULL;
      return;
    }
  }
}

void ts_statwatcher_drop(void *p) {
  TsStatWatcher *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (w->rc < 0) rc_fail("drop of a StatWatcher whose count is already negative", w);
  if (w->kind != TS_OBJ_STATWATCHER)
    rc_fail("drop of a StatWatcher with a corrupt kind, probably already freed", w);
#endif
  if (--w->rc > 0) return;
  sw_unlink(w);
  tsi_listeners_free(&w->on_change);
  if (w->last) ts_stats_drop(w->last);
  free(w->path);
  ts_free(w, (int64_t)sizeof(TsStatWatcher));
}

TS_ELEM_OPS(ts_elem_statwatcher, void, ts_statwatcher_dup, ts_statwatcher_drop);

// What libuv compares, which is not every field it read. A plain read moves
// `atime` and node fires for none of those, so `atime` is out; `blocks` and
// `blksize` follow the size they are derived from and are out with it.
// Comparing all fourteen made every read of a watched file an event.
static int sw_same(const TsStats *a, const TsStats *b) {
  static const int fields[] = {TS_STAT_DEV, TS_STAT_INO, TS_STAT_MODE,
                               TS_STAT_NLINK, TS_STAT_UID, TS_STAT_GID,
                               TS_STAT_RDEV, TS_STAT_SIZE};
  for (size_t i = 0; i < sizeof fields / sizeof *fields; i++) {
    if (a->i[fields[i]] != b->i[fields[i]]) return 0;
  }
  static const int when[] = {TS_STAT_NS_MTIME, TS_STAT_NS_CTIME,
                             TS_STAT_NS_BIRTHTIME};
  for (size_t i = 0; i < sizeof when / sizeof *when; i++) {
    if (a->sec[when[i]] != b->sec[when[i]]) return 0;
    if (a->nsec[when[i]] != b->nsec[when[i]]) return 0;
  }
  return 1;
}

// The stat as node reports it, which for a path that is not there is a `Stats`
// of zeroes rather than an error: the listener's two arguments are always a
// pair of them.
static TsStats *sw_stat(const char *path) {
  FsStat st;
  memset(&st, 0, sizeof st);
  if (fs_stat_of(path, -1, 0, &st) != 0) memset(&st, 0, sizeof st);
  return stats_new(&st);
}

static void sw_poll(void *ctx) {
  TsStatWatcher *w = ctx;
  if (w->stopped) return;
  TsStats *now = sw_stat(w->path);
  if (sw_same(now, w->last)) {
    ts_stats_drop(now);
    return;
  }
  TsStats *was = w->last;
  w->last = now;
  // Borrowed by the listener, exactly as every other event's arguments are,
  // and the one this call took over is let go once the walk is done.
  void *args[2] = {now, was};
  ts_statwatcher_dup(w);
  tsi_emit(&w->on_change, args, 2);
  ts_stats_drop(was);
  ts_statwatcher_drop(w);
}

// A path that was not there when the watch began is node's one immediate
// answer: `uv_fs_poll` reports that first failed stat rather than storing it,
// so a listener hears once about a file that was missing all along and hears
// nothing more until it appears. A path that was there says nothing until it
// changes.
static void sw_first(void *ctx) {
  TsStatWatcher *w = ctx;
  if (w->stopped) return;
  void *args[2] = {w->last, w->last};
  tsi_emit(&w->on_change, args, 2);
}

static void sw_release(void *ctx) { ts_statwatcher_drop(ctx); }

void ts_statwatcher_stop(TsStatWatcher *w) {
  if (!w || w->stopped) return;
  w->stopped = 1;
  sw_unlink(w);
  void *t = w->timer;
  w->timer = NULL;
  // The cancel hands the timer's reference back, which may be the last one, so
  // this call holds one of its own across it.
  ts_statwatcher_dup(w);
  tsi_repeat_cancel(t);
  tsi_listeners_free(&w->on_change);
  ts_statwatcher_drop(w);
}

void ts_statwatcher_ref(TsStatWatcher *w) {
  if (w && w->timer) tsi_repeat_ref(w->timer, 1);
}

void ts_statwatcher_unref(TsStatWatcher *w) {
  if (w && w->timer) tsi_repeat_ref(w->timer, 0);
}

void ts_statwatcher_on_change(void *w, void *cb, double mode,
                              const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsStatWatcher *)w)->on_change, cb, (int32_t)mode);
}

TsStatWatcher *ts_watch_file(TsString *path, double interval,
                             int32_t persistent, void *cb) {
  const char *p = ts_str_flatten(path);
  for (TsStatWatcher *w = sw_live; w; w = w->next) {
    if (strcmp(w->path, p) != 0) continue;
    if (cb) tsi_listen(&w->on_change, cb, TS_LISTEN_ON);
    ts_statwatcher_dup(w);
    return w;
  }
  TsStatWatcher *w = ts_alloc((int64_t)sizeof(TsStatWatcher));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_STATWATCHER;
  w->path = strdup(p);
  if (cb) tsi_listen(&w->on_change, cb, TS_LISTEN_ON);
  struct stat st;
  int missing = stat(p, &st) != 0;
  w->last = sw_stat(p);
  w->next = sw_live;
  sw_live = w;
  // The timer's own reference, given back where it is cancelled.
  ts_statwatcher_dup(w);
  w->timer = tsi_repeat_new(interval, sw_poll, sw_release, w);
  if (!persistent) tsi_repeat_ref(w->timer, 0);
  if (missing) {
    ts_statwatcher_dup(w);
    tsi_defer(sw_first, w, sw_release);
  }
  return w;
}

void ts_unwatch_file(TsString *path, void *cb) {
  const char *p = ts_str_flatten(path);
  for (TsStatWatcher *w = sw_live; w; w = w->next) {
    if (strcmp(w->path, p) != 0) continue;
    // Node takes the one listener off and leaves the watcher running where
    // others are still on it; with no listener named it stops the watcher and
    // every listener with it.
    if (cb) {
      tsi_listen(&w->on_change, cb, TS_LISTEN_OFF);
      if (tsi_listening(w->on_change)) return;
    }
    ts_statwatcher_stop(w);
    return;
  }
}
