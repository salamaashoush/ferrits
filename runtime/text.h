// What the rest of the runtime needs from strings.
#ifndef TS_TEXT_H
#define TS_TEXT_H

#include "rt.h"

TsString *tsi_str_alloc(char *data, int64_t len);
TsString *tsi_str_sub(TsString *s, int64_t from, int64_t to);
TsString *ts_str_new_lit(const char *lit);
TsString *ts_str_concat(TsString *a, TsString *b);
TsString *ts_num_to_str(double x);
TsString *ts_int_to_str(int64_t v);
TsString *ts_bool_to_str(int32_t b);
const char *ts_str_flatten(TsString *s);
const char *tsi_cstr(TsString *s);
void ts_str_dup(TsString *s);
void ts_str_drop(TsString *s);
int32_t ts_str_eq(TsString *a, TsString *b);
int32_t ts_str_cmp(TsString *a, TsString *b);
int64_t tsi_clamp_index(double v, int64_t len);
int64_t tsi_find_sub(const char *h, int64_t hn, const char *n, int64_t nn,
                     int64_t from);
uint32_t tsi_utf8_decode(const char *d, int adv);
int tsi_utf8_encode(uint32_t cp, char *out);

#endif
