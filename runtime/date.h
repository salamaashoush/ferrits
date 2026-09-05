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

#endif
