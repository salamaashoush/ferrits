// `node:assert`: the message node writes for a failure, and the one comparison
// the compiler cannot emit at the call.
#ifndef TS_ASSERT_H
#define TS_ASSERT_H

#include "collections.h"
#include "rt.h"

// Which assertion failed, in the order `crates/ferrits/src/build/lower/assert.rs` numbers
// them. The two lists are one thing written twice.
enum {
  TS_ASSERT_EQUAL = 0,
  TS_ASSERT_NOT_EQUAL = 1,
  TS_ASSERT_STRICT_EQUAL = 2,
  TS_ASSERT_NOT_STRICT_EQUAL = 3,
  TS_ASSERT_DEEP_EQUAL = 4,
  TS_ASSERT_NOT_DEEP_EQUAL = 5,
  TS_ASSERT_DEEP_STRICT_EQUAL = 6,
  TS_ASSERT_NOT_DEEP_STRICT_EQUAL = 7,
  TS_ASSERT_PARTIAL_DEEP_STRICT_EQUAL = 8,
  TS_ASSERT_STRICT_EQUAL_OBJECT = 9
};

// What the compiler knows about the two values that this file cannot see in
// their renderings: whether each is something JavaScript calls an object, and
// whether each is a string. Node asks the first to decide whether the two go
// on one line and the second to take the quotes back off the length it
// measures, and a rendering says nothing about either.
enum {
  TS_ASSERT_ACTUAL_PRIMITIVE = 1,
  TS_ASSERT_EXPECTED_PRIMITIVE = 2,
  TS_ASSERT_ACTUAL_STRING = 4,
  TS_ASSERT_EXPECTED_STRING = 8
};

// What `throws` and `rejects` report, in the order the same file passes them.
enum {
  TS_ASSERT_MISSING_EXCEPTION = 0,
  TS_ASSERT_UNWANTED_EXCEPTION = 1,
  TS_ASSERT_MESSAGE_UNMATCHED = 2,
  TS_ASSERT_MISSING_REJECTION = 3,
  TS_ASSERT_UNWANTED_REJECTION = 4
};

[[noreturn]] void ts_assert_fail(TsString *message, TsString *fallback);
[[noreturn]] void ts_assert_fail_cmp(int32_t op, int32_t kinds, TsString *actual,
                                     TsString *expected, TsString *message);
[[noreturn]] void ts_assert_if_error(TsString *shown);
[[noreturn]] void ts_assert_fail_match(int32_t negated, TsString *input, TsString *pattern,
                                       TsString *message);
[[noreturn]] void ts_assert_throws(int32_t kind, TsString *text, TsString *message);

// The exception being handled, as the two forms node's two messages are made
// of: its `message`, which `doesNotThrow` prints, and `String(err)`, which is
// what a pattern given to `throws` is matched against. Both borrow; the
// handler calls `ts_discard_exc` after them, which is what gives back the
// reference `ts_throw` handed over.
TsString *ts_assert_exc_message(void);
TsString *ts_assert_exc_text(void);

// The `message` of an error the program still holds, for `ifError`, which
// prints that rather than the error's inspection.
TsString *ts_assert_error_text(void *e);

// `/source/flags` for a pattern built at run time, which is how it appears in
// the message where the call did not write one down.

// `Object.is`, which is what `strictEqual` compares two numbers with: `NaN` is
// equal to itself and `0` is not equal to `-0`. Both were measured against
// node rather than read off documentation that says `===`.

// Two views of one width, by length and then by bytes.
int32_t ts_assert_bytes_eq(TsArray *a, TsArray *b);

// Two values that describe themselves, which is the one pair the compiler
// cannot walk: two of an `unknown`'s six shapes are made of `unknown`, so the
// emitted switch would have no end. Same argument as `ts_json_unknown`.
int32_t ts_assert_deep_unknown(void *a, void *b, int32_t strict);

// The properties two layouts hold past the ones they declare, each side given
// as its record and the table of names its layout declares.
int32_t ts_assert_deep_rest(TsMap *actual, TsString *names, TsMap *expected, TsString *wanted,
                            int32_t mode);

#endif
