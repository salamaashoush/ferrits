// Reference counting for strings, checked at the C level.
//
// Every case allocates, releases, and asserts that the runtime's live-byte
// count came back to where it started. The compiler cannot emit dup and drop
// correctly if the operations themselves are wrong, so this runs first.
//
// The ownership discipline here is the one emitted code will follow: the
// caller releases the value it overwrote and every temporary it made.
#include <stdio.h>
#include <string.h>
#include <stdint.h>
typedef struct TsString TsString;
TsString *ts_str_new_lit(const char *);
TsString *ts_str_concat(TsString *, TsString *);
TsString *ts_str_slice(TsString *, double, double, int32_t);
void ts_str_drop(TsString *);
void ts_str_dup(TsString *);
const char *ts_str_flatten(TsString *);
uint64_t ts_stats_live(void);

static int failures;

static void expect(const char *what, uint64_t before) {
  long long delta = (long long)(ts_stats_live() - before);
  if (delta) {
    printf("FAIL  %-38s leaked %lld bytes\n", what, delta);
    failures++;
  } else {
    printf("ok    %s\n", what);
  }
}
int main(void) {
  uint64_t base = ts_stats_live();

  // 1. a flat string round-trips to zero
  TsString *a = ts_str_new_lit("hello world");
  ts_str_drop(a);
  expect("flat alloc + drop", base);

  // 2. a rope built by repeated concat, with the caller releasing the old
  //    accumulator and each temporary the way emitted code will.
  base = ts_stats_live();
  TsString *r = ts_str_new_lit("");
  for (int i = 0; i < 1000; i++) {
    TsString *x = ts_str_new_lit("xyz");
    TsString *nr = ts_str_concat(r, x);
    ts_str_drop(r);
    ts_str_drop(x);
    r = nr;
  }
  ts_str_drop(r);
  expect("1000 concats + drop", base);

  // 3. the same rope, flattened before it is dropped
  base = ts_stats_live();
  TsString *f = ts_str_new_lit("");
  for (int i = 0; i < 1000; i++) {
    TsString *x = ts_str_new_lit("abcd");
    TsString *nf = ts_str_concat(f, x);
    ts_str_drop(f);
    ts_str_drop(x);
    f = nf;
  }
  ts_str_flatten(f);
  ts_str_drop(f);
  expect("1000 concats + flatten + drop", base);

  // 5. a million views over one owner, the split() shape
  base = ts_stats_live();
  TsString *src = ts_str_new_lit("the quick brown fox jumps over the lazy dog");
  for (int i = 0; i < 100000; i++) {
    TsString *v = ts_str_slice(src, 4, 9, 1);
    ts_str_drop(v);
  }
  ts_str_drop(src);
  expect("100k views + drops", base);

  // 4. a view keeps its owner alive, and releases it
  base = ts_stats_live();
  TsString *big = ts_str_new_lit("the quick brown fox jumps over the lazy dog");
  TsString *v = ts_str_slice(big, 4, 9, 1);
  ts_str_drop(big);  // the view still holds it
  if (strncmp(ts_str_flatten(v), "quick", 5) != 0) {
    printf("FAIL  view read the wrong bytes after its owner was dropped\n");
    failures++;
  } else {
    printf("ok    view outlives its owner\n");
  }
  ts_str_drop(v);
  expect("view + owner both released", base);

  if (failures) printf("\n%d reference counting failure(s)\n", failures);
  return failures != 0;
}
