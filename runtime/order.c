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

#include "order.h"

#include "collections.h"
#include "rt.h"
#include "text.h"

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

// An object read out of a document may hold properties its type does not
// declare, and node keeps them where the document had them. A list of field
// indices cannot name one, so a value that has any keeps a record instead:
// every name it has, in the order it has them, an undeclared one with its
// value and a declared one with nothing, there only to say where it stands.
// The field is still where a declared property's value is. A value with no
// such property has no record and the list above is its order.
//
// `names` is the layout's declared names as `ts_json_read_key` reads them:
// each one's length in two bytes of seven bits, then the name.

static inline int64_t rest_name_len(const uint8_t *at) {
  return (int64_t)at[0] << 7 | at[1];
}

TsString *tsi_rest_name(const uint8_t *names, int64_t size, int32_t index) {
  const uint8_t *at = names;
  const uint8_t *stop = names + size;
  for (int32_t i = 0; at < stop; i++, at += 2 + rest_name_len(at)) {
    if (i != index) continue;
    const int64_t n = rest_name_len(at);
    char *bytes = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
    memcpy(bytes, at + 2, (size_t)n);
    bytes[n] = 0;
    return tsi_str_alloc(bytes, n);
  }
  return NULL;
}

// A declared property's place in the record: where it already is, or the end.
void tsi_rest_place(TsMap *rest, const uint8_t *names, int64_t size, int32_t index) {
  TsString *name = tsi_rest_name(names, size, index);
  if (!name) return;
  if (!ts_map_slot(rest, 0, name)) ts_map_set_value(rest, 0, name, 0);
  ts_str_drop(name);
}

// The same by name, for a copy being put together from values that have
// their own: each of their names goes in where the copy first has it.
void ts_rest_mark(TsMap *rest, TsString *name) {
  if (!ts_map_slot(rest, 0, name)) ts_map_set_value(rest, 0, name, 0);
}

// A declared property written for the first time goes after everything the
// value already has, the undeclared ones included.
void ts_rest_note(TsMap *rest, const uint8_t *names, int32_t size, int32_t index) {
  if (rest) tsi_rest_place(rest, names, size, index);
}

// And one `delete` took away leaves the record, so that put back it goes to
// the end. The bits of `mask` are fields, counting from `first`.
void ts_rest_forget(TsMap *rest, const uint8_t *names, int32_t size, int32_t first, int32_t mask) {
  if (!rest) return;
  for (int32_t bit = 0; bit < 32; bit++) {
    if (!(((uint32_t)mask >> bit) & 1u)) continue;
    TsString *name = tsi_rest_name(names, size, first + bit);
    if (!name) continue;
    ts_map_delete(rest, 0, name);
    ts_str_drop(name);
  }
}
