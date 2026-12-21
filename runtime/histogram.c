// What `perf_hooks.monitorEventLoopDelay` answers, which node calls an
// `IntervalHistogram`: a timer on the loop, and the gap between each of its
// ticks and the one before, in nanoseconds, counted into a histogram.
//
// The gap and not the lateness. A loop that is never held up reports its
// `resolution` and a little over, and what a program reads as delay is how far
// past that the numbers go.
//
// The counts are HdrHistogram's buckets, because every number node answers is
// read back through them and so is rounded by them: `max` is the top of the
// bucket the longest gap fell in and `min` the bottom of the shortest one's,
// `mean` and `stddev` are over bucket midpoints, and the fiftieth percentile of
// nothing at all is 511, the top of the first bucket. Keeping the samples
// themselves would answer every one of those differently. What is here is the
// part of HdrHistogram_c node reaches (`deps/histogram`, public domain), and
// the arithmetic is kept as it is written there, the two logarithms and the
// order of the divisions included, since a bucket boundary is what they decide.

#include "rt.h"
#include "async.h"
#include "bigint.h"
#include "collections.h"
#include "fs.h"
#include "text.h"

#include <math.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

int64_t ts_hrtime_ns(void);

typedef struct TsHistogram {
  int32_t rc;
  int32_t kind;
  // The layout, which three numbers decide: the smallest value told apart
  // from zero, the largest counted, and how many significant figures a value
  // keeps. A bucket holds `sub_bucket_count` equal ranges and each bucket's
  // ranges are twice as wide as the one before's.
  int32_t unit_magnitude;
  int32_t sub_bucket_half_count_magnitude;
  int32_t sub_bucket_half_count;
  int32_t sub_bucket_count;
  int32_t counts_len;
  int64_t sub_bucket_mask;
  int64_t highest;
  int64_t *counts;
  int64_t total;
  int64_t min_value;
  int64_t max_value;
  // The values that fell outside the layout and were counted nowhere else.
  int64_t exceeds;
  // The last tick, or zero where there has been none since this was made or
  // reset. It outlives a `disable`, which is node's: the first tick after an
  // `enable` records the whole time the histogram spent switched off.
  int64_t prev;
  // The period in milliseconds.
  double interval;
  int32_t enabled;
  // Borrowed. The timer clears this as it goes, whichever of the two went
  // first: a loop that retires frees its timers under whoever held them.
  void *timer;
} TsHistogram;

// ---------------------------------------------------------------- buckets

static int32_t bucket_of(const TsHistogram *h, int64_t value) {
  int32_t ceiling = 64 - __builtin_clzll((uint64_t)(value | h->sub_bucket_mask));
  return ceiling - h->unit_magnitude - (h->sub_bucket_half_count_magnitude + 1);
}

static int32_t sub_bucket_of(const TsHistogram *h, int64_t value, int32_t bucket) {
  return (int32_t)(value >> (bucket + h->unit_magnitude));
}

static int32_t index_of(const TsHistogram *h, int64_t value) {
  int32_t bucket = bucket_of(h, value);
  int32_t sub = sub_bucket_of(h, value, bucket);
  return ((bucket + 1) << h->sub_bucket_half_count_magnitude) + (sub - h->sub_bucket_half_count);
}

static int64_t value_at(const TsHistogram *h, int32_t index) {
  int32_t bucket = (index >> h->sub_bucket_half_count_magnitude) - 1;
  int32_t sub = (index & (h->sub_bucket_half_count - 1)) + h->sub_bucket_half_count;
  if (bucket < 0) {
    sub -= h->sub_bucket_half_count;
    bucket = 0;
  }
  return (int64_t)sub << (bucket + h->unit_magnitude);
}

// The values one count stands for: where they start, how many there are, and
// the last and the middle one of them.
static int64_t lowest_of(const TsHistogram *h, int64_t value) {
  int32_t bucket = bucket_of(h, value);
  return (int64_t)sub_bucket_of(h, value, bucket) << (bucket + h->unit_magnitude);
}

static int64_t range_of(const TsHistogram *h, int64_t value) {
  int32_t bucket = bucket_of(h, value);
  int32_t sub = sub_bucket_of(h, value, bucket);
  int32_t adjusted = sub >= h->sub_bucket_count ? bucket + 1 : bucket;
  return INT64_C(1) << (h->unit_magnitude + adjusted);
}

static int64_t highest_of(const TsHistogram *h, int64_t value) {
  return lowest_of(h, value) + (range_of(h, value) - 1);
}

