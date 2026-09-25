// The counted handle the media surfaces share, and nothing else, so a unit
// that makes one pays for this and not for the others.

#include "media.h"

#include <stdlib.h>

TsMediaValue *tsi_media_value(void *state, void (*release)(void *state)) {
  TsMediaValue *value = tsi_xalloc_k(sizeof *value, TS_K_MISC);
  value->rc = 1;
  value->kind = TS_OBJ_MEDIA;
  value->release = release;
  value->state = state;
  return value;
}

void ts_media_dup(TsMediaValue *value) {
  if (!value || (void *)value == tsi_null) return;
#ifdef TS_RC_CHECK
  if (value->rc <= 0 || value->kind != TS_OBJ_MEDIA) rc_fail("invalid media dup", value);
#endif
  value->rc++;
}

__attribute__((noinline)) static void media_free(TsMediaValue *value) {
  if (value->release) value->release(value->state);
  tsi_stat_release(sizeof *value);
  free(value);
}

void ts_media_drop(TsMediaValue *value) {
  if (!value || (void *)value == tsi_null) return;
#ifdef TS_RC_CHECK
  if (value->rc <= 0 || value->kind != TS_OBJ_MEDIA) rc_fail("invalid media drop", value);
#endif
  if (--value->rc > 0) return;
  media_free(value);
}

TS_ELEM_OPS(ts_elem_media, TsMediaValue, ts_media_dup, ts_media_drop);
