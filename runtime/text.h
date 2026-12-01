// What the rest of the runtime needs from strings.
#ifndef TS_TEXT_H
#define TS_TEXT_H

#include "rt.h"

TsString *tsi_str_alloc(char *data, int64_t len);
// The same, where the caller has already worked out the UTF-16 length; the
// scan `tsi_str_alloc` does is a pass whose answer is usually arithmetic.
TsString *tsi_str_known(char *data, int64_t len, int64_t u16len);
TsString *tsi_str_from_buf(char *buf, size_t cap, int64_t len, int64_t u16len);
// Every lone high surrogate in `d` followed by a lone low one written as the
// four-byte code point the two make, in place, for a builder whose pieces meet
// in more places than it is worth checking one by one. Answers the length,
// which a merge shortens by two bytes and leaves the UTF-16 length alone.
int64_t tsi_wtf8_canon(char *d, int64_t n);
// A string over a buffer that came from `malloc`, with the UTF-16 length
// already counted. Both halves matter to a file read: the buffer is what a
// pool thread filled, and the count is what it did while the bytes were still
// in cache.
TsString *tsi_str_own(char *data, int64_t len, int64_t u16len);
TsString *tsi_str_sub(TsString *s, int64_t from, int64_t to);
int64_t tsi_str_u16_at(TsString *s, int64_t byte);
int64_t ts_str_bytes(TsString *s);
TsString *ts_str_substr(TsString *s, double from, double count, int32_t has_count);
TsString *ts_str_at(TsString *s, double i);
TsString *ts_str_index(TsString *s, double i);
void tsi_ascii_init(void);
// The one-character strings, indexed by the byte. The emitter reads this table
// directly; see `ts_str_index`.
extern TsString tsi_ascii_strs[128];
TsString *ts_str_new_lit(const char *lit);
// `toUpperCase` and `toLowerCase`, for a caller inside the runtime. `glob.c`
// folds case where node does, and has to fold it the way a program's own
// strings are folded.
TsString *ts_str_upper(TsString *s);
TsString *ts_str_lower(TsString *s);
// A string as `inspect` writes one inside a container, quoted and escaped,
// which is how node's argument errors echo the value they refused. Owned by
// the caller. `inspect.c` has it, beside the walk that quotes the same way.
TsString *tsi_inspect_str(TsString *s);
// Declared here as well as in the table because `dns.c` cuts that echo where
// node does.
TsString *ts_str_slice(TsString *s, double a, double b, int32_t has_b);
TsString *ts_str_concat(TsString *a, TsString *b);
// The same, for the k pieces of a template literal or an `a + b + c` chain,
// which the compiler has in hand at once and folding pairwise turns into k-2
// strings nobody asked for.
TsString *ts_str_concat_n(TsString **parts, int64_t n);
// The same where the first piece is the target of the assignment, so the
// bytes can be appended to rather than copied past. The compiler is what
// establishes that; see the note in `text.c`.
TsString *ts_str_append_n(TsString **parts, int64_t n);
// A string with room past its length, for a caller with an upper bound rather
// than an answer. It fills `bytes`, then sets `len` and `u16len` itself.
TsString *tsi_str_grow(int64_t cap, char **bytes);
// A string and its bytes in one block, for text that fits `TS_NUM_BUF` with
// its terminator: a number, a short concatenation, a date. The caller fills
// `bytes`, then sets `len`, `u16len` and `hash`.
TsString *tsi_str_inline(char **bytes);
// The decimal of an integer, into a caller's buffer. 24 bytes is enough, and
// these are the only two ways to write one: a digit-at-a-time loop costs a
// division each where the table behind these does two digits for one multiply.
// `00` to `99`, two bytes each: what every formatter here that writes a number
// of known width reads, a date's fields included.
extern const char tsi_digit_pairs[201];

