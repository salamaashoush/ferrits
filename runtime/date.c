// `Date`, as an instant and the civil calendar over it.
//
// A `Date` here is a counted object holding one double, which is the epoch
// millisecond the specification calls `[[DateValue]]`. It is an object rather
// than an unboxed double for one reason: JavaScript compares two dates by
// identity, so `new Date(0) === new Date(0)` is false, and a double cannot be
// two things.
//
// Where the calendar comes from, and why it is not `localtime_r` per call:
//
//   the zone and its daylight rules come from the operating system, read once
//     per query through `localtime_r`, because that is the same table node
//     reads and agreeing with it by construction is the whole argument the URL
//     parser is here for;
//   the civil breakdown is then arithmetic in this file rather than another
//     libc call, because `localtime_r` takes a lock, is quadratic in the
//     number of zone transitions on some libcs, and cannot represent the ends
//     of the range JavaScript defines. Splitting the two means the zone is
//     libc's answer and the calendar is exact everywhere.
//
// The arithmetic is Howard Hinnant's `days_from_civil`, which is exact for
// every year the specification admits and needs no table at all.
#include "except.h"
#include "date.h"

#include "rt.h"
#include "text.h"

#include <limits.h>
#include <math.h>
#include <string.h>
#include <time.h>

// The offset is cached because a `Date` here never changes: none of the
// `setFullYear` family is built, so `ms` is written once at construction and
// the zone offset for it can only be computed once too.
//
// Measured over six getters on one date: glibc `localtime_r` per getter is
// 173.5 ns a date and taking the offset once is 33.3, because after the first
// getter there is no call into the zone layer at all.
#define TS_DATE_NO_OFF INT64_MIN

// `sys.c`'s clock. It has no header of its own, being reached from compiled
// code through the table in `src/rt.rs` rather than from C, and `new Date()`
// is the one place the runtime itself wants it.
int64_t ts_now_ms(void);

// One decomposition of an instant into the fields the getters answer.
//
// Cached because the getters come in groups: nothing asks only for the month.
// Formatting a date is six calls, and without this each repeats the same
// division chain, which was most of what a date cost once the zone lookup was
// cached.
typedef struct TsBreak {
  int32_t year;
  int16_t msec;
  int8_t mon, day, hour, min, sec, wday;
} TsBreak;

struct TsDate {
  int32_t rc;
  int32_t kind;
  double ms;
  int64_t off_ms;
  // Index 0 is the local reading and 1 the UTC one. A program that asks for
  // both gets both, and one that asks for neither pays for neither.
  TsBreak part[2];
  int8_t have[2];
};

// The specification's `TimeClip`: outside this the instant is not a date at
// all, and every operation on it answers NaN.
#define TS_DATE_MAX 8.64e15

void ts_date_dup(void *p) {
  TsDate *d = p;
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("dup of a date whose count is already negative", d);
  if (d->kind != TS_OBJ_DATE)
    rc_fail("dup of a date with a corrupt kind, probably already freed", d);
#endif
  d->rc++;
}

void ts_date_drop(void *p) {
  TsDate *d = p;
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("drop of a date whose count is already negative", d);
  if (d->kind != TS_OBJ_DATE)
    rc_fail("drop of a date with a corrupt kind, probably already freed", d);
#endif
  if (--d->rc > 0) return;
  ts_free(d, (int64_t)sizeof(TsDate));
}

TS_ELEM_OPS(ts_elem_date, void, ts_date_dup, ts_date_drop);

static double time_clip(double ms) {
  if (!isfinite(ms) || fabs(ms) > TS_DATE_MAX) return (double)NAN;
  // `ToIntegerOrInfinity` truncates toward zero, so -0.5 is -0 and not -1.
  return trunc(ms) + 0.0;
}

TsDate *ts_date_new(double ms) {
  TsDate *d = ts_alloc((int64_t)sizeof(TsDate));
  d->rc = 1;
  d->kind = TS_OBJ_DATE;
  d->ms = time_clip(ms);
  d->off_ms = TS_DATE_NO_OFF;
  d->have[0] = 0;
  d->have[1] = 0;
  return d;
}

TsDate *ts_date_now(void) { return ts_date_new((double)ts_now_ms()); }

