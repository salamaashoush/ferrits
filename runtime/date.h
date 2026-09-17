// What the rest of the runtime needs from `Date`, which is the two ends of it:
// the milliseconds a value holds and a value holding them.
//
// Everything else `date.c` exports is a member of `Date.prototype` and reached
// through the table rather than from C. `napi.c` is the first caller from
// another unit: a `Date` crossing the Node-API boundary is a double there and
// one of these here.
#ifndef TS_DATE_H
#define TS_DATE_H

#include "rt.h"

typedef struct TsDate TsDate;

TsDate *ts_date_new(double ms);
double ts_date_time(TsDate *d);
// `clone.c`'s, for the copy that finds one already made.
void ts_date_dup(void *p);
// `json.c`'s: `JSON.stringify` writes a date as the string `toJSON` answers,
// which is this one. It throws for an instant that is not one, so the caller
// tests `ts_date_time` for a NaN first.
TsString *ts_date_iso(TsDate *d);

// `intl.c`'s, which has the zone's name and not the fields: `toString` and
// `toTimeString` end in one, and which of the four arrangements is wanted is
// the constant.
enum { TSI_DATE_BOTH = 0, TSI_DATE_DAY = 1, TSI_DATE_CLOCK = 2, TSI_DATE_UTC = 3 };
TsString *tsi_date_text(TsDate *d, int which, const char *zone, int64_t zone_len);
double tsi_date_equivalent(double ms);
int64_t tsi_date_zone_offset(int64_t epoch_s);

#endif