// Base64 of `n` bytes with padding, written and NUL-terminated into `out`,
// which holds at least `(n + 2) / 3 * 4 + 1`; answers the length written.
size_t tsi_base64_bytes(const unsigned char *in, size_t n, char *out);
int64_t tsi_int_to_buf(int64_t v, char *out);
int64_t tsi_uint_to_buf(uint64_t v, char *out);
// The shortest decimal that reads back as the same double, as
// `significand * 10^exponent`. Dragonbox, in `dtoa.cpp`; the caller has
// already dealt with the sign, with zero and with what is not a number.
void tsi_shortest_digits(double x, uint64_t *significand, int32_t *exponent);
// The digits of a decimal as the double nearest it: the significand, the
// power of ten it is multiplied by, and whether digits past the significand's
// sixty-four bits were dropped. Answers zero where a truncated significand
// leaves two possible doubles, which is when the caller has to fall back to
// something exact; every other input is answered correctly rounded.
//
// This is `tsi_shortest_digits`' inverse and is the reason nothing on a hot
// path calls `strtod`, which is slow and reads the decimal point out of the
// process's locale.
int tsi_dec_to_double(uint64_t sig, int64_t exp10, int truncated, double *out);
TsString *ts_num_to_str(double x);
double ts_str_to_num(TsString *s);
// The same, into a caller's buffer and without allocating. 32 bytes is enough
// for every double; `JSON.stringify` writes straight into the document it is
// building rather than through a string it would throw away.
int64_t tsi_num_to_buf(double x, char *out);
TsString *ts_int_to_str(int64_t v);
TsString *ts_bool_to_str(int32_t b);
TsString *ts_str_from_char_code(TsArray *a);
TsString *ts_str_from_code_point(TsArray *a);
int32_t ts_str_is_well_formed(TsString *s);
TsString *ts_str_to_well_formed(TsString *s);
const char *ts_str_flatten(TsString *s);
// Builds the UTF-16 index of a long string that is not ASCII before `publish`
// makes it persistent, after which nothing may write to it.
void tsi_str_index_ahead(TsString *s);

// The same, without the call where there is nothing to do.
//
// Every string but an unflattened concatenation already has its bytes, which
// is the test `ts_str_flatten` starts with and then returns. Making that test
// the caller's took a tenth off writing a document, where the writer asks it
// once per string and the answer is always yes.
static inline const char *tsi_bytes(TsString *s) {
  return s->data ? s->data : ts_str_flatten(s);
}
const char *tsi_cstr(TsString *s);
// The bytes of `s` as the UTF-8 that leaves the program, a lone surrogate in
// it written as U+FFFD, which is three bytes as the surrogate was, so the
// length is `s->len` still. What node writes wherever a string becomes bytes:
// a file, a socket, a buffer, the console. A string with none answers its own
// bytes, and one with any keeps the copy for as long as it lives.
const char *tsi_utf8(TsString *s);
void ts_str_dup(TsString *s);
void ts_str_drop(TsString *s);
// Hands a string to the threads: its count moves into the encoding's negative
// half and every dup and drop of it from then on is atomic. One way only, and
// sound for a string because a string here is immutable. `collections.c` has
// it, beside the array walk that shares one element at a time.
void ts_share_str(void *p);
void ts_str_require_implicit(int32_t symbol);
int32_t ts_str_eq(TsString *a, TsString *b);
TsString *ts_string_object(TsString *s);
int32_t ts_string_is_object(TsString *s);
int32_t ts_str_loose_eq(TsString *a, TsString *b);
TsString *ts_string_primitive(TsString *s);
void *ts_string_props(TsString *s);
void *ts_string_props_for(TsString *s, TsString *key);
void ts_string_props_attach(TsString *s, void *props, const TsElemOps *ops, void (*print)(void *));
void *tsi_string_props_printer(TsString *s, void (**print)(void *));
int32_t ts_str_cmp(TsString *a, TsString *b);
int64_t tsi_clamp_index(double v, int64_t len);
int64_t tsi_find_sub(const char *h, int64_t hn, const char *n, int64_t nn,
                     int64_t from);
uint32_t tsi_utf8_decode(const char *d, int adv);
int tsi_utf8_encode(uint32_t cp, char *out);

// Decoding a buffer of bytes as UTF-8, which is what reading a file with an
// encoding is. Neither touches a counted value, so a pool thread may call
// both: the first only reads, and the second allocates through the large
// buffer cache, which is the one allocator here that takes a lock.
//
// `tsi_utf8_measure` answers the UTF-16 length of valid UTF-8 and -1 for
// anything else. `tsi_utf8_repair` then rebuilds the bytes with one U+FFFD per
// maximal invalid subpart, which is what node produces, and answers the new
// buffer with its length and UTF-16 length. NULL means out of memory.
int64_t tsi_utf8_measure(const char *data, size_t n);

// One UTF-8 sequence, or as much of one as is there. Answers how many bytes it
// consumed, whether they were a well-formed code point, how many UTF-16 code
// units that is, and — where the caller asks — whether what stopped it was the
// end of the buffer rather than a byte that could not have followed. The
// maximal-subpart rules live here and nowhere else, so the decoder and the file
// reader cannot disagree about how many U+FFFD a broken run produces.
size_t tsi_utf8_step(const unsigned char *d, size_t n, int *ok, int *units,
                     int *incomplete);
char *tsi_utf8_repair(const char *data, size_t n, size_t *out_n, int64_t *u16);

#endif
