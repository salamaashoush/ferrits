// The record an object keeps of the properties its type does not declare,
// for the reader that fills one. `order.c` says what it holds.
#ifndef TS_ORDER_H
#define TS_ORDER_H

#include "collections.h"
#include "rt.h"

#include <stdint.h>

void ts_order_add(uint8_t *log, int32_t cap, int32_t entry);
void ts_order_forget(uint8_t *log, int32_t cap, int32_t first, int32_t mask);
void ts_order_copy(uint8_t *log, int32_t cap, const uint8_t *from, int32_t from_cap, const uint8_t *map);

// The `index`th declared name of a layout as a string the caller owns, or
// NULL past the last.
TsString *tsi_rest_name(const uint8_t *names, int64_t size, int32_t index);
void tsi_rest_place(TsMap *rest, const uint8_t *names, int64_t size, int32_t index);
void ts_rest_mark(TsMap *rest, TsString *name);
void ts_rest_note(TsMap *rest, const uint8_t *names, int32_t size, int32_t index);
void ts_rest_forget(TsMap *rest, const uint8_t *names, int32_t size, int32_t first, int32_t mask);

#endif
