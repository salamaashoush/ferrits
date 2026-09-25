// The counted handle every `MediaValue` in TypeScript is: a WebCodecs
// decoder or encoder, and whatever else the media surfaces hold in C. One
// type to the compiler and a kind each to the unit that made it, which frees
// it through the function it left here, so a program links only the units it
// reaches.
#ifndef TS_MEDIA_H
#define TS_MEDIA_H

#include "rt.h"
#include "arraybuffer.h"

#include <stdbool.h>
#include <stdint.h>

typedef struct TsMediaValue {
  int32_t rc;
  int32_t kind;
  void (*release)(void *state);
  void *state;
} TsMediaValue;

TsMediaValue *tsi_media_value(void *state, void (*release)(void *state));
void ts_media_dup(TsMediaValue *value);
void ts_media_drop(TsMediaValue *value);
extern const TsElemOps ts_elem_media;

// The bytes a `Uint8Array` views, or null for one that is empty.
static inline const uint8_t *tsi_media_bytes(TsArray *view, size_t *len) {
  tsi_view_validate(view);
  *len = (size_t)view->len;
  return view->len > 0 ? (const uint8_t *)view->data : NULL;
}

#endif