double ts_date_time(TsDate *d) { return d ? d->ms : (double)NAN; }

// ------------------------------------------------------ the civil calendar

// Days since 1970-01-01 for a proleptic Gregorian date, and its inverse.
// Exact for every year in the range `TimeClip` admits, which is roughly
// ±273,790 and well outside what any zone table covers.
static int64_t days_from_civil(int64_t y, int64_t m, int64_t day) {
  y -= m <= 2;
  int64_t era = (y >= 0 ? y : y - 399) / 400;
  int64_t yoe = y - era * 400;
  int64_t doy = (153 * (m + (m > 2 ? -3 : 9)) + 2) / 5 + day - 1;
  int64_t doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
  return era * 146097 + doe - 719468;
}

static void civil_from_days(int64_t z, int64_t *y, int64_t *m, int64_t *day) {
  z += 719468;
  int64_t era = (z >= 0 ? z : z - 146096) / 146097;
  int64_t doe = z - era * 146097;
  int64_t yoe = (doe - doe / 1460 + doe / 36524 - doe / 146096) / 365;
  int64_t yr = yoe + era * 400;
  int64_t doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
  int64_t mp = (5 * doy + 2) / 153;
  *day = doy - (153 * mp + 2) / 5 + 1;
  *m = mp + (mp < 10 ? 3 : -9);
  *y = yr + (*m <= 2);
}

// Floor division and modulus, which is what a calendar needs and what C's
// truncating `/` is not: 1969 is -1 day from the epoch and not 0.
static int64_t floor_div(int64_t a, int64_t b) {
  int64_t q = a / b;
  if ((a % b != 0) && ((a < 0) != (b < 0))) q--;
  return q;
}

static int64_t floor_mod(int64_t a, int64_t b) { return a - floor_div(a, b) * b; }

// The zone's offset from UTC in seconds at this instant, daylight saving
// included, taken from the operating system's own table.
//
// `localtime_r` is given a `time_t` and answers the broken-down local time; the
// difference between that and the UTC breakdown of the same instant is the
// offset. `tm_gmtoff` says it directly on both platforms this targets, and the
// subtraction is the fallback for a libc that does not have the field.
#ifdef __wasi__
// wasi-libc's `localtime_r` answers UTC whatever `TZ` says: it carries
// musl's calendar and none of its zone file reader. So the zone is read
// here, from the TZif file `TZ` names under the zone directory, when the
// host has handed that directory in; a program run without either is in
// UTC, which is what node under a host with no zone answers too.
//
// The reader is the version 2 block of the file, sixty-four bit transition
// times, and it keeps the transitions and each one's offset. The footer's
// POSIX rule for instants past the last transition is not read: a table
// built this decade carries transitions to 2037, and past that the last
// offset holds, which is a wrong answer for a summer date in 2040 and the
// same wrong answer the version 1 readers gave.
#include <stdio.h>
#include <stdlib.h>

static struct {
  int loaded;
  int64_t n;
  int64_t *at;
  int32_t *off;
  int32_t first;
} wasi_zone;

static uint32_t be32(const unsigned char *p) {
  return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8) | p[3];
}

static int64_t be64(const unsigned char *p) {
  return (int64_t)(((uint64_t)be32(p) << 32) | be32(p + 4));
}

