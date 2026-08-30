// The one part of a `TsBuf` that is not inline: growing it.
#include "buf.h"

void tsi_buf_grow(TsBuf *b, size_t need) {
  size_t want = b->cap ? b->cap * 2 : 1024;
  while (want < b->len + need) want *= 2;
  char *fresh = realloc(b->data, want);
  if (!fresh) trap("out of memory growing a buffer");
  b->data = fresh;
  b->cap = want;
}
