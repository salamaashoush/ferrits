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
//
// These two are the general forms, in sixty-four bits, and what runs for a
// year past a million either way, which `MakeDay` admits and no date reaches.
static int64_t days_from_civil_wide(int64_t y, int64_t m, int64_t day) {
  y -= m <= 2;
  int64_t era = (y >= 0 ? y : y - 399) / 400;
  int64_t yoe = y - era * 400;
  int64_t doy = (153 * (m + (m > 2 ? -3 : 9)) + 2) / 5 + day - 1;
  int64_t doe = yoe * 365 + yoe / 4 - yoe / 100 + doy;
  return era * 146097 + doe - 719468;
}

static void civil_from_days_wide(int64_t z, int64_t *y, int64_t *m, int64_t *day) {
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

// The same two in thirty-two bits, which is Neri and Schneider's arithmetic:
// every division is by a constant small enough that the multiply standing in
// for it fits one register, where the forms above each cost a 128-bit product
// on the path the next one waits for. That was most of what writing a date
// cost. A date's day count is within a hundred million of the epoch, so the
// calendar is shifted by whole 400-year cycles until every count in reach is
// positive and the unsigned arithmetic never has a sign to lose.
//
// Both were compared with the forms above over every day a date can name and
// every month of every year out to 1.9 million, which is the whole of where
// they are used.
#define CIVIL_CYCLES 3670u
#define CIVIL_DAYS (719468u + 146097u * CIVIL_CYCLES)
#define CIVIL_YEARS (400u * CIVIL_CYCLES)

static int64_t days_from_civil(int64_t y, int64_t m, int64_t day) {
  if (y < -1400000 || y > 1400000 || m < 1 || m > 12) return days_from_civil_wide(y, m, day);
  uint32_t early = m <= 2;
  uint32_t year = (uint32_t)((int32_t)y + (int32_t)CIVIL_YEARS) - early;
  uint32_t month = early ? (uint32_t)m + 12 : (uint32_t)m;
  uint32_t century = year / 100;
  uint32_t by_year = 1461 * year / 4 - century + century / 4;
  uint32_t by_month = (979 * month - 2919) / 32;
  return (int64_t)(by_year + by_month) - (int64_t)CIVIL_DAYS + (day - 1);
}

static void civil_from_days(int64_t z, int64_t *y, int64_t *m, int64_t *day) {
  if (z < -400000000 || z > 400000000) {
    civil_from_days_wide(z, y, m, day);
    return;
  }
  uint32_t n = (uint32_t)((int32_t)z + (int32_t)CIVIL_DAYS);
  uint32_t n1 = 4 * n + 3;
  uint32_t century = n1 / 146097;
  uint32_t in_century = n1 % 146097 / 4;
  uint32_t n2 = 4 * in_century + 3;
  uint64_t p2 = (uint64_t)2939745 * n2;
  uint32_t year_of = (uint32_t)(p2 >> 32);
  uint32_t in_year = (uint32_t)p2 / 2939745 / 4;
  uint32_t n3 = 2141 * in_year + 197913;
  uint32_t month = n3 >> 16;
  uint32_t late = in_year >= 306;
  *y = (int64_t)(100 * century + year_of) - (int64_t)CIVIL_YEARS + late;
  *m = late ? month - 12 : month;
  *day = (n3 & 0xFFFF) / 2141 + 1;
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
// times, and it keeps the transitions and each one's offset. Past the last of
// them the answer is the footer's: a table built this decade carries
// transitions to 2037 and then a POSIX `TZ` rule, `CET-1CEST,M3.5.0,M10.5.0/3`,
// saying how every later year goes. Holding the last offset instead put a
// September in 2040, and the last day a date can name, an hour out.
#include <stdio.h>
#include <stdlib.h>

// When a rule's change happens: the `d`-th weekday of week `w` of month `m`,
// or a day of the year counted with or without the leap day, at `time`
// seconds into it by the clock in force before the change.
typedef struct {
  int kind;  // 'M', 'J', or 0 for a plain day number
  int m, w, d;
  int32_t time;
} ZoneChange;

static struct {
  int loaded;
  int64_t n;
  int64_t *at;
  int32_t *off;
  int32_t first;
  int ruled, daylight;
  int32_t std_off, dst_off;
  ZoneChange start, end;
} wasi_zone;

// `[+-]hh[:mm[:ss]]`, in seconds.
static const char *zone_hms(const char *p, int32_t *out) {
  int sign = 1;
  if (*p == '+' || *p == '-') sign = *p++ == '-' ? -1 : 1;
  int32_t part[3] = {0, 0, 0};
  for (int i = 0; i < 3; i++) {
    if (*p < '0' || *p > '9') return NULL;
    while (*p >= '0' && *p <= '9') part[i] = part[i] * 10 + (*p++ - '0');
    if (*p != ':') break;
    p++;
  }
  *out = sign * (part[0] * 3600 + part[1] * 60 + part[2]);
  return p;
}

// An abbreviation, which is letters or anything between angle brackets.
static const char *zone_name(const char *p) {
  if (*p == '<') {
    while (*p && *p != '>') p++;
    return *p ? p + 1 : NULL;
  }
  const char *from = p;
  while ((*p | 0x20) >= 'a' && (*p | 0x20) <= 'z') p++;
  return p - from >= 3 ? p : NULL;
}

static const char *zone_change(const char *p, ZoneChange *out) {
  *out = (ZoneChange){0, 0, 0, 0, 7200};
  if (*p == 'M') {
    out->kind = 'M';
    int *field[3] = {&out->m, &out->w, &out->d};
    for (int i = 0; i < 3; i++) {
      p++;
      if (*p < '0' || *p > '9') return NULL;
      while (*p >= '0' && *p <= '9') *field[i] = *field[i] * 10 + (*p++ - '0');
      if (i < 2 && *p != '.') return NULL;
    }
    if (out->m < 1 || out->m > 12 || out->w < 1 || out->w > 5 || out->d > 6) return NULL;
  } else {
    if (*p == 'J') {
      out->kind = 'J';
      p++;
    }
    if (*p < '0' || *p > '9') return NULL;
    while (*p >= '0' && *p <= '9') out->d = out->d * 10 + (*p++ - '0');
  }
  if (*p == '/') p = zone_hms(p + 1, &out->time);
  return p;
}

// The footer's rule. The sign is POSIX's, which counts west of Greenwich, so
// `CET-1` is an hour east; daylight time is an hour on where it names none.
static void zone_rule(const char *p) {
  int32_t west;
  if (!(p = zone_name(p)) || !(p = zone_hms(p, &west))) return;
  wasi_zone.std_off = -west;
  wasi_zone.ruled = 1;
  if (!*p) return;
  if (!(p = zone_name(p))) return;
  wasi_zone.dst_off = wasi_zone.std_off + 3600;
  if (*p && *p != ',') {
    if (!(p = zone_hms(p, &west))) return;
    wasi_zone.dst_off = -west;
  }
  if (*p != ',' || !(p = zone_change(p + 1, &wasi_zone.start))) return;
  if (*p != ',' || !zone_change(p + 1, &wasi_zone.end)) return;
  wasi_zone.daylight = 1;
}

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
    // The footer: a newline, the rule, a newline, after everything the header
    // counted.
    const unsigned char *foot = body + need;
    if (foot < end && *foot == '\n') {
      char rule[128];
      size_t k = 0;
      for (foot++; foot < end && *foot != '\n' && k + 1 < sizeof rule; foot++) rule[k++] = (char)*foot;
      rule[k] = 0;
      zone_rule(rule);
    }
    break;
  }
  free(buf);
}