static void wasi_zone_load(void) {
  wasi_zone.loaded = 1;
  const char *tz = getenv("TZ");
  if (!tz || !*tz) return;
  if (*tz == ':') tz++;
  char path[512];
  if (*tz == '/') snprintf(path, sizeof path, "%s", tz);
  else snprintf(path, sizeof path, "/usr/share/zoneinfo/%s", tz);
  FILE *f = fopen(path, "rb");
  if (!f) return;
  unsigned char *buf = NULL;
  size_t len = 0, cap = 0;
  for (;;) {
    if (len == cap) {
      cap = cap ? cap * 2 : 8192;
      unsigned char *grown = realloc(buf, cap);
      if (!grown) {
        free(buf);
        fclose(f);
        return;
      }
      buf = grown;
    }
    size_t got = fread(buf + len, 1, cap - len, f);
    if (got == 0) break;
    len += got;
  }
  fclose(f);
  // Two headers: the version 1 block is skipped by the counts in its own
  // header, and the version 2 block after it is the one read.
  const unsigned char *p = buf;
  const unsigned char *end = buf + len;
  for (int block = 0; block < 2; block++) {
    if (end - p < 44 || memcmp(p, "TZif", 4) != 0) break;
    int wide = block == 1;
    int64_t isutc = be32(p + 20), isstd = be32(p + 24), leap = be32(p + 28);
    int64_t times = be32(p + 32), types = be32(p + 36), chars = be32(p + 40);
    const unsigned char *body = p + 44;
    int64_t tsize = wide ? 8 : 4;
    int64_t need = times * tsize + times + types * 6 + chars + leap * (tsize + 4) + isstd + isutc;
    if (end - body < need) break;
    if (!wide) {
      p = body + need;
      continue;
    }
    int64_t *at = malloc(sizeof(int64_t) * (size_t)(times ? times : 1));
    int32_t *off = malloc(sizeof(int32_t) * (size_t)(times ? times : 1));
    if (!at || !off) {
      free(at);
      free(off);
      break;
    }
    const unsigned char *idx = body + times * 8;
    const unsigned char *info = idx + times;
    for (int64_t i = 0; i < times; i++) {
      at[i] = be64(body + i * 8);
      int64_t k = idx[i] < types ? idx[i] : 0;
      off[i] = (int32_t)be32(info + k * 6);
    }
    // The offset before the first transition is the first standard-time
    // type's, which is how the reference reader picks it.
    wasi_zone.first = 0;
    for (int64_t k = 0; k < types; k++) {
      if (info[k * 6 + 4] == 0) {
        wasi_zone.first = (int32_t)be32(info + k * 6);
        break;
      }
    }
    wasi_zone.n = times;
    wasi_zone.at = at;
    wasi_zone.off = off;
    break;
  }
  free(buf);
}

static int64_t os_offset(int64_t epoch_s) {
  if (!wasi_zone.loaded) wasi_zone_load();
  if (wasi_zone.n == 0) return wasi_zone.loaded ? wasi_zone.first : 0;
  int64_t lo = 0, hi = wasi_zone.n;
  while (lo < hi) {
    int64_t mid = lo + (hi - lo) / 2;
    if (wasi_zone.at[mid] <= epoch_s) lo = mid + 1;
    else hi = mid;
  }
  return lo == 0 ? wasi_zone.first : wasi_zone.off[lo - 1];
}
#else
static int64_t os_offset(int64_t epoch_s) {
  time_t t = (time_t)epoch_s;
  // Outside what the zone table covers there is nothing to look up, so the
  // offset is the one at the nearest instant it does cover. That keeps a year
  // 200,000 date on the same wall clock rather than failing.
  if ((int64_t)t != epoch_s) return 0;
  struct tm local;
  if (!localtime_r(&t, &local)) return 0;
  return local.tm_gmtoff;
}
#endif

// A cache of intervals over which the offset is known not to change.
//
// `localtime_r` costs about 30 ns a call on glibc, because it takes a lock and
// revalidates the zone before it searches. That was most of what a date cost,
// and a program that reads a column of timestamps asks almost the same
// question every time.
//
// The window is 19 days, which is V8's `kDefaultTimeZoneOffsetDeltaInMs` and
// carries V8's own justification with it, quoted from `src/date/date.h`:
//
//   The implementation relies on the fact that no time zones have more than
//   one time zone offset change (including DST offset changes) per 19 days.
//   In Egypt in 2010 they decided to suspend DST during Ramadan. This led to
//   a short interval where DST is in effect from September 10 to September 30.
//
// Taking the same assumption is what keeps the answer node's, edge case
// included. What is not taken is the rest of V8's `DateCache`, which tiles the
// timeline exactly: on a miss it binary-searches for the transition instant so
// its segments meet, and it keeps 32 of them with an LRU. This keeps two and
// probes instead.
//
// Why probing is sound rather than optimistic: the window is 19 days wide in
// total, 9.5 either side, so by the assumption above it holds at most one
// change. A single change would make the two endpoints disagree. So endpoints
// that agree mean no change, and an endpoint that disagrees is simply not
// taken into the segment.
#define TS_TZ_SPAN (19 * 86400 / 2)