static int64_t median_of(const TsHistogram *h, int64_t value) {
  return lowest_of(h, value) + (range_of(h, value) >> 1);
}

static int hist_record(TsHistogram *h, int64_t value) {
  if (value < 0 || h->highest < value) return 0;
  int32_t at = index_of(h, value);
  if ((uint32_t)at >= (uint32_t)h->counts_len) return 0;
  h->counts[at]++;
  h->total++;
  if (value > h->max_value) h->max_value = value;
  if (value != 0 && value < h->min_value) h->min_value = value;
  return 1;
}

static void hist_clear(TsHistogram *h) {
  h->total = 0;
  h->min_value = INT64_MAX;
  h->max_value = 0;
  memset(h->counts, 0, (size_t)h->counts_len * sizeof(int64_t));
  h->exceeds = 0;
  h->prev = 0;
}

static int64_t hist_min(const TsHistogram *h) {
  if (h->counts[0] > 0) return 0;
  return h->min_value == INT64_MAX ? INT64_MAX : lowest_of(h, h->min_value);
}

static int64_t hist_max(const TsHistogram *h) {
  return h->max_value == 0 ? 0 : highest_of(h, h->max_value);
}

// Nothing recorded divides zero by zero, and the NaN that leaves is node's
// answer for an empty histogram's mean and its deviation both.
static double hist_mean(const TsHistogram *h) {
  int64_t sum = 0;
  int64_t seen = 0;
  for (int32_t i = 0; i < h->counts_len && seen < h->total; i++) {
    int64_t n = h->counts[i];
    if (!n) continue;
    seen += n;
    sum += n * median_of(h, value_at(h, i));
  }
  return (double)sum / (double)h->total;
}

static double hist_stddev(const TsHistogram *h) {
  double mean = hist_mean(h);
  double spread = 0.0;
  for (int32_t i = 0; i < h->counts_len; i++) {
    int64_t n = h->counts[i];
    if (!n) continue;
    double dev = (double)median_of(h, value_at(h, i)) - mean;
    spread += (dev * dev) * (double)n;
  }
  return sqrt(spread / (double)h->total);
}

// The top of the bucket the percentile lands in. An empty histogram lands in
// none and answers the top of the first, which is why its every percentile is
// one below the smallest value the layout tells apart.
static int64_t hist_percentile(const TsHistogram *h, double percentile) {
  if (h->total == 0) return 0;
  double requested = percentile < 100.0 ? percentile : 100.0;
  int64_t want = (int64_t)(((requested / 100) * (double)h->total) + 0.5);
  if (want < 1) want = 1;
  int64_t value = 0;
  int64_t seen = 0;
  for (int32_t i = 0; i < h->counts_len; i++) {
    seen += h->counts[i];
    if (seen >= want) {
      value = value_at(h, i);
      break;
    }
  }
  return highest_of(h, value);
}

// A walk over the counts that stops at percentiles rather than at buckets:
// 0, 50, 75, 87.5 and on, each step half of what was left, and 100 to finish.
typedef struct {
  const TsHistogram *h;
  int32_t index;
  int64_t count;
  int64_t cumulative;
  int64_t value;
  double percentile;
  double next;
  int finished;
} Steps;

static int step_bucket(Steps *s) {
  if (s->cumulative >= s->h->total || s->index >= s->h->counts_len) return 0;
  s->index++;
  if (s->index >= s->h->counts_len) return 0;
  s->count = s->h->counts[s->index];
  s->cumulative += s->count;
  s->value = value_at(s->h, s->index);
  return 1;
}

static int step_percentile(Steps *s) {
  if (s->cumulative >= s->h->total) {
    if (s->finished) return 0;
    s->finished = 1;
    s->percentile = 100.0;
    return 1;
  }
  if (s->index == -1 && !step_bucket(s)) return 0;
  do {
    double current = (100.0 * (double)s->cumulative) / (double)s->h->total;
    if (s->count != 0 && s->next <= current) {
      s->percentile = s->next;
      int64_t halvings = (int64_t)(log(100 / (100.0 - s->next)) / log(2)) + 1;
      int64_t ticks = (int64_t)pow(2, (double)halvings);
      s->next += 100.0 / (double)ticks;
      return 1;
    }
  } while (step_bucket(s));
  return 1;
}

// -------------------------------------------------------------- the object

void ts_histogram_dup(void *p) {
  TsHistogram *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("dup of a Histogram whose count is already negative", h);
  if (h->kind != TS_OBJ_HISTOGRAM)
    rc_fail("dup of a Histogram with a corrupt kind, probably already freed", h);
#endif
  h->rc++;
}