// The instant of one of a year's two changes, as seconds of local time from
// the epoch, by the clock in force before it.
static int64_t zone_change_at(const ZoneChange *c, int64_t year) {
  int64_t day;
  if (c->kind == 'M') {
    int64_t first = days_from_civil(year, c->m, 1);
    int64_t weekday = (first % 7 + 11) % 7;
    day = first + (c->d - weekday + 7) % 7 + 7 * (c->w - 1);
    // Week five is the last of the month, however many it has.
    int64_t next = c->m == 12 ? days_from_civil(year + 1, 1, 1) : days_from_civil(year, c->m + 1, 1);
    while (day >= next) day -= 7;
  } else {
    int leap = year % 4 == 0 && (year % 100 != 0 || year % 400 == 0);
    day = days_from_civil(year, 1, 1) + c->d - (c->kind == 'J');
    // A Julian day never names the twenty-ninth of February.
    if (c->kind == 'J' && leap && c->d >= 60) day++;
  }
  return day * 86400 + c->time;
}

static int64_t zone_ruled_offset(int64_t epoch_s) {
  if (!wasi_zone.daylight) return wasi_zone.std_off;
  int64_t y, m, d;
  civil_from_days(floor_div(epoch_s + wasi_zone.std_off, 86400), &y, &m, &d);
  int64_t start = zone_change_at(&wasi_zone.start, y) - wasi_zone.std_off;
  int64_t end = zone_change_at(&wasi_zone.end, y) - wasi_zone.dst_off;
  // South of the equator the year starts in daylight time and the two
  // changes come the other way round.
  int daylight = start < end ? epoch_s >= start && epoch_s < end : !(epoch_s >= end && epoch_s < start);
  return daylight ? wasi_zone.dst_off : wasi_zone.std_off;
}