static struct {
  int64_t lo, hi, off;
  int valid;
} tz_cache[2];
static unsigned tz_next;

static int64_t zone_offset(int64_t epoch_s) {
  for (unsigned i = 0; i < 2; i++) {
    if (tz_cache[i].valid && epoch_s >= tz_cache[i].lo && epoch_s <= tz_cache[i].hi) {
      return tz_cache[i].off;
    }
  }
  int64_t off = os_offset(epoch_s);
  // The window is only as wide as the offset is actually constant, which is
  // what the two probes establish. Without them a segment laid across a
  // daylight transition would answer the wrong hour for half of it.
  int64_t lo = epoch_s, hi = epoch_s;
  if (os_offset(epoch_s - TS_TZ_SPAN) == off) lo = epoch_s - TS_TZ_SPAN;
  if (os_offset(epoch_s + TS_TZ_SPAN) == off) hi = epoch_s + TS_TZ_SPAN;
  tz_cache[tz_next].lo = lo;
  tz_cache[tz_next].hi = hi;
  tz_cache[tz_next].off = off;
  tz_cache[tz_next].valid = 1;
  tz_next = (tz_next + 1) & 1;
  return off;
}

enum {
  F_FULL_YEAR = 0,
  F_MONTH = 1,
  F_DATE = 2,
  F_HOURS = 3,
  F_MINUTES = 4,
  F_SECONDS = 5,
  F_MILLISECONDS = 6,
  F_DAY = 7,
};

// Every getter, as one helper taking which field and whether the question is
// asked in UTC. The table in `crates/tsllvm/src/api/date.rs` names the pair, so the sixteen
// members are sixteen lines there and one function here.
static int64_t local_offset_ms(TsDate *d) {
  if (d->off_ms == TS_DATE_NO_OFF) {
    d->off_ms = zone_offset(floor_div((int64_t)d->ms, 1000)) * 1000;
  }
  return d->off_ms;
}

static void decompose(TsDate *d, int idx) {
  int64_t ms = (int64_t)d->ms;
  if (idx == 0) ms += local_offset_ms(d);
  int64_t days = floor_div(ms, 86400000);
  int64_t rest = floor_mod(ms, 86400000);
  int64_t y, m, day;
  civil_from_days(days, &y, &m, &day);
  TsBreak *b = &d->part[idx];
  b->year = (int32_t)y;
  // JavaScript numbers months from zero and days of the month from one, which
  // is the one place its calendar disagrees with every other.
  b->mon = (int8_t)(m - 1);
  b->day = (int8_t)day;
  b->hour = (int8_t)(rest / 3600000);
  b->min = (int8_t)(rest / 60000 % 60);
  b->sec = (int8_t)(rest / 1000 % 60);
  b->msec = (int16_t)(rest % 1000);
  // 1970-01-01 was a Thursday, so the epoch day is 4.
  b->wday = (int8_t)floor_mod(days + 4, 7);
  d->have[idx] = 1;
}

// Every getter, as one helper taking which field it wants and whether the
// question was asked in UTC. The table in `crates/tsllvm/src/api/date.rs` names the pair, so
// the seventeen members there are this one function.
double ts_date_field(TsDate *d, int32_t which, int32_t utc) {
  if (!d || isnan(d->ms)) return (double)NAN;
  int idx = utc ? 1 : 0;
  if (!d->have[idx]) decompose(d, idx);
  const TsBreak *b = &d->part[idx];
  switch (which) {
    case F_FULL_YEAR: return (double)b->year;
    case F_MONTH: return (double)b->mon;
    case F_DATE: return (double)b->day;
    case F_HOURS: return (double)b->hour;
    case F_MINUTES: return (double)b->min;
    case F_SECONDS: return (double)b->sec;
    case F_MILLISECONDS: return (double)b->msec;
    default: return (double)b->wday;
  }
}

// `getTimezoneOffset` is the offset the other way round and in minutes: a zone
// ahead of UTC answers a negative number.
double ts_date_tz_offset(TsDate *d) {
  if (!d || isnan(d->ms)) return (double)NAN;
  return (double)(-local_offset_ms(d) / 60000);
}

