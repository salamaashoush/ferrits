// The order an object's properties were defined in, for a layout that keeps
// one: a list of field indices, one byte each and one more than the index,
// nought ending it, in the words after the layout's presence bits.
//
// JavaScript enumerates an object's own properties in the order they were
// first defined, and a property added after the literal comes after every
// one the literal wrote. A layout's field order cannot say that, and the
// orders its literals were spelled in cannot either, so the emitter writes
// the literal's order here, appends a property the first time a store makes
// it present, and takes one out when `delete` makes it absent.

#include <stdint.h>
#include <string.h>

static int32_t order_find(const uint8_t *log, int32_t cap, int32_t entry, int32_t *end) {
  int32_t at = -1, i = 0;
  for (; i < cap && log[i]; i++) {
    if (log[i] == entry) at = i;
  }
  *end = i;
  return at;
}

// Nought is no property, which is what a spread's bit being clear passes.
void ts_order_add(uint8_t *log, int32_t cap, int32_t entry) {
  int32_t end = 0;
  if (entry <= 0 || entry > 255 || order_find(log, cap, entry, &end) >= 0 || end >= cap) return;
  log[end] = (uint8_t)entry;
}

// Every entry whose field is one of the bits of `mask`, counting from
// `first`, taken out, the rest closing up behind it.
void ts_order_forget(uint8_t *log, int32_t cap, int32_t first, int32_t mask) {
  int32_t out = 0;
  for (int32_t i = 0; i < cap && log[i]; i++) {
    const int32_t field = log[i] - 1 - first;
    if (field >= 0 && field < 32 && (((uint32_t)mask >> field) & 1u)) continue;
    log[out++] = log[i];
  }
  if (out < cap) memset(log + out, 0, (size_t)(cap - out));
}

// Another object's order appended, each of its fields as `map` renames it
// into this layout and nought for one this layout does not have, which is
// what a spread writes.
void ts_order_copy(uint8_t *log, int32_t cap, const uint8_t *from, int32_t from_cap, const uint8_t *map) {
  for (int32_t i = 0; i < from_cap && from[i]; i++) {
    ts_order_add(log, cap, map[from[i] - 1]);
  }
}