void ts_histogram_drop(void *p) {
  TsHistogram *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("drop of a Histogram whose count is already negative", h);
  if (h->kind != TS_OBJ_HISTOGRAM)
    rc_fail("drop of a Histogram with a corrupt kind, probably already freed", h);
#endif
  if (--h->rc > 0) return;
  // An enabled histogram nothing holds stops sampling here. Node's goes on
  // until its collector finds it, and nothing can read what it counts.
  if (h->timer) tsi_repeat_cancel(h->timer);
  tsi_stat_release((size_t)h->counts_len * sizeof(int64_t));
  free(h->counts);
  ts_free(h, (int64_t)sizeof(TsHistogram));
}

TS_ELEM_OPS(ts_elem_histogram, void, ts_histogram_dup, ts_histogram_drop);

static int64_t ten_to(int32_t figures) {
  int64_t out = 1;
  while (figures-- > 0) out *= 10;
  return out;
}

static int32_t buckets_to_cover(int64_t value, int32_t sub_bucket_count, int32_t unit_magnitude) {
  int64_t untracked = (int64_t)sub_bucket_count << unit_magnitude;
  int32_t buckets = 1;
  while (untracked <= value) {
    if (untracked > INT64_MAX / 2) return buckets + 1;
    untracked <<= 1;
    buckets++;
  }
  return buckets;
}

static TsHistogram *hist_new(int64_t lowest, int64_t highest, int32_t figures) {
  TsHistogram *h = ts_alloc((int64_t)sizeof(TsHistogram));
  h->rc = 1;
  h->kind = TS_OBJ_HISTOGRAM;
  int32_t count_magnitude = (int32_t)ceil(log((double)(2 * ten_to(figures))) / log(2));
  h->sub_bucket_half_count_magnitude = (count_magnitude > 1 ? count_magnitude : 1) - 1;
  h->unit_magnitude = (int32_t)(log((double)lowest) / log(2));
  h->sub_bucket_count = (int32_t)1 << (h->sub_bucket_half_count_magnitude + 1);
  h->sub_bucket_half_count = h->sub_bucket_count / 2;
  h->sub_bucket_mask = ((int64_t)h->sub_bucket_count - 1) << h->unit_magnitude;
  h->highest = highest;
  int32_t buckets = buckets_to_cover(highest, h->sub_bucket_count, h->unit_magnitude);
  h->counts_len = (buckets + 1) * h->sub_bucket_half_count;
  // Zeroed by the allocator rather than here: the layout node uses is 46080
  // counts, and a histogram of loop delays only ever touches a handful.
  h->counts = xalloc((size_t)h->counts_len * sizeof(int64_t));
  h->min_value = INT64_MAX;
  return h;
}

// --------------------------------------------------------------- the timer

static void hist_timer_gone(void *ctx) { ((TsHistogram *)ctx)->timer = NULL; }

static void hist_tick(void *ctx) {
  TsHistogram *h = ctx;
  int64_t now = ts_hrtime_ns();
  if (h->prev > 0 && !hist_record(h, now - h->prev)) h->exceeds++;
  h->prev = now;
}

// `monitorEventLoopDelay(options)`. An absent `resolution` is node's ten
// milliseconds, and anything but a whole number from one up is the
// `RangeError` node's `validateInteger` raises, in its words.
//
// The layout is the one node gives this histogram and no other: a thousand
// nanoseconds is the least it tells from zero, three figures, no upper bound.
TsHistogram *ts_histogram_interval(double resolution) {
  uint64_t bits;
  memcpy(&bits, &resolution, sizeof bits);
  if (bits == TS_OPT_NUM_UNDEF) resolution = 10;
  if (!(isfinite(resolution) && resolution == trunc(resolution))) {
    tsi_throw_out_of_range("options.resolution", "an integer", resolution);
  }
  if (resolution < 1 || resolution > 9007199254740991.0) {
    tsi_throw_out_of_range("options.resolution", ">= 1 && <= 9007199254740991", resolution);
  }
  TsHistogram *h = hist_new(1000, INT64_MAX, 3);
  h->interval = resolution;
  return h;
}

// `enable()` and `disable()`, each answering whether it changed anything.
//
// The timer is never one the loop waits for: node takes its reference back as
// it starts one, so a program whose only work is sampling still ends.
int32_t ts_histogram_enable(TsHistogram *h) {
  if (h->enabled) return 0;
  h->enabled = 1;
  h->timer = tsi_repeat_new(h->interval, hist_tick, hist_timer_gone, h);
  tsi_repeat_ref(h->timer, 0);
  return 1;
}