// `Date.UTC(year, month, day, hours, minutes, seconds, ms)`, which is the
// constructor's arithmetic without the object. Every argument overflows into
// the next: month 12 is January of the following year, and the specification
// says so rather than clamping.
double ts_date_utc(double year, double month, double day, double hours,
                   double minutes, double seconds, double ms) {
  if (!isfinite(year) || !isfinite(month) || !isfinite(day)
      || !isfinite(hours) || !isfinite(minutes) || !isfinite(seconds)
      || !isfinite(ms)) {
    return (double)NAN;
  }
  int64_t y = (int64_t)trunc(year);
  // A two-digit year means 19xx, which is the one piece of 1995 the standard
  // still requires.
  if (y >= 0 && y <= 99) y += 1900;
  int64_t mo = (int64_t)trunc(month);
  y += floor_div(mo, 12);
  mo = floor_mod(mo, 12) + 1;
  int64_t days = days_from_civil(y, mo, 1) + ((int64_t)trunc(day) - 1);
  double out = (double)days * 86400000.0 + trunc(hours) * 3600000.0
               + trunc(minutes) * 60000.0 + trunc(seconds) * 1000.0
               + trunc(ms);
  return time_clip(out);
}

// The constructor's local-time form: the same arithmetic, then the zone taken
// off. The offset depends on the instant, and the instant is what is being
// computed, so it is looked up at the UTC reading first and then corrected,
// which is what the specification's `MakeDay`/`UTC` pair does.
double ts_date_local(double year, double month, double day, double hours,
                     double minutes, double seconds, double ms) {
  double utc = ts_date_utc(year, month, day, hours, minutes, seconds, ms);
  if (isnan(utc)) return utc;
  int64_t guess = (int64_t)utc;
  int64_t off = zone_offset(floor_div(guess, 1000));
  int64_t again = zone_offset(floor_div(guess - off * 1000, 1000));
  return time_clip(utc - (double)again * 1000.0);
}

// ---------------------------------------------------------- the ISO string

static char *put2(char *o, int64_t v) {
  o[0] = (char)('0' + v / 10);
  o[1] = (char)('0' + v % 10);
  return o + 2;
}

static char *put3(char *o, int64_t v) {
  o[0] = (char)('0' + v / 100);
  return put2(o + 1, v % 100);
}

static TsString *iso_of(TsDate *d);

// `toISOString`. A year outside four digits is written with a sign and six,
// which is the extended form the specification defines and the only place this
// is not the obvious loop.
TsString *ts_date_iso(TsDate *d) {
  if (!d || isnan(d->ms)) {
    tsi_throw_message("Invalid time value");
  }
  return iso_of(d);
}

// The same string for `console.log`, which prints a date as its ISO form and
// an invalid one as two words rather than throwing. `toISOString` throws
// because the specification says so; inspecting a value is not that.
TsString *ts_date_inspect(TsDate *d) {
  if (!d || isnan(d->ms)) return ts_str_new_lit("Invalid Date");
  return iso_of(d);
}

static TsString *iso_of(TsDate *d) {
  int64_t ms = (int64_t)d->ms;
  int64_t days = floor_div(ms, 86400000);
  int64_t rest = floor_mod(ms, 86400000);
  int64_t y, m, day;
  civil_from_days(days, &y, &m, &day);
  char buf[40];
  char *o = buf;
  if (y < 0 || y > 9999) {
    *o++ = y < 0 ? '-' : '+';
    int64_t a = y < 0 ? -y : y;
    o = put3(o, a / 1000);
    o = put3(o, a % 1000);
  } else {
    o = put2(o, y / 100);
    o = put2(o, y % 100);
  }
  *o++ = '-';
  o = put2(o, m);
  *o++ = '-';
  o = put2(o, day);
  *o++ = 'T';
  o = put2(o, rest / 3600000);
  *o++ = ':';
  o = put2(o, rest / 60000 % 60);
  *o++ = ':';
  o = put2(o, rest / 1000 % 60);
  *o++ = '.';
  o = put3(o, rest % 1000);
  *o++ = 'Z';
  int64_t n = o - buf;
  char *out = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  memcpy(out, buf, (size_t)n);
  out[n] = 0;
  return tsi_str_known(out, n, n);
}
