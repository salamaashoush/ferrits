// A growable byte buffer that keeps its capacity between uses.
//
// Two places had grown one independently: `json.c` builds a document a piece
// at a time, and `inspect.c` accumulates the rendered parts of a value. Both
// wanted the same three things and for the same reason, which is why this is
// one file rather than two shapes that drift.
//
// **It is not a counted value and it holds none.** Everything here is `malloc`
// memory holding bytes, never a `TsString` or an object header, so nothing in
// it is reachable from the program and nothing in it is reference counted. The
// runtime's own allocator is deliberately not used: `tsi_bump_k` blocks are
// what `rc::runtime_counts` and the `live=` figure in `examples/leaks/`
// measure, and scratch that passed through there would read as a leak. A value
// crosses into the counted world at exactly one point per user, where the
// finished bytes are copied into a `TsString`.
//
// The capacity is kept on reset rather than freed. A program that prints in a
// loop settles at the high-water mark of one line and allocates nothing after
// that, which is the same argument `json.c` already made for documents:
//
//   the next document needs what the last one needed, and the growth stops
//   happening at all.
//
// `reserve` is inline and the growth is not, so the common path is a compare
// and a branch that is never taken twice.
#ifndef TS_BUF_H
#define TS_BUF_H

#include "rt.h"

#include <stdlib.h>
#include <string.h>

typedef struct TsBuf {
  char *data;
  size_t len, cap;
} TsBuf;

void tsi_buf_grow(TsBuf *b, size_t need);

static inline void tsi_buf_reserve(TsBuf *b, size_t need) {
  if (b->len + need > b->cap) tsi_buf_grow(b, need);
}

// Room for `n` bytes at the end, answered as a pointer the caller writes
// through. The caller advances `len` itself, which is what lets it write a
// bound it does not yet know the exact length of.
static inline char *tsi_buf_tip(TsBuf *b, size_t n) {
  tsi_buf_reserve(b, n);
  return b->data + b->len;
}

// Bytes appended, answered as the offset they landed at. An offset rather than
// a pointer because the buffer moves when it grows, and everything holding a
// position into it has to survive that.
static inline size_t tsi_buf_put(TsBuf *b, const void *p, size_t n) {
  tsi_buf_reserve(b, n);
  size_t off = b->len;
  // `tsi_copy_small` rather than `memcpy`: what goes in here is field names,
  // numbers and short words, and a `memcpy` of a length the compiler cannot
  // see is a call that costs more than the bytes it moves. It falls through to
  // `memcpy` itself past sixteen.
  tsi_copy_small(b->data + off, p, n);
  b->len += n;
  return off;
}

// Empty, and still as large as it ever had to be.
static inline void tsi_buf_reset(TsBuf *b) { b->len = 0; }

#endif