int32_t ts_histogram_disable(TsHistogram *h) {
  if (!h->enabled) return 0;
  h->enabled = 0;
  if (h->timer) tsi_repeat_cancel(h->timer);
  return 1;
}

void ts_histogram_reset(TsHistogram *h) { hist_clear(h); }

// ------------------------------------------------------------ the readings

double ts_histogram_count(TsHistogram *h) { return (double)h->total; }
double ts_histogram_exceeds(TsHistogram *h) { return (double)h->exceeds; }
double ts_histogram_min(TsHistogram *h) { return (double)hist_min(h); }
double ts_histogram_max(TsHistogram *h) { return (double)hist_max(h); }
double ts_histogram_mean(TsHistogram *h) { return hist_mean(h); }
double ts_histogram_stddev(TsHistogram *h) { return hist_stddev(h); }

static void want_percentile(double percentile) {
  if (percentile > 0 && percentile <= 100) return;
  tsi_throw_out_of_range("percentile", "> 0 && <= 100", percentile);
}

double ts_histogram_percentile(TsHistogram *h, double percentile) {
  want_percentile(percentile);
  return (double)hist_percentile(h, percentile);
}

// The same readings whole, which is what the `BigInt` names are for: an empty
// histogram's `min` is the largest 64-bit integer and a double cannot hold it.
TsBigInt *ts_histogram_count_big(TsHistogram *h) { return ts_bigint_from_u64(h->total); }
TsBigInt *ts_histogram_exceeds_big(TsHistogram *h) { return ts_bigint_from_i64(h->exceeds); }
TsBigInt *ts_histogram_min_big(TsHistogram *h) { return ts_bigint_from_i64(hist_min(h)); }
TsBigInt *ts_histogram_max_big(TsHistogram *h) { return ts_bigint_from_i64(hist_max(h)); }

TsBigInt *ts_histogram_percentile_big(TsHistogram *h, double percentile) {
  want_percentile(percentile);
  return ts_bigint_from_i64(hist_percentile(h, percentile));
}

// `percentiles`, a new `Map` each time it is read. The value beside each
// percentile is the bottom of the bucket the walk had reached, where
// `percentile()` answers the top of it, and both are node's.
TsMap *ts_histogram_percentiles(TsHistogram *h) {
  TsMap *m = ts_map_new(0, NULL, NULL);
  Steps s = {.h = h, .index = -1};
  while (step_percentile(&s)) {
    double value = (double)s.value;
    uint64_t bits;
    memcpy(&bits, &value, sizeof bits);
    *ts_map_insert(m, s.percentile, NULL) = bits;
  }
  return m;
}

TsMap *ts_histogram_percentiles_big(TsHistogram *h) {
  TsMap *m = ts_map_new(0, NULL, &ts_elem_bigint);
  Steps s = {.h = h, .index = -1};
  while (step_percentile(&s)) {
    TsBigInt *bi = ts_bigint_from_i64(s.value);
    *ts_map_insert(m, s.percentile, NULL) = tsi_ptr_word(bi);
  }
  return m;
}

typedef struct {
  double count;
  double exceeds;
  double max;
  double mean;
  double min;
  TsMap *percentiles;
  double stddev;
} TsRecHistogramJson;

TsRecHistogramJson *ts_histogram_to_json(TsHistogram *h, const TsElemOps *ops) {
  (void)ops;
  TsRecHistogramJson *r = ts_alloc((int64_t)sizeof *r);
  r->count = (double)h->total;
  r->min = (double)hist_min(h);
  r->max = (double)hist_max(h);
  r->mean = ts_histogram_mean(h);
  r->exceeds = (double)h->exceeds;
  r->stddev = ts_histogram_stddev(h);
  TsMap *p = ts_map_new(1, NULL, NULL);
  Steps s = {.h = h, .index = -1};
  while (step_percentile(&s)) {
    char keybuf[32];
    snprintf(keybuf, sizeof keybuf, "%g", s.percentile);
    TsString *k = ts_str_new_lit(keybuf);
    double value = (double)s.value;
    uint64_t bits;
    memcpy(&bits, &value, sizeof bits);
    *ts_map_insert(p, 0, k) = bits;
    ts_str_drop(k);
  }
  r->percentiles = p;
  return r;
}
