// What the rest of the runtime needs from the file layer.
//
// One thing, and it is not really about files: the table that turns an errno
// into the name and the words node prints for it. Node's text is libuv's
// rather than `strerror`'s and the two disagree, so a message assembled any
// other way is a divergence. `fs.c` owns the table because it was the first
// caller; the socket layer reads the same rows, which is why the socket
// errnos are in it.
#ifndef TS_FS_H
#define TS_FS_H

#include "rt.h"

// `code` becomes the short name, "ECONNREFUSED", and `text` the words after
// it. An errno the table does not have answers "UNKNOWN" and "unknown error",
// which is what node does with one too.
void tsi_uv_error(int err, const char **code, const char **text);

// The call a system error names beside its errno: the syscall, and whichever
// of a path and a destination, an address and a port, or a host name it had.
// A field left NULL, or a port without `has_port`, is one the error lacks.
typedef struct TsSysCall {
  const char *syscall;
  const char *path;
  const char *dest;
  const char *address;
  const char *hostname;
  int32_t port;
  int32_t has_port;
  // The arguments a process that never started was given, lent.
  TsArray *args;
  // The code, where it is not the errno's: a failed lookup's `ENOTFOUND`.
  const char *code;
} TsSysCall;

// The `Error` node builds for a failed call, with `errno`, `code` and the
// call's fields on it, and the same thrown.
void *tsi_system_error(const char *message, int err, const TsSysCall *call);
[[noreturn]] void tsi_throw_system(const char *message, int err, const TsSysCall *call);

// The errors that carry a `code` and name no call. One of node's own is the
// class node throws it as with the `ERR_` name on it, an argument out of range
// being a `RangeError` under `ERR_OUT_OF_RANGE`. A library's failure is a plain
// `Error` with the library's status as its `errno` beside the name for it,
// which is how node reports zlib's: -3 and `Z_DATA_ERROR`. Neither goes through
// libuv's table, so a program that reaches only these does not link it.
void *tsi_coded_error(const char *type, const char *code, const char *message);
[[noreturn]] void tsi_throw_coded(const char *type, const char *code, const char *message);
void *tsi_status_error(const char *message, int status, const char *code);

// Node's `ERR_OUT_OF_RANGE` for a number, thrown: `name` is the argument as
// node spells it, `options.resolution` for a key of an options object, and
// `range` is what follows "It must be". The number is written the way node
// writes one it refused, which is not always the way JavaScript writes it.
[[noreturn]] void tsi_throw_out_of_range(const char *name, const char *range, double received);

// The descriptor a `FileHandle` is holding, handed over rather than lent: the
// handle answers -1 afterwards, so every operation on it is node's own "file
// closed" and its `close` resolves having nothing left to close.
//
// That is node's own ownership rule for `fh.createReadStream()` rather than a
// choice here: node's `fh.fd` is -1 after one, a second call is a `RangeError`
// naming the -1, and a `dup(2)` would leave the handle usable and diverge from
// each of those. Answers -1 for a handle that was already closed.
typedef struct TsFileHandle TsFileHandle;
int tsi_fh_take(TsFileHandle *h);

#endif
