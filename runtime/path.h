// What the rest of the runtime needs from `node:path`: its algorithms over
// bytes, for a caller that builds a path for every name it reads and keeps
// almost none of them. `path.c` says why nothing here allocates.
#ifndef TS_PATH_H
#define TS_PATH_H

#include <stddef.h>

// Longer than this is a path no filesystem here will take.
#define TS_PATH_MAX 4096

// node's `join(a, b)` and `resolve(a, b)`, written into `out`, which holds
// `TS_PATH_MAX`, with a terminator. Each answers the length.
size_t tsi_path_join2(char *out, const char *a, size_t an, const char *b, size_t bn);
size_t tsi_path_resolve2(char *out, const char *a, size_t an, const char *b, size_t bn);

// node's `dirname` and `basename`, as the span of `s` each one is, or one of
// the short literals `dirname` answers where it is not a prefix.
const char *tsi_path_dirname(const char *s, size_t len, size_t *n);
const char *tsi_path_basename(const char *s, size_t len, size_t *n);

#endif