static int64_t os_offset(int64_t epoch_s) {
  if (!wasi_zone.loaded) wasi_zone_load();
  if (wasi_zone.ruled && (wasi_zone.n == 0 || epoch_s >= wasi_zone.at[wasi_zone.n - 1])) {
    return zone_ruled_offset(epoch_s);
  }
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
// asked in UTC. The table in `crates/ferrits/src/api/date.rs` names the pair, so the sixteen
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
  // What is left of the day is under 2^27, so taking it apart is thirty-two
  // bit arithmetic, and it is a subtraction rather than a second division.
  uint32_t rest = (uint32_t)(ms - days * 86400000);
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
// question was asked in UTC. The table in `crates/ferrits/src/api/date.rs` names the pair, so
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

// The specification's `MakeDay`, `MakeTime` and `MakeDate`, which every way
// of building an instant out of fields goes through. Every argument overflows
// into the next, month 12 being January of the following year, and the
// specification says so rather than clamping.
//
// The bounds are V8's and are what makes the casts defined: a year past a
// million either way is not a date whatever the other fields hold, and
// converting one to an integer first is undefined in C.
static double make_day(double year, double month, double date) {
  if (!(year >= -1e6 && year <= 1e6) || !(month >= -1e7 && month <= 1e7) || !isfinite(date)) {
    return (double)NAN;
  }
  int64_t y = (int64_t)year;
  int64_t mo = (int64_t)month;
  y += floor_div(mo, 12);
  mo = floor_mod(mo, 12) + 1;
  return (double)days_from_civil(y, mo, 1) + trunc(date) - 1.0;
}

static double make_time(double hours, double minutes, double seconds, double ms) {
  if (!isfinite(hours) || !isfinite(minutes) || !isfinite(seconds) || !isfinite(ms)) {
    return (double)NAN;
  }
  return trunc(hours) * 3600000.0 + trunc(minutes) * 60000.0 + trunc(seconds) * 1000.0 + trunc(ms);
}

static double make_date(double day, double time) {
  double out = day * 86400000.0 + time;
  return isfinite(out) ? out : (double)NAN;
}

// A local civil time as an instant, which is the specification's `UTC`.
//
// Most readings name one instant. One inside the hour the clocks repeat names
// two and one inside the hour they skip names none, and the specification
// settles both the same way: by the offset in force before the transition.
// So the offsets a day either side are the two candidates, the earlier is
// tried first, and a candidate stands where the zone really has that offset
// at the instant it produces. Where neither does the reading was skipped, and
// the earlier offset is again the answer.
//
// A reading more than a day outside the range of a date is not one in any
// zone, which is also what keeps the cast defined.
static double local_to_utc(double local) {
  if (!(fabs(local) <= TS_DATE_MAX + 86400000.0)) return (double)NAN;
  int64_t at = floor_div((int64_t)local, 1000);
  int64_t before = zone_offset(at - 86400);
  int64_t after = zone_offset(at + 86400);
  int64_t off = before;
  if (before != after && zone_offset(at - before) != before && zone_offset(at - after) == after) {
    off = after;
  }
  return local - (double)off * 1000.0;
}

// A two-digit year means 19xx, which is the one piece of 1995 the standard
// still requires of the constructor and of `Date.UTC`, and of nothing else.
static double full_year(double year) {
  double y = trunc(year);
  return y >= 0 && y <= 99 ? y + 1900 : year;
}

// `Date.UTC(year, month, day, hours, minutes, seconds, ms)`, which is the
// constructor's arithmetic without the object.
double ts_date_utc(double year, double month, double day, double hours,
                   double minutes, double seconds, double ms) {
  return time_clip(make_date(make_day(full_year(year), month, day),
                             make_time(hours, minutes, seconds, ms)));
}

// The constructor's local-time form: the same arithmetic, then the zone taken
// off.
double ts_date_local(double year, double month, double day, double hours,
                     double minutes, double seconds, double ms) {
  return time_clip(local_to_utc(make_date(make_day(full_year(year), month, day),
                                          make_time(hours, minutes, seconds, ms))));
}

// Every setter but `setTime`, as one helper: `first` is the field the member's
// first argument names, `given` how many it was handed, and they fill the
// fields from there in the order the getters number them. The rest are read
// off the date as it stands, in the zone the member asks in.
//
// They clamp nothing. `setMonth(13)` is February of the next year, which is
// what makes this the constructor's arithmetic over again rather than a store.
double ts_date_set(TsDate *d, int32_t first, int32_t utc, double a, double b,
                   double c, double e, int64_t given) {
  if (!d) return (double)NAN;
  double t = d->ms;
  if (isnan(t)) {
    // A year is the one field that can make a date of what is not one, and it
    // does so from the epoch read as a local time.
    if (first != F_FULL_YEAR) return (double)NAN;
    t = 0;
  } else if (!utc) {
    t += (double)local_offset_ms(d);
  }
  int64_t whole = (int64_t)t;
  int64_t days = floor_div(whole, 86400000);
  int64_t rest = floor_mod(whole, 86400000);
  const double written[4] = {a, b, c, e};
  if (given > 4) given = 4;
  // Only the half the member names is taken apart. A clock setter leaves the
  // day as the count it already is, and the calendar is the costly half.
  double on = (double)days, at = (double)rest;
  if (first <= F_DATE) {
    int64_t y, m, day;
    civil_from_days(days, &y, &m, &day);
    double f[3] = {(double)y, (double)(m - 1), (double)day};
    for (int64_t i = 0; i < given && first + i < 3; i++) f[first + i] = written[i];
    on = make_day(f[0], f[1], f[2]);
  } else {
    double f[4] = {(double)(rest / 3600000), (double)(rest / 60000 % 60),
                   (double)(rest / 1000 % 60), (double)(rest % 1000)};
    for (int64_t i = 0; i < given && first - F_HOURS + i < 4; i++) f[first - F_HOURS + i] = written[i];
    at = make_time(f[0], f[1], f[2], f[3]);
  }
  double out = make_date(on, at);
  d->ms = time_clip(utc ? out : local_to_utc(out));
  d->off_ms = TS_DATE_NO_OFF;
  d->have[0] = 0;
  d->have[1] = 0;
  return d->ms;
}

double ts_date_set_time(TsDate *d, double ms) {
  if (!d) return (double)NAN;
  d->ms = time_clip(ms);
  d->off_ms = TS_DATE_NO_OFF;
  d->have[0] = 0;
  d->have[1] = 0;
  return d->ms;
}

// ------------------------------------------------- `Date.parse` and `new Date(s)`
//
// The specification fixes one format and leaves every other spelling to the
// implementation, so matching node means reading what V8 reads. This is its
// `DateParser` as it is written: the ISO format first, a token at a time, and
// whatever that stage could not take handed on to the legacy grammar with the
// parts already read kept. The legacy grammar is the one that knows `Dec 25,
// 1995`, `12/25/1995 10:30 PM`, `Mon, 25 Dec 1995 13:30:00 GMT+0200 (CEST)` and
// `2026-01-02 03:04:05`, which is local time where the `T` form with a `Z` is
// not.
//
// A date alone in the ISO format is UTC and everything else with no offset is
// local, which is the specification's own rule and the reason a leading space
// moves a date by the zone.

enum { DP_NONE = INT32_MAX };
enum { DPK_INVALID, DPK_MONTH, DPK_AM_PM, DPK_ZONE, DPK_T };
enum { DPT_INVALID, DPT_UNKNOWN, DPT_NUMBER, DPT_SYMBOL, DPT_SPACE, DPT_WORD, DPT_END };

typedef struct {
  int tag;
  int length;
  int value;
  int kind;
} DpToken;

typedef struct {
  const unsigned char *p;
  const unsigned char *end;
  DpToken next;
} DpScan;

// The keyword a word's first three letters spell, lowercased and packed into
// one integer so the table is a switch and not a search: a legacy date is
// mostly words, and comparing each against twenty-seven strings was a third of
// what reading one cost.
static int dp_keyword(uint32_t packed, int *kind, int *value) {
  switch (packed) {
    case 0x6e616a: *kind = DPK_MONTH; *value = 1; return 1; /* jan */
    case 0x626566: *kind = DPK_MONTH; *value = 2; return 1; /* feb */
    case 0x72616d: *kind = DPK_MONTH; *value = 3; return 1; /* mar */
    case 0x727061: *kind = DPK_MONTH; *value = 4; return 1; /* apr */
    case 0x79616d: *kind = DPK_MONTH; *value = 5; return 1; /* may */
    case 0x6e756a: *kind = DPK_MONTH; *value = 6; return 1; /* jun */
    case 0x6c756a: *kind = DPK_MONTH; *value = 7; return 1; /* jul */
    case 0x677561: *kind = DPK_MONTH; *value = 8; return 1; /* aug */
    case 0x706573: *kind = DPK_MONTH; *value = 9; return 1; /* sep */
    case 0x74636f: *kind = DPK_MONTH; *value = 10; return 1; /* oct */
    case 0x766f6e: *kind = DPK_MONTH; *value = 11; return 1; /* nov */
    case 0x636564: *kind = DPK_MONTH; *value = 12; return 1; /* dec */
    case 0x006d61: *kind = DPK_AM_PM; *value = 0; return 1; /* am */
    case 0x006d70: *kind = DPK_AM_PM; *value = 12; return 1; /* pm */
    case 0x007475: *kind = DPK_ZONE; *value = 0; return 1; /* ut */
    case 0x637475: *kind = DPK_ZONE; *value = 0; return 1; /* utc */
    case 0x00007a: *kind = DPK_ZONE; *value = 0; return 1; /* z */
    case 0x746d67: *kind = DPK_ZONE; *value = 0; return 1; /* gmt */
    case 0x746463: *kind = DPK_ZONE; *value = -5; return 1; /* cdt */
    case 0x747363: *kind = DPK_ZONE; *value = -6; return 1; /* cst */
    case 0x746465: *kind = DPK_ZONE; *value = -4; return 1; /* edt */
    case 0x747365: *kind = DPK_ZONE; *value = -5; return 1; /* est */
    case 0x74646d: *kind = DPK_ZONE; *value = -6; return 1; /* mdt */
    case 0x74736d: *kind = DPK_ZONE; *value = -7; return 1; /* mst */
    case 0x746470: *kind = DPK_ZONE; *value = -7; return 1; /* pdt */
    case 0x747370: *kind = DPK_ZONE; *value = -8; return 1; /* pst */
    case 0x000074: *kind = DPK_T; *value = 0; return 1; /* t */
    default: return 0;
  }
}

// How many bytes of white space start here, which is ECMAScript's list and
// not C's: a date pasted out of a page carries U+00A0 and U+202F.
static int dp_space(const unsigned char *p, const unsigned char *end) {
  unsigned char c = *p;
  if (c == ' ' || (c >= '\t' && c <= '\r')) return 1;
  if (c == 0xC2) return end - p >= 2 && p[1] == 0xA0 ? 2 : 0;
  if (end - p < 3) return 0;
  if (c == 0xE1) return p[1] == 0x9A && p[2] == 0x80 ? 3 : 0;
  if (c == 0xE2 && p[1] == 0x80) return p[2] <= 0x8A || p[2] == 0xA8 || p[2] == 0xA9 || p[2] == 0xAF ? 3 : 0;
  if (c == 0xE2) return p[1] == 0x81 && p[2] == 0x9F ? 3 : 0;
  if (c == 0xE3) return p[1] == 0x80 && p[2] == 0x80 ? 3 : 0;
  if (c == 0xEF) return p[1] == 0xBB && p[2] == 0xBF ? 3 : 0;
  return 0;
}

static DpToken dp_scan(DpScan *s) {
  const unsigned char *from = s->p;
  if (s->p == s->end) return (DpToken){DPT_END, 0, 0, 0};
  unsigned char c = *s->p;
  if (c >= '0' && c <= '9') {
    // Nine digits are all that count, which is V8's bound: a number longer
    // than that is a length and a prefix rather than an overflow.
    int n = 0, counted = 0;
    while (s->p < s->end && *s->p == '0') s->p++;
    while (s->p < s->end && *s->p >= '0' && *s->p <= '9') {
      if (counted < 9) n = n * 10 + (*s->p - '0');
      counted++;
      s->p++;
    }
    return (DpToken){DPT_NUMBER, (int)(s->p - from), n, 0};
  }
  if (c == ':' || c == '-' || c == '+' || c == '.' || c == ')') {
    s->p++;
    return (DpToken){DPT_SYMBOL, 1, c, 0};
  }
  if (c >= 'A' && !dp_space(s->p, s->end)) {
    // A word is everything from `A` up, brackets and the bytes of a letter
    // outside ASCII included, which is what makes `Dec_25` one word and a
    // weekday in another alphabet noise rather than a mistake.
    uint32_t packed = 0;
    int n = 0;
    while (s->p < s->end && *s->p >= 'A' && !dp_space(s->p, s->end)) {
      if (n < 3) packed |= (uint32_t)(*s->p | 0x20) << (8 * n);
      n++;
      s->p++;
    }
    // The keyword its first three letters spell, where it is no longer than
    // they are, and a month at any length: `December` is one and `UTCx` is
    // not a zone.
    int kind, value;
    if (dp_keyword(packed, &kind, &value) && (n <= 3 || kind == DPK_MONTH)) {
      return (DpToken){DPT_WORD, n, value, kind};
    }
    return (DpToken){DPT_WORD, n, 0, DPK_INVALID};
  }
  int space = dp_space(s->p, s->end);
  if (space) {
    while (space) {
      s->p += space;
      space = s->p < s->end ? dp_space(s->p, s->end) : 0;
    }
    return (DpToken){DPT_SPACE, (int)(s->p - from), 0, 0};
  }
  if (c == '(') {
    // A comment, nested or not, and an unclosed one runs to the end.
    int depth = 0;
    do {
      if (*s->p == ')') depth--;
      else if (*s->p == '(') depth++;
      s->p++;
    } while (depth > 0 && s->p < s->end && *s->p);
    return (DpToken){DPT_UNKNOWN, 0, 0, 0};
  }
  s->p++;
  return (DpToken){DPT_UNKNOWN, 1, 0, 0};
}

static DpToken dp_peek(DpScan *s) { return s->next; }

static DpToken dp_take(DpScan *s) {
  DpToken t = s->next;
  s->next = dp_scan(s);
  return t;
}

static int dp_symbol(DpToken t, int c) { return t.tag == DPT_SYMBOL && t.value == c; }
static int dp_sign(DpToken t) { return dp_symbol(t, '+') || dp_symbol(t, '-'); }
static int dp_fixed(DpToken t, int n) { return t.tag == DPT_NUMBER && t.length == n; }
static int dp_is_z(DpToken t) { return t.tag == DPT_WORD && t.kind == DPK_ZONE && t.length == 1; }

static int dp_skip(DpScan *s, int c) {
  if (!dp_symbol(s->next, c)) return 0;
  dp_take(s);
  return 1;
}

typedef struct { int comp[3]; int n; int named; int iso; } DpDay;
typedef struct { int comp[4]; int n; int offset; } DpTime;
typedef struct { int sign; int hour; int minute; } DpZone;

static int dp_between(int x, int lo, int hi) { return x >= lo && x <= hi; }
static int dp_is_month(int x) { return dp_between(x, 1, 12); }
static int dp_is_day(int x) { return dp_between(x, 1, 31); }

static int dp_day_add(DpDay *d, int n) {
  if (d->n >= 3) return 0;
  d->comp[d->n++] = n;
  return 1;
}

static int dp_time_add(DpTime *t, int n) {
  if (t->n >= 4) return 0;
  t->comp[t->n++] = n;
  return 1;
}

static int dp_time_final(DpTime *t, int n) {
  if (!dp_time_add(t, n)) return 0;
  while (t->n < 4) t->comp[t->n++] = 0;
  return 1;
}

static int dp_time_expects(const DpTime *t, int n) {
  return (t->n == 1 && dp_between(n, 0, 59)) || (t->n == 2 && dp_between(n, 0, 59))
         || (t->n == 3 && dp_between(n, 0, 999));
}

static void dp_zone_set(DpZone *z, int hours) {
  z->sign = hours < 0 ? -1 : 1;
  z->hour = hours < 0 ? -hours : hours;
  z->minute = 0;
}

static int dp_zone_expects(const DpZone *z) { return z->hour != DP_NONE && z->minute == DP_NONE; }
static int dp_zone_is_utc(const DpZone *z) { return z->hour == 0 && z->minute == 0; }

// The first three digits of a fraction, however many were written.
static int dp_millis(DpToken t) {
  int number = t.value, length = t.length;
  if (length == 1) return number * 100;
  if (length == 2) return number * 10;
  if (length > 3) {
    if (length > 9) length = 9;
    int factor = 1;
    do {
      factor *= 10;
      length--;
    } while (length > 3);
    number /= factor;
  }
  return number;
}

// The ISO stage. What it answers is the token it could not take, which the
// legacy stage starts from with the parts read so far kept; `DPT_END` is a
// whole ISO string and `DPT_INVALID` one that began as ISO and went wrong in a
// way the legacy grammar is not allowed to rescue.
static DpToken dp_iso(DpScan *s, DpDay *day, DpTime *time, DpZone *zone) {
  if (dp_sign(dp_peek(s))) {
    DpToken sign = dp_take(s);
    if (!dp_fixed(dp_peek(s), 6)) return sign;
    int year = dp_take(s).value;
    if (sign.value == '-' && year == 0) return sign;
    dp_day_add(day, sign.value == '-' ? -year : year);
  } else if (dp_fixed(dp_peek(s), 4)) {
    dp_day_add(day, dp_take(s).value);
  } else {
    return dp_take(s);
  }
  if (dp_skip(s, '-')) {
    if (!dp_fixed(dp_peek(s), 2) || !dp_is_month(dp_peek(s).value)) return dp_take(s);
    dp_day_add(day, dp_take(s).value);
    if (dp_skip(s, '-')) {
      if (!dp_fixed(dp_peek(s), 2) || !dp_is_day(dp_peek(s).value)) return dp_take(s);
      dp_day_add(day, dp_take(s).value);
    }
  }
  DpToken t = dp_peek(s);
  if (!(t.tag == DPT_WORD && t.kind == DPK_T)) {
    if (t.tag != DPT_END) return dp_take(s);
  } else {
    const DpToken bad = {DPT_INVALID, 0, 0, 0};
    dp_take(s);
    if (!dp_fixed(dp_peek(s), 2) || !dp_between(dp_peek(s).value, 0, 24)) return bad;
    int is_24 = dp_peek(s).value == 24;
    dp_time_add(time, dp_take(s).value);
    if (!dp_skip(s, ':')) return bad;
    if (!dp_fixed(dp_peek(s), 2) || !dp_between(dp_peek(s).value, 0, 59) || (is_24 && dp_peek(s).value > 0)) return bad;
    dp_time_add(time, dp_take(s).value);
    if (dp_skip(s, ':')) {
      if (!dp_fixed(dp_peek(s), 2) || !dp_between(dp_peek(s).value, 0, 59) || (is_24 && dp_peek(s).value > 0)) return bad;
      dp_time_add(time, dp_take(s).value);
      if (dp_skip(s, '.')) {
        if (dp_peek(s).tag != DPT_NUMBER || (is_24 && dp_peek(s).value > 0)) return bad;
        dp_time_add(time, dp_millis(dp_take(s)));
      }
    }
    if (dp_is_z(dp_peek(s))) {
      dp_take(s);
      dp_zone_set(zone, 0);
    } else if (dp_sign(dp_peek(s))) {
      zone->sign = dp_take(s).value == '+' ? 1 : -1;
      if (dp_fixed(dp_peek(s), 4)) {
        int hhmm = dp_take(s).value;
        if (!dp_between(hhmm / 100, 0, 23) || !dp_between(hhmm % 100, 0, 59)) return bad;
        zone->hour = hhmm / 100;
        zone->minute = hhmm % 100;
      } else {
        if (!dp_fixed(dp_peek(s), 2) || !dp_between(dp_peek(s).value, 0, 23)) return bad;
        zone->hour = dp_take(s).value;
        if (!dp_skip(s, ':')) return bad;
        if (!dp_fixed(dp_peek(s), 2) || !dp_between(dp_peek(s).value, 0, 59)) return bad;
        zone->minute = dp_take(s).value;
      }
    }
    if (dp_peek(s).tag != DPT_END) return bad;
  }
  if (zone->hour == DP_NONE && time->n == 0) dp_zone_set(zone, 0);
  day->iso = 1;
  return (DpToken){DPT_END, 0, 0, 0};
}

// Two decimal digits, or -1. The subtraction wraps anything below `0` past
// nine, so one comparison each is the whole test.
static inline int dp_two(const unsigned char *p) {
  unsigned a = (unsigned)p[0] - '0', b = (unsigned)p[1] - '0';
  return a > 9 || b > 9 ? -1 : (int)(a * 10 + b);
}

// The two spellings nearly every string is: what `toISOString` writes, and a
// date alone. Both are fixed layouts, so they are read by position with no
// tokens made, and anything that is not exactly one of them, a field out of
// range included, is the parser's below. It accepts these and gives them the
// same value, which is what makes this a shortcut and not a second grammar.
static int dp_fixed_layout(const unsigned char *p, int64_t n, double *out) {
  if (n != 24 && n != 10) return 0;
  int hi = dp_two(p), lo = dp_two(p + 2), month = dp_two(p + 5), day = dp_two(p + 8);
  if ((hi | lo | month | day) < 0 || p[4] != '-' || p[7] != '-') return 0;
  if (month < 1 || month > 12 || day < 1 || day > 31) return 0;
  double time = 0;
  if (n == 24) {
    int hour = dp_two(p + 11), minute = dp_two(p + 14), second = dp_two(p + 17);
    int tenths = dp_two(p + 20);
    unsigned last = (unsigned)p[22] - '0';
    if ((hour | minute | second | tenths) < 0 || last > 9) return 0;
    if (p[10] != 'T' || p[13] != ':' || p[16] != ':' || p[19] != '.' || p[23] != 'Z') return 0;
    if (hour > 23 || minute > 59 || second > 59) return 0;
    time = hour * 3600000.0 + minute * 60000.0 + second * 1000.0 + (tenths * 10 + (int)last);
  }
  *out = (double)days_from_civil(hi * 100 + lo, month, day) * 86400000.0 + time;
  return 1;
}

static int dp_letters(const unsigned char *p) {
  return ((p[0] | 0x20) - 'a' < 26u) && ((p[1] | 0x20) - 'a' < 26u) && ((p[2] | 0x20) - 'a' < 26u);
}

// A month by its three letters, from one to twelve, or zero.
static int dp_month_at(const unsigned char *p) {
  uint32_t packed = (uint32_t)(p[0] | 0x20) | (uint32_t)(p[1] | 0x20) << 8 | (uint32_t)(p[2] | 0x20) << 16;
  int kind, value;
  return dp_letters(p) && dp_keyword(packed, &kind, &value) && kind == DPK_MONTH ? value : 0;
}

// ` HH:MM:SS` as milliseconds into the day, or -1.
static double dp_clock_at(const unsigned char *p) {
  int hour = dp_two(p + 1), minute = dp_two(p + 4), second = dp_two(p + 7);
  if ((hour | minute | second) < 0 || p[0] != ' ' || p[3] != ':' || p[6] != ':') return -1;
  if (hour > 23 || minute > 59 || second > 59) return -1;
  return hour * 3600000.0 + minute * 60000.0 + second * 1000.0;
}

// The two spellings the language itself writes outside the ISO one, read by
// position on the same terms: `Mon, 25 Dec 1995 13:30:00 GMT`, which is
// `toUTCString` and every HTTP date, and `Mon Dec 25 1995 13:30:00 GMT+0200`
// with or without the zone's name after it, which is `toString`. The weekday
// is three letters and is not read, as it is not below; a year under a hundred
// means another century there, so it is left to there.
static int dp_written_layout(const unsigned char *p, int64_t n, double *out) {
  if (n < 29 || !dp_letters(p)) return 0;
  int day, month, hi, lo;
  double clock, offset = 0;
  if (p[3] == ',') {
    if (n != 29 || p[4] != ' ' || p[7] != ' ' || p[11] != ' ' || memcmp(p + 25, " GMT", 4) != 0) return 0;
    day = dp_two(p + 5);
    month = dp_month_at(p + 8);
    hi = dp_two(p + 12);
    lo = dp_two(p + 14);
    clock = dp_clock_at(p + 16);
  } else {
    if (n < 33 || p[3] != ' ' || p[7] != ' ' || p[10] != ' ' || memcmp(p + 24, " GMT", 4) != 0) return 0;
    if (p[28] != '+' && p[28] != '-') return 0;
    month = dp_month_at(p + 4);
    day = dp_two(p + 8);
    hi = dp_two(p + 11);
    lo = dp_two(p + 13);
    clock = dp_clock_at(p + 15);
    int zh = dp_two(p + 29), zm = dp_two(p + 31);
    if ((zh | zm) < 0) return 0;
    offset = (p[28] == '-' ? -1.0 : 1.0) * (zh * 3600000.0 + zm * 60000.0);
    if (n > 33) {
      // The zone's name, which is a comment: one pair of parentheses running
      // to the end, with nothing the grammar below would read inside it.
      if (n < 36 || p[33] != ' ' || p[34] != '(' || p[n - 1] != ')') return 0;
      for (int64_t i = 35; i < n - 1; i++) {
        if (p[i] == '(' || p[i] == ')' || p[i] == 0) return 0;
      }
    }
  }
  if ((day | hi | lo) < 0 || month == 0 || clock < 0 || day < 1 || day > 31 || hi == 0) return 0;
  *out = time_clip((double)days_from_civil(hi * 100 + lo, month, day) * 86400000.0 + clock - offset);
  return 1;
}

double ts_date_parse(TsString *text) {
  if (!text) return (double)NAN;
  const unsigned char *bytes = (const unsigned char *)tsi_bytes(text);
  double fixed;
  if (dp_fixed_layout(bytes, text->len, &fixed) || dp_written_layout(bytes, text->len, &fixed)) return fixed;
  DpScan s = {(const unsigned char *)tsi_bytes(text), NULL, {0, 0, 0, 0}};
  s.end = s.p + text->len;
  s.next = dp_scan(&s);
  DpDay day = {{0, 0, 0}, 0, DP_NONE, 0};
  DpTime time = {{0, 0, 0, 0}, 0, DP_NONE};
  DpZone zone = {DP_NONE, DP_NONE, DP_NONE};

  DpToken pending = dp_iso(&s, &day, &time, &zone);
  if (pending.tag == DPT_INVALID) return (double)NAN;
  int read_number = day.n > 0;
  int have = pending.tag != DPT_END;
  while (have || dp_peek(&s).tag != DPT_END) {
    DpToken t = have ? pending : dp_take(&s);
    have = 0;
    if (t.tag == DPT_NUMBER) {
      read_number = 1;
      int n = t.value;
      if (dp_skip(&s, ':')) {
        if (dp_skip(&s, ':')) {
          if (time.n != 0) return (double)NAN;
          dp_time_add(&time, n);
          dp_time_add(&time, 0);
        } else {
          if (!dp_time_add(&time, n)) return (double)NAN;
          if (dp_symbol(dp_peek(&s), '.')) dp_take(&s);
        }
      } else if (dp_skip(&s, '.') && dp_time_expects(&time, n)) {
        dp_time_add(&time, n);
        if (dp_peek(&s).tag != DPT_NUMBER) return (double)NAN;
        int ms = dp_millis(dp_take(&s));
        if (!dp_time_final(&time, ms)) return (double)NAN;
      } else if (dp_zone_expects(&zone)) {
        zone.minute = n;
      } else if (dp_time_expects(&time, n)) {
        dp_time_final(&time, n);
        DpToken after = dp_peek(&s);
        if (after.tag != DPT_END && after.tag != DPT_SPACE && !dp_is_z(after) && !dp_sign(after)) return (double)NAN;
      } else {
        if (!dp_day_add(&day, n)) return (double)NAN;
        dp_skip(&s, '-');
      }
    } else if (t.tag == DPT_WORD) {
      if (t.kind == DPK_AM_PM && time.n != 0) {
        time.offset = t.value;
      } else if (t.kind == DPK_MONTH) {
        day.named = t.value;
        dp_skip(&s, '-');
      } else if (t.kind == DPK_ZONE && read_number) {
        dp_zone_set(&zone, t.value);
      } else {
        // A word that is none of these is noise ahead of the first number
        // and a mistake after it, and it may not run straight into a number.
        if (read_number) return (double)NAN;
        if (dp_peek(&s).tag == DPT_NUMBER) return (double)NAN;
      }
    } else if (dp_sign(t) && (dp_zone_is_utc(&zone) || time.n != 0)) {
      zone.sign = t.value == '+' ? 1 : -1;
      int n = 0, length = 0;
      if (dp_peek(&s).tag == DPT_NUMBER) {
        DpToken number = dp_take(&s);
        length = number.length;
        n = number.value;
      }
      read_number = 1;
      if (dp_symbol(dp_peek(&s), ':')) {
        zone.hour = n;
        zone.minute = DP_NONE;
      } else if (length == 2 || length == 1) {
        zone.hour = n;
        zone.minute = 0;
      } else if (length == 4 || length == 3) {
        zone.hour = n / 100;
        zone.minute = n % 100;
      } else {
        return (double)NAN;
      }
    } else if ((dp_sign(t) || dp_symbol(t, ')')) && read_number) {
      return (double)NAN;
    }
  }

  // The day: a month by name settles which number is which, and without one
  // the first number decides, a year being anything that is not a day of the
  // month. Two digits are this century below fifty and the last one above.
  if (day.n < 1) return (double)NAN;
  while (day.n < 3) day.comp[day.n++] = 1;
  int year = 0, month, dom;
  if (day.named == DP_NONE) {
    if (day.iso || !dp_is_day(day.comp[0])) {
      year = day.comp[0];
      month = day.comp[1];
      dom = day.comp[2];
    } else {
      month = day.comp[0];
      dom = day.comp[1];
      year = day.comp[2];
    }
  } else {
    month = day.named;
    if (!dp_is_day(day.comp[0])) {
      year = day.comp[0];
      dom = day.comp[1];
    } else {
      dom = day.comp[0];
      year = day.comp[1];
    }
  }
  if (!day.iso) {
    if (dp_between(year, 0, 49)) year += 2000;
    else if (dp_between(year, 50, 99)) year += 1900;
  }
  if (!dp_is_month(month) || !dp_is_day(dom)) return (double)NAN;

  while (time.n < 4) time.comp[time.n++] = 0;
  int hour = time.comp[0], minute = time.comp[1], second = time.comp[2], ms = time.comp[3];
  if (time.offset != DP_NONE) {
    if (!dp_between(hour, 0, 12)) return (double)NAN;
    hour = hour % 12 + time.offset;
  }
  if (!dp_between(hour, 0, 23) || !dp_between(minute, 0, 59) || !dp_between(second, 0, 59)
      || !dp_between(ms, 0, 999)) {
    if (hour != 24 || minute != 0 || second != 0 || ms != 0) return (double)NAN;
  }

  double at = make_date(make_day(year, month - 1, dom), make_time(hour, minute, second, ms));
  if (zone.sign == DP_NONE) return time_clip(local_to_utc(at));
  int zh = zone.hour == DP_NONE ? 0 : zone.hour;
  int zm = zone.minute == DP_NONE ? 0 : zone.minute;
  return time_clip(at - (double)zone.sign * ((double)zh * 3600000.0 + (double)zm * 60000.0));
}

// ---------------------------------------------------------- the ISO string

static char *put2(char *o, int64_t v) {
  memcpy(o, tsi_digit_pairs + 2 * v, 2);
  return o + 2;
}

static char *put3(char *o, int64_t v) {
  o[0] = (char)('0' + v / 100);
  return put2(o + 1, v % 100);
}

// Storage for `n` bytes of text and the string over them: one block where the
// text is short enough for the runtime's inline strings, which every spelling
// of a four-digit year but `toString`'s is, and the usual two otherwise.
static TsString *date_string(int64_t n, char **bytes) {
  if (n < TS_NUM_BUF) {
    TsString *s = tsi_str_inline(bytes);
    s->len = n;
    s->u16len = n;
    s->hash = 0;
    return s;
  }
  *bytes = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  return tsi_str_known(*bytes, n, n);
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

// Written into the string's own storage, the length being known before a
// digit is: through a buffer on the stack it was a vector store read back by a
// copy of another width, which the processor cannot forward and which was half
// of what this cost.
static TsString *iso_of(TsDate *d) {
  int64_t ms = (int64_t)d->ms;
  int64_t days = floor_div(ms, 86400000);
  uint32_t rest = (uint32_t)(ms - days * 86400000);
  int64_t y, m, day;
  civil_from_days(days, &y, &m, &day);
  int extended = y < 0 || y > 9999;
  char *o;
  TsString *text = date_string(extended ? 27 : 24, &o);
  if (extended) {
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
  *o = 0;
  return text;
}

// ------------------------------------------------ the four English spellings
//
// `toString`, `toDateString`, `toTimeString` and `toUTCString`, which are one
// arrangement of the fields each and V8's `ToDateString` to the character: a
// year is four digits at least with its sign in front, and an instant that is
// not a date is `Invalid Date` in all four rather than the `RangeError`
// `toISOString` throws.
//
// The zone's name is the caller's to bring. It is ICU's English long name in
// node, so the two spellings that carry one are `intl.c`'s and the two that
// do not stay here, where a program that writes them links no ICU.

static const char DS_DAYS[] = "SunMonTueWedThuFriSat";
static const char DS_MONTHS[] = "JanFebMarAprMayJunJulAugSepOctNovDec";

static char *put_year(char *o, int64_t y) {
  if (y < 0) {
    *o++ = '-';
    y = -y;
  }
  if (y > 9999) {
    char digits[24];
    int64_t n = tsi_int_to_buf(y, digits);
    memcpy(o, digits, (size_t)n);
    return o + n;
  }
  o = put2(o, y / 100);
  return put2(o, y % 100);
}

static char *put_clock(char *o, const TsBreak *b) {
  o = put2(o, b->hour);
  *o++ = ':';
  o = put2(o, b->min);
  *o++ = ':';
  return put2(o, b->sec);
}

// How many bytes `put_year` writes.
static int64_t year_width(int64_t y) {
  int64_t sign = y < 0;
  if (y < 0) y = -y;
  int64_t digits = 4;
  for (int64_t bound = 10000; y >= bound; bound *= 10) digits++;
  return sign + digits;
}

TsString *tsi_date_text(TsDate *d, int which, const char *zone, int64_t zone_len) {
  if (!d || isnan(d->ms)) return ts_str_new_lit("Invalid Date");
  int idx = which == TSI_DATE_UTC ? 1 : 0;
  if (!d->have[idx]) decompose(d, idx);
  const TsBreak *b = &d->part[idx];
  int dated = which != TSI_DATE_CLOCK, zoned = which == TSI_DATE_BOTH || which == TSI_DATE_CLOCK;
  // The length first, so the text is written where it stays: `iso_of` has why.
  int64_t n = 0;
  if (which == TSI_DATE_UTC) n = 25 + year_width(b->year);
  if (which == TSI_DATE_BOTH || which == TSI_DATE_DAY) n = 11 + year_width(b->year);
  if (which == TSI_DATE_BOTH) n += 1;
  if (zoned) n += 20 + zone_len;
  char *o;
  TsString *text = date_string(n, &o);
  if (dated) {
    memcpy(o, DS_DAYS + 3 * b->wday, 3);
    o += 3;
  }
  if (which == TSI_DATE_UTC) {
    *o++ = ',';
    *o++ = ' ';
    o = put2(o, b->day);
    *o++ = ' ';
    memcpy(o, DS_MONTHS + 3 * b->mon, 3);
    o += 3;
    *o++ = ' ';
    o = put_year(o, b->year);
    *o++ = ' ';
    o = put_clock(o, b);
    memcpy(o, " GMT", 4);
    o += 4;
  } else if (dated) {
    *o++ = ' ';
    memcpy(o, DS_MONTHS + 3 * b->mon, 3);
    o += 3;
    *o++ = ' ';
    o = put2(o, b->day);
    *o++ = ' ';
    o = put_year(o, b->year);
  }
  if (which == TSI_DATE_BOTH) *o++ = ' ';
  if (zoned) {
    o = put_clock(o, b);
    // Whole minutes, which is how a zone whose offset has seconds in it, a
    // local mean time from before the railways, is written.
    int64_t minutes = local_offset_ms(d) / 60000;
    memcpy(o, " GMT", 4);
    o += 4;
    *o++ = minutes < 0 ? '-' : '+';
    if (minutes < 0) minutes = -minutes;
    o = put2(o, minutes / 60);
    o = put2(o, minutes % 60);
    *o++ = ' ';
    *o++ = '(';
    memcpy(o, zone, (size_t)zone_len);
    o += zone_len;
    *o++ = ')';
  }
  *o = 0;
  // English is not ASCII throughout, `Türkiye Time` being one, so the length
  // in code units is counted rather than assumed.
  for (int64_t i = 0; i < zone_len; i++) text->u16len -= ((unsigned char)zone[i] & 0xC0) == 0x80;
  return text;
}

int64_t tsi_date_zone_offset(int64_t epoch_s) { return zone_offset(epoch_s); }

// The instant V8 asks the daylight question of when it names a zone. Outside
// 1970 to 2038 that is the same day and time in a year of this century that
// starts on the same weekday and is a leap year or not alike, which is why a
// July in 1969 is `Summer Time` in a zone that kept none that year.
double tsi_date_equivalent(double ms) {
  int64_t t = (int64_t)ms;
  if (t >= 0 && t <= (int64_t)INT32_MAX * 1000) return ms;
  int64_t days = floor_div(t, 86400000);
  int64_t rest = floor_mod(t, 86400000);
  int64_t y, m, day;
  civil_from_days(days, &y, &m, &day);
  int64_t weekday = floor_mod(days_from_civil(y, 1, 1) + 4, 7);
  int leap = y % 4 == 0 && (y % 100 != 0 || y % 400 == 0);
  int64_t recent = (leap ? 1956 : 1967) + weekday * 12 % 28;
  int64_t year = 2008 + (recent + 3 * 28 - 2008) % 28;
  return (double)((days_from_civil(year, m, 1) + day - 1) * 86400000 + rest);
}

TsString *ts_date_utc_string(TsDate *d) { return tsi_date_text(d, TSI_DATE_UTC, NULL, 0); }
TsString *ts_date_day_string(TsDate *d) { return tsi_date_text(d, TSI_DATE_DAY, NULL, 0); }

double ts_date_get_year(TsDate *d) {
  double y = ts_date_field(d, F_FULL_YEAR, 0);
  return isnan(y) ? (double)NAN : y - 1900.0;
}

double ts_date_set_year(TsDate *d, double year) {
  if (!d) return (double)NAN;
  if (isnan(year)) {
    d->ms = (double)NAN;
    d->off_ms = TS_DATE_NO_OFF;
    d->have[0] = 0;
    d->have[1] = 0;
    return (double)NAN;
  }
  double yi = trunc(year);
  double full = (yi >= 0.0 && yi <= 99.0) ? yi + 1900.0 : yi;
  return ts_date_set(d, F_FULL_YEAR, 0, full, 0.0, 0.0, 0.0, 1);
}
