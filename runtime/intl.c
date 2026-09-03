// `Intl`, which is ECMA-402's own surface reached by the name every engine
// gives it: `new Intl.NumberFormat("de-DE").format(x)`.
//
// Two halves. `intl/data.h` is the locale table, 41 KB of constants generated
// by `runtime/intl/gen.mjs` **out of node**, through `formatToParts`: what this
// formats with is what node formats with by construction rather than by a
// second reading of CLDR. 862 locales share 81 records, so there is nothing to
// slice and no flag to choose a slice with, and a program that never writes
// `Intl` links none of it, this being a translation unit of its own.
//
// The other half is the formatting, and the part of it worth reading is the
// rounding. ECMA-402 has nine rounding modes and a double has one exact
// decimal expansion, so the expansion is what every mode decides from:
// `snprintf` with enough places writes it out in full, and rounding at a digit
// is then a question about the digits after it rather than about a double that
// cannot hold the answer either.
//
// **The options are read where they are written.** `new Intl.NumberFormat` is
// an arm in `src/build/new.rs`, so a style, a notation and eight digit counts
// arrive here as constants the caller folded. That is where node spends 3.3
// microseconds a construction and this spends a binary search.

#include "rt.h"

#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>

#include "collections.h"
#include "except.h"
#include "intl.h"
#include "intl/data.h"
#include "text.h"

// ------------------------------------------------------------- locale lookup

/// Where a tag sits in `TSI_LOCALE_TAG`, or -1.
static int tsi_locale_at(const char *tag, size_t len) {
  int low = 0;
  int high = TSI_LOCALE_COUNT - 1;
  while (low <= high) {
    int mid = low + (high - low) / 2;
    const char *at = TSI_LOCALE_TAG[mid];
    size_t n = strlen(at);
    size_t m = len < n ? len : n;
    int c = memcmp(tag, at, m);
    if (c == 0) c = len < n ? -1 : (len > n ? 1 : 0);
    if (c == 0) return mid;
    if (c < 0) high = mid - 1;
    else low = mid + 1;
  }
  return -1;
}

/// One past the last `-`, or 0 where there is none. `memrchr` is a GNU
/// extension and musl is a target here.
static size_t tsi_last_dash(const char *s, size_t n) {
  for (size_t i = n; i > 0; i--) {
    if (s[i - 1] == '-') return i;
  }
  return 0;
}

static const char *tsi_alias_of(const TsiAlias *table, int count, const char *from, size_t len) {
  for (int i = 0; i < count; i++) {
    if (strlen(table[i].from) == len && memcmp(table[i].from, from, len) == 0) {
      return table[i].to;
    }
  }
  return NULL;
}

/// A tag in the shape a lookup wants: lowercase language, titlecase script,
/// uppercase region, and the deprecated subtags replaced by the ones that
/// succeeded them.
///
/// `de-DD` is East Germany and canonicalises to `de-DE`, `iw` to `he`, `IN` to
/// `ID`. Without this the first finds plain `de` and the last two find nothing
/// at all, which is a different answer from node's for a tag a program is
/// entitled to write.
static int tsi_alpha(char c) {
  return (c >= 'a' && c <= 'z') || (c >= 'A' && c <= 'Z');
}

static int tsi_digit(char c) {
  return c >= '0' && c <= '9';
}

static int tsi_alnum(char c) {
  return tsi_alpha(c) || tsi_digit(c);
}

/// What a subtag is, given what has been read so far.
///
/// `TSI_LANGUAGE` for the first, then a script, a region and any number of
/// variants, and `TSI_EXTENSION` for everything from a one-character subtag
/// onwards. Answers -1 where the subtag fits nothing that may follow.
///
/// This is what refuses `en-GB-oed`: three letters is a language and not a
/// variant, so nothing of that shape may follow a region, and the standard
/// answers a `RangeError` rather than quietly reading it as `en-GB`.
enum {
  TSI_LANGUAGE = 0,
  TSI_SCRIPT = 1,
  TSI_REGION = 2,
  TSI_VARIANT = 3,
  TSI_EXTENSION = 4,
};

static int tsi_subtag_role(const char *s, size_t n, int where) {
  int alpha = 1;
  int digit = 1;
  for (size_t i = 0; i < n; i++) {
    if (!tsi_alpha(s[i])) alpha = 0;
    if (!tsi_digit(s[i])) digit = 0;
    if (!tsi_alnum(s[i])) return -1;
  }
  if (where >= TSI_EXTENSION) return n >= 1 && n <= 8 ? TSI_EXTENSION : -1;
  if (where == TSI_LANGUAGE) {
    return alpha && (n == 2 || n == 3 || (n >= 5 && n <= 8)) ? TSI_LANGUAGE : -1;
  }
  // A one-character subtag opens an extension, and everything after it is the
  // extension's own business: `-u-nu-latn` is a numbering system, and neither
  // `nu` nor `latn` is a script or a region.
  if (n == 1) return TSI_EXTENSION;
  if (where <= TSI_SCRIPT && alpha && n == 4) return TSI_SCRIPT;
  if (where <= TSI_REGION && ((alpha && n == 2) || (digit && n == 3))) return TSI_REGION;
  if (where <= TSI_VARIANT && ((n >= 5 && n <= 8) || (n == 4 && tsi_digit(s[0])))) {
    return TSI_VARIANT;
  }
  return -1;
}

/// Where the walk carries on from, once a subtag's role is known. A variant
/// may be followed by another and an extension by anything.
static int tsi_after(int role) {
  switch (role) {
    case TSI_LANGUAGE: return TSI_SCRIPT;
    case TSI_SCRIPT: return TSI_REGION;
    case TSI_REGION: return TSI_VARIANT;
    case TSI_VARIANT: return TSI_VARIANT;
    default: return TSI_EXTENSION;
  }
}

/// A tag in the shape a lookup wants: lowercase language, titlecase script,
/// uppercase region, and the deprecated subtags replaced by the ones that
/// succeeded them.
///
/// `de-DD` is East Germany and canonicalises to `de-DE`, `iw` to `he`, `IN` to
/// `ID`. Without this the first finds plain `de` and the last two find nothing
/// at all, which is a different answer from node's for a tag a program is
/// entitled to write.
///
/// Answers 0 for a tag that is not structurally a language tag at all, which
/// is a `RangeError` and not a fallback: `en-GB-oed` is grandfathered and
/// every engine refuses it.
static size_t tsi_canonical(const char *in, size_t len, char *out, size_t cap) {
  size_t written = 0;
  size_t from = 0;
  int where = 0;
  for (size_t at = 0; at <= len; at++) {
    if (at != len && in[at] != '-' && in[at] != '_') continue;
    size_t part = at - from;
    char piece[64];
    if (part == 0 || part >= sizeof piece) return 0;
    int role = tsi_subtag_role(in + from, part, where);
    if (role < 0) return 0;
    for (size_t i = 0; i < part; i++) {
      char c = in[from + i];
      if (role == TSI_SCRIPT) {
        // A script subtag is four letters and titlecase.
        piece[i] = (char)(i == 0
          ? (c >= 'a' && c <= 'z' ? c - 32 : c)
          : (c >= 'A' && c <= 'Z' ? c + 32 : c));
      } else if (role == TSI_REGION && part == 2) {
        // A region is uppercase; three digits is a region too and has no case.
        piece[i] = (char)(c >= 'a' && c <= 'z' ? c - 32 : c);
      } else {
        // Everything else, including every subtag of an extension, is
        // lowercase: `de-DE-U-NU-Latn` is `de-DE-u-nu-latn`.
        piece[i] = (char)(c >= 'A' && c <= 'Z' ? c + 32 : c);
      }
    }
    piece[part] = 0;
    const char *use = piece;
    if (role == TSI_LANGUAGE) {
      const char *a = tsi_alias_of(TSI_LANGUAGE_ALIAS, TSI_LANGUAGE_ALIAS_COUNT, piece, part);
      if (a) use = a;
    } else if (role == TSI_REGION) {
      const char *a = tsi_alias_of(TSI_REGION_ALIAS, TSI_REGION_ALIAS_COUNT, piece, part);
      if (a) use = a;
    }
    size_t n = strlen(use);
    if (written + n + 1 >= cap) return 0;
    if (written > 0) out[written++] = '-';
    memcpy(out + written, use, n);
    written += n;
    from = at + 1;
    where = tsi_after(role);
  }
  out[written] = 0;
  return written;
}

/// The tag a request resolves to, which is ECMA-402's `BestAvailableLocale`:
/// the longest prefix of the canonical form the data has, subtag by subtag.
///
/// Measured against node over 323,702 tags and it is node's answer for every
/// one of them. The `-u-` and `-x-` extensions are cut rather than read: what
/// a program writes one for is a numbering system or a calendar, neither of
/// which is built yet, and a locale with neither is the same locale.
static int tsi_resolve(const char *tag, size_t len) {
  char buf[128];
  size_t n = len;
  for (size_t i = 0; i + 2 < len; i++) {
    if (tag[i] == '-' && tag[i + 2] == '-' && (tag[i + 1] == 'u' || tag[i + 1] == 'x')) {
      n = i;
      break;
    }
  }
  size_t written = tsi_canonical(tag, n, buf, sizeof buf);
  if (written == 0) return -1;
  while (written > 0) {
    int at = tsi_locale_at(buf, written);
    if (at >= 0) return at;
    size_t cut = tsi_last_dash(buf, written);
    if (cut == 0) return -1;
    written = cut - 1;
    buf[written] = 0;
  }
  return -1;
}

/// The locale the host is set to.
///
/// `LC_ALL`, then `LC_NUMERIC`, then `LANG`, which is the order every C library
/// reads them in, and `de_DE.UTF-8` becomes `de-DE`. A machine that sets none
/// of them is `en-US`, which is what node answers on one too.
static int tsi_host_locale(void) {
  const char *env = getenv("LC_ALL");
  if (!env || !*env) env = getenv("LC_NUMERIC");
  if (!env || !*env) env = getenv("LANG");
  if (!env || !*env || strcmp(env, "C") == 0 || strcmp(env, "POSIX") == 0) {
    return tsi_locale_at("en-US", 5);
  }
  char buf[64];
  size_t n = 0;
  for (const char *p = env; *p && n + 1 < sizeof buf; p++) {
    if (*p == '.' || *p == '@') break;
    buf[n++] = *p == '_' ? '-' : *p;
  }
  buf[n] = 0;
  int at = n == 0 ? -1 : tsi_resolve(buf, n);
  return at >= 0 ? at : tsi_locale_at("en-US", 5);
}

/// A tag that is not structurally a language tag, refused the way every
/// engine refuses one.
///
/// Asked of every tag before anything is allocated, which is what the two list
/// forms below need: an array half built when a later tag throws is
/// unreachable and uncounted, and there is no unwinding cleanup here to give
/// it back. `examples/conformance/intl.ts` leaked four of them.
static void tsi_check_tag(TsString *tag) {
  char buf[128];
  int64_t len = ts_str_bytes(tag);
  if (tsi_canonical(tsi_cstr(tag), (size_t)len, buf, sizeof buf) == 0) {
    tsi_throw_named("RangeError", "Incorrect locale information provided");
  }
}

static void tsi_check_tags(TsArray *tags) {
  for (int64_t i = 0; tags && i < tags->len; i++) {
    tsi_check_tag(((TsString **)(void *)tags->data)[i]);
  }
}

/// One tag in its canonical spelling. Checked already, so this cannot throw.
static TsString *tsi_canonical_str(TsString *tag) {
  char buf[128];
  int64_t len = ts_str_bytes(tag);
  tsi_canonical(tsi_cstr(tag), (size_t)len, buf, sizeof buf);
  return ts_str_new_lit(buf);
}

/// `Intl.getCanonicalLocales`, which answers a list whatever it was given.
///
/// Two entry points rather than one, because the argument is a tag or a list
/// of them and the type says which: nothing has to be wrapped at run time to
/// find out. It says nothing about whether there is data under a tag, which is
/// what `supportedLocalesOf` is for.
TsArray *ts_intl_canonical_one(TsString *tag) {
  tsi_check_tag(tag);
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  TsString *one = tsi_canonical_str(tag);
  memcpy(ts_array_push_slot(out), &one, 8);
  return out;
}

TsArray *ts_intl_canonical_many(TsArray *tags) {
  tsi_check_tags(tags);
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  for (int64_t i = 0; tags && i < tags->len; i++) {
    TsString *one = tsi_canonical_str(((TsString **)(void *)tags->data)[i]);
    memcpy(ts_array_push_slot(out), &one, 8);
  }
  return out;
}

/// `supportedLocalesOf`: the tags there is data under, in the order they were
/// asked for and in their canonical spelling.
///
/// Per surface, because the components do not carry the same set: 198 of the
/// 869 tags have numbers of their own and borrow their lists, and node reports
/// each surface's own answer.
///
/// A tag with no data is left out and a tag that is not a tag at all is a
/// `RangeError`, which are two different answers for what looks like one
/// question: `zz` is a language nobody has data for and comes back empty,
/// and `en-GB-oed` fits no grammar and stops the call.
static int tsi_has_data(TsString *tag, const uint8_t *per_surface) {
  int64_t len = ts_str_bytes(tag);
  int at = tsi_resolve(tsi_cstr(tag), (size_t)len);
  if (at < 0) return 0;
  return per_surface ? per_surface[at] : 1;
}

static TsArray *tsi_supported_one(TsString *tag, const uint8_t *per_surface) {
  tsi_check_tag(tag);
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  if (tsi_has_data(tag, per_surface)) {
    TsString *one = tsi_canonical_str(tag);
    memcpy(ts_array_push_slot(out), &one, 8);
  }
  return out;
}

static TsArray *tsi_supported_many(TsArray *tags, const uint8_t *per_surface) {
  tsi_check_tags(tags);
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  for (int64_t i = 0; tags && i < tags->len; i++) {
    TsString *tag = ((TsString **)(void *)tags->data)[i];
    if (tsi_has_data(tag, per_surface)) {
      TsString *one = tsi_canonical_str(tag);
      memcpy(ts_array_push_slot(out), &one, 8);
    }
  }
  return out;
}

TsArray *ts_intl_supported_one(TsString *tag) {
  return tsi_supported_one(tag, NULL);
}

TsArray *ts_intl_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, NULL);
}

TsArray *ts_intl_list_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_LOCALE_HAS_LIST);
}

TsArray *ts_intl_list_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_LOCALE_HAS_LIST);
}

// -------------------------------------------------------------- the formatter

enum {
  TSI_STYLE_DECIMAL = 0,
  TSI_STYLE_PERCENT = 1,
};

enum {
  TSI_NOTATION_STANDARD = 0,
  TSI_NOTATION_SCIENTIFIC = 1,
  TSI_NOTATION_ENGINEERING = 2,
};

enum {
  TSI_SIGN_AUTO = 0,
  TSI_SIGN_NEVER = 1,
  TSI_SIGN_ALWAYS = 2,
  TSI_SIGN_EXCEPT_ZERO = 3,
  TSI_SIGN_NEGATIVE = 4,
};

enum {
  TSI_GROUP_AUTO = 0,
  TSI_GROUP_ALWAYS = 1,
  TSI_GROUP_NEVER = 2,
  TSI_GROUP_MIN2 = 3,
};

enum {
  TSI_ROUND_CEIL = 0,
  TSI_ROUND_FLOOR = 1,
  TSI_ROUND_EXPAND = 2,
  TSI_ROUND_TRUNC = 3,
  TSI_ROUND_HALF_CEIL = 4,
  TSI_ROUND_HALF_FLOOR = 5,
  TSI_ROUND_HALF_EXPAND = 6,
  TSI_ROUND_HALF_TRUNC = 7,
  TSI_ROUND_HALF_EVEN = 8,
};

struct TsNumberFormat {
  int32_t rc;
  int32_t kind;
  int32_t locale;
  int32_t style;
  int32_t notation;
  int32_t sign;
  int32_t grouping;
  int32_t mode;
  int32_t trailing;
  int32_t min_integer;
  int32_t min_fraction;
  int32_t max_fraction;
  int32_t min_significant;
  int32_t max_significant;
  int32_t increment;
};

void ts_intl_number_dup(void *v) {
  TsNumberFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("dup of a NumberFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_NUMBER_FORMAT)
    rc_fail("dup of a NumberFormat with a corrupt kind, probably already freed", f);
#endif
  f->rc++;
}

void ts_intl_number_drop(void *v) {
  TsNumberFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("drop of a NumberFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_NUMBER_FORMAT)
    rc_fail("drop of a NumberFormat with a corrupt kind, probably already freed", f);
#endif
  if (--f->rc > 0) return;
  ts_free(f, (int64_t)sizeof(TsNumberFormat));
}

TS_ELEM_OPS(ts_elem_number_format, void, ts_intl_number_dup, ts_intl_number_drop);

[[noreturn]] static void tsi_range(const char *what) {
  char message[128];
  snprintf(message, sizeof message, "%s value is out of range.", what);
  tsi_throw_named("RangeError", message);
}

static int32_t tsi_option(double written, int32_t low, int32_t high, const char *what) {
  if (!(written >= (double)low && written <= (double)high)) tsi_range(what);
  return (int32_t)written;
}

/// `new Intl.NumberFormat(locales, options)`.
///
/// Every argument past the tag is a constant the caller folded, the options
/// being read where they are written. An empty tag is the no-argument form and
/// means the host's locale.
static void tsi_number_init(
  TsNumberFormat *f, TsString *tag, double style, double notation, double sign,
  double grouping, double mode, double trailing, double min_integer,
  double min_fraction, double max_fraction, double min_significant,
  double max_significant, double increment
) {
  int at = -1;
  if (tag && ts_str_bytes(tag) > 0) {
    int64_t len = ts_str_bytes(tag);
    at = tsi_resolve(tsi_cstr(tag), (size_t)len);
  }
  if (at < 0) at = tsi_host_locale();
  memset(f, 0, sizeof *f);
  f->rc = 1;
  f->kind = TS_OBJ_NUMBER_FORMAT;
  f->locale = at;
  f->style = (int32_t)style;
  f->notation = (int32_t)notation;
  f->sign = (int32_t)sign;
  f->grouping = (int32_t)grouping;
  f->mode = (int32_t)mode;
  f->trailing = (int32_t)trailing;
  f->min_integer = tsi_option(min_integer, 1, 21, "minimumIntegerDigits");
  f->min_significant = (int32_t)min_significant;
  f->max_significant = (int32_t)max_significant;
  if (f->min_significant > 0) {
    tsi_option(min_significant, 1, 21, "minimumSignificantDigits");
    tsi_option(max_significant, 1, 21, "maximumSignificantDigits");
    if (f->min_significant > f->max_significant) tsi_range("maximumSignificantDigits");
  } else {
    f->min_fraction = tsi_option(min_fraction, 0, 100, "minimumFractionDigits");
    f->max_fraction = tsi_option(max_fraction, 0, 100, "maximumFractionDigits");
    if (f->min_fraction > f->max_fraction) tsi_range("maximumFractionDigits");
  }
  f->increment = tsi_option(increment, 1, 5000, "roundingIncrement");
  // An increment says where the last digit may land, so it needs a fixed
  // number of them: the standard refuses one against a range, which is what
  // stops `roundingIncrement: 5` meaning two different things at two widths.
  if (f->increment != 1 && (f->min_significant > 0 || f->min_fraction != f->max_fraction)) {
    tsi_range("maximumFractionDigits");
  }
}

TsNumberFormat *ts_intl_number_new(
  TsString *tag, double style, double notation, double sign, double grouping,
  double mode, double trailing, double min_integer, double min_fraction,
  double max_fraction, double min_significant, double max_significant,
  double increment
) {
  TsNumberFormat *f = ts_alloc((int64_t)sizeof(TsNumberFormat));
  tsi_number_init(f, tag, style, notation, sign, grouping, mode, trailing, min_integer,
                  min_fraction, max_fraction, min_significant, max_significant, increment);
  return f;
}

TsString *ts_intl_number_locale(TsNumberFormat *f) {
  return ts_str_new_lit(TSI_LOCALE_TAG[f->locale]);
}

TsString *ts_intl_number_numbering(TsNumberFormat *f) {
  // The numbering system a locale defaults to, which the digit table says: a
  // zero that is not `0` is a system of its own.
  const TsiNumbers *n = &TSI_NUMBERS[TSI_LOCALE_NUMBERS[f->locale]];
  return ts_str_new_lit(n->numbering);
}

/// A number's digits, and where the decimal point falls among them.
///
/// **The shortest decimal that reads back as the same double**, which is what
/// `Number.prototype.toString` writes and what ICU rounds from. The exact
/// expansion is a different number: 0.1 is really
/// 0.1000000000000000055511151231257827021181583404541015625, and rounding
/// *that* up at two places answers 0.11 where node answers 0.1. Which of the
/// two a formatter reads is not a matter of taste, and the contract says
/// node's.
///
/// Room for the digits, the zeros a point shift adds either side, and the
/// hundred fraction digits the standard allows.
#define TSI_EXACT_CAP 640

typedef struct {
  char digits[TSI_EXACT_CAP];
  /// How many of `digits` are in front of the decimal point. Zero for a value
  /// under one, which then has no integer digit of its own.
  int point;
  int len;
} TsiExact;

static void tsi_exact(double value, TsiExact *out) {
  double x = value < 0 ? -value : value;
  if (x == 0 || !isfinite(x)) {
    out->digits[0] = '0';
    out->len = 1;
    out->point = 1;
    return;
  }
  uint64_t significand = 0;
  int32_t exponent = 0;
  tsi_shortest_digits(x, &significand, &exponent);
  char buf[24];
  int64_t n = tsi_uint_to_buf(significand, buf);
  memcpy(out->digits, buf, (size_t)n);
  out->len = (int)n;
  out->point = (int)n + exponent;
  // The point may sit outside the digits either way: 1e21 is one digit with
  // the point twenty-two places along, and 1e-7 is one digit six places
  // before them. Both are filled in so everything after this reads a run of
  // digits with the point inside it.
  while (out->point > out->len && out->len < TSI_EXACT_CAP) out->digits[out->len++] = '0';
  if (out->point < 0) {
    int add = -out->point;
    if (out->len + add >= TSI_EXACT_CAP) add = TSI_EXACT_CAP - out->len - 1;
    memmove(out->digits + add, out->digits, (size_t)out->len);
    memset(out->digits, '0', (size_t)add);
    out->len += add;
    out->point = 0;
  }
}

/// What the digits from `from` onwards are worth: -1 for nothing there, 0 for
/// less than half, 1 for exactly half, 2 for more.
static int tsi_tail(const TsiExact *e, int from) {
  if (from >= e->len) return -1;
  char first = e->digits[from];
  int rest = 0;
  for (int i = from + 1; i < e->len; i++) {
    if (e->digits[i] != '0') {
      rest = 1;
      break;
    }
  }
  if (first == '0' && !rest) return -1;
  if (first < '5') return 0;
  if (first > '5' || rest) return 2;
  return 1;
}

/// Whether to carry, given what the tail said, the mode and the sign.
///
/// A rounding mode is about the number and not about its magnitude: `ceil` on
/// -1.5 is -1 and `expand` on it is -2, so the sign is what tells them apart.
static int tsi_carries(int tail, int mode, int negative, int even) {
  if (tail < 0) return 0;
  switch (mode) {
    case TSI_ROUND_TRUNC: return 0;
    case TSI_ROUND_EXPAND: return 1;
    case TSI_ROUND_CEIL: return !negative;
    case TSI_ROUND_FLOOR: return negative;
    default: break;
  }
  if (tail == 0) return 0;
  if (tail == 2) return 1;
  switch (mode) {
    case TSI_ROUND_HALF_TRUNC: return 0;
    case TSI_ROUND_HALF_CEIL: return !negative;
    case TSI_ROUND_HALF_FLOOR: return negative;
    case TSI_ROUND_HALF_EVEN: return !even;
    default: return 1;
  }
}

/// The digits rounded to `keep` of them, carrying where the tail says so.
static void tsi_round_at(TsiExact *e, int keep, int mode, int negative) {
  if (keep >= e->len) {
    while (e->len < keep && e->len < TSI_EXACT_CAP) e->digits[e->len++] = '0';
    return;
  }
  if (keep < 0) keep = 0;
  int tail = tsi_tail(e, keep);
  int even = keep == 0 || ((e->digits[keep - 1] - '0') % 2) == 0;
  int carry = tsi_carries(tail, mode, negative, even);
  e->len = keep;
  if (!carry) return;
  for (int i = keep - 1; i >= 0; i--) {
    if (e->digits[i] != '9') {
      e->digits[i]++;
      return;
    }
    e->digits[i] = '0';
  }
  // Every digit was a nine, so the number gained one in front of it.
  memmove(e->digits + 1, e->digits, (size_t)e->len);
  e->digits[0] = '1';
  e->len++;
  e->point++;
}

/// Rounded to a multiple of `step` at the last kept digit, which is what
/// `roundingIncrement` asks for: a price to the nearest five cents.
static void tsi_round_step(TsiExact *e, int step, int mode, int negative) {
  if (step <= 1) return;
  int width = 1;
  for (int s = step; s >= 10; s /= 10) width++;
  if (width > e->len) return;
  int value = 0;
  for (int i = e->len - width; i < e->len; i++) value = value * 10 + (e->digits[i] - '0');
  int down = value - value % step;
  if (down == value) return;
  int twice = (value - down) * 2;
  int carry = tsi_carries(twice < step ? 0 : (twice > step ? 2 : 1), mode, negative,
                          ((down / step) % 2) == 0);
  int rounded = carry ? down + step : down;
  int scale = 1;
  for (int i = 0; i < width; i++) scale *= 10;
  int over = rounded >= scale;
  if (over) rounded -= scale;
  for (int i = e->len - 1; i >= e->len - width; i--) {
    e->digits[i] = (char)('0' + rounded % 10);
    rounded /= 10;
  }
  if (!over) return;
  for (int i = e->len - width - 1; i >= 0; i--) {
    if (e->digits[i] != '9') {
      e->digits[i]++;
      return;
    }
    e->digits[i] = '0';
  }
  memmove(e->digits + 1, e->digits, (size_t)e->len);
  e->digits[0] = '1';
  e->len++;
  e->point++;
}

/// The point moved by `by` places, which is how this scales without touching
/// the double.
///
/// A percent is the value times a hundred and the specification means that
/// exactly: `1e21` as a percent is 1e23, which no double holds, and
/// multiplying would answer 99,999,999,999,999,991,611,392 where node answers
/// 100,000,000,000,000,000,000,000. Moving the point cannot be wrong.
static void tsi_shift(TsiExact *e, int by) {
  if (by > 0) {
    e->point += by;
    while (e->len < e->point && e->len < TSI_EXACT_CAP) e->digits[e->len++] = '0';
    return;
  }
  int want = -by;
  if (e->point >= want) {
    e->point -= want;
    return;
  }
  int add = want - e->point;
  if (e->len + add >= TSI_EXACT_CAP) add = TSI_EXACT_CAP - e->len - 1;
  memmove(e->digits + add, e->digits, (size_t)e->len);
  memset(e->digits, '0', (size_t)add);
  e->len += add;
  e->point = 0;
}

/// Where the leading digit sits, counting from the point: 1 for 1.5, 0 for
/// 0.5, -1 for 0.05 and 4 for 1234.
static int tsi_magnitude(const TsiExact *e) {
  for (int i = 0; i < e->len; i++) {
    if (e->digits[i] != '0') return e->point - i;
  }
  return 1;
}

/// The number as its digits, under whichever of the two digit rules the caller
/// asked for.
static void tsi_apply_digits(const TsNumberFormat *f, TsiExact *e, int negative) {
  if (f->min_significant > 0) {
    // The leading zeros of a value under one are not significant.
    int lead = 0;
    while (lead < e->len - 1 && e->digits[lead] == '0') lead++;
    int all_zero = 1;
    for (int i = 0; i < e->len; i++) {
      if (e->digits[i] != '0') {
        all_zero = 0;
        break;
      }
    }
    if (all_zero) lead = e->point > 0 ? e->point - 1 : 0;
    tsi_round_at(e, lead + f->max_significant, f->mode, negative);
    while (e->len < e->point && e->len < TSI_EXACT_CAP) e->digits[e->len++] = '0';
    int least = lead + f->min_significant;
    while (e->len > least && e->len > e->point && e->digits[e->len - 1] == '0') e->len--;
    while (e->len < least && e->len < TSI_EXACT_CAP) e->digits[e->len++] = '0';
    return;
  }
  tsi_round_at(e, e->point + f->max_fraction, f->mode, negative);
  tsi_round_step(e, f->increment, f->mode, negative);
  // Rounding away every fraction digit of a value with none left leaves the
  // point past the digits, which is what `1234567.891` to six significant
  // digits is: six digits and a point seven places along.
  while (e->len < e->point && e->len < TSI_EXACT_CAP) e->digits[e->len++] = '0';
  int least = e->point + f->min_fraction;
  while (e->len > least && e->len > e->point && e->digits[e->len - 1] == '0') e->len--;
  while (e->len < least && e->len < TSI_EXACT_CAP) e->digits[e->len++] = '0';
  // `stripIfInteger` drops a fraction that is all zeros, which is a whole
  // price written without its pence.
  if (f->trailing == 1) {
    int zeros = 1;
    for (int i = e->point; i < e->len; i++) {
      if (e->digits[i] != '0') {
        zeros = 0;
        break;
      }
    }
    if (zeros) e->len = e->point;
  }
}

/// Where the group separators fall, as the index each piece ends at.
///
/// The lowest group is `primary` wide and every one above it `secondary`,
/// which is how Hindi writes 12,34,567. `min_group` is why Polish writes 1000
/// and English 1,000.
static int tsi_groups(const TsNumberFormat *f, const TsiNumbers *n, int width, int *cuts) {
  int style = f->style == TSI_STYLE_PERCENT ? 1 : 0;
  int primary = n->primary[style];
  int secondary = n->secondary[style];
  // Grouping applies in every notation: `tok` groups by two and writes an
  // engineering mantissa of 500 as `5 00E-3`, which is what said this used to
  // switch it off for anything but the plain one.
  if (f->grouping == TSI_GROUP_NEVER || primary == 0) {
    cuts[0] = width;
    return 1;
  }
  // `min2` asks for two digits in the group above the lowest, and it cannot
  // ask for fewer than the locale already does: `ee` needs three and keeps
  // needing three.
  int least = n->min_group[style];
  if (f->grouping == TSI_GROUP_MIN2 && least < 2) least = 2;
  if (f->grouping == TSI_GROUP_ALWAYS) least = 1;
  if (width < primary + least) {
    cuts[0] = width;
    return 1;
  }
  int stack[32];
  int count = 0;
  int at = width - primary;
  while (at > 0 && count < 31) {
    stack[count++] = at;
    at -= secondary;
  }
  for (int i = 0; i < count; i++) cuts[i] = stack[count - 1 - i];
  cuts[count] = width;
  return count + 1;
}

typedef struct {
  char *bytes;
  size_t at;
  size_t cap;
} TsiOut;

static void tsi_put(TsiOut *o, const char *s, size_t n) {
  if (o->at + n > o->cap) n = o->cap > o->at ? o->cap - o->at : 0;
  memcpy(o->bytes + o->at, s, n);
  o->at += n;
}

static void tsi_put_str(TsiOut *o, const char *s) {
  tsi_put(o, s, strlen(s));
}

/// The bytes a format wrote, as a string of this runtime's.
static TsString *tsi_str_take(const char *from, int64_t n) {
  char *bytes;
  TsString *s = tsi_str_grow(n, &bytes);
  memcpy(bytes, from, (size_t)n);
  s->len = n;
  s->u16len = u16_len_of(bytes, n);
  return s;
}

/// Digits in the locale's own numbering system, which for most of the world is
/// the one they were already written in.
static void tsi_put_digits(TsiOut *o, const TsiNumbers *n, const char *from, int count) {
  if (n->digits[0] == '0' && n->digits[1] == '1') {
    tsi_put(o, from, (size_t)count);
    return;
  }
  // Each digit is a code point of its own, so the table is walked rather than
  // indexed: Bengali's zero is three bytes and Chakma's is four.
  const char *at[11];
  const char *p = n->digits;
  for (int i = 0; i < 10; i++) {
    at[i] = p;
    p++;
    while ((*p & 0xc0) == 0x80) p++;
  }
  at[10] = p;
  for (int i = 0; i < count; i++) {
    int d = from[i] - '0';
    tsi_put(o, at[d], (size_t)(at[d + 1] - at[d]));
  }
}

/// Which of the three subpatterns a number goes in.
static int tsi_subpattern(const TsNumberFormat *f, int negative, int zero) {
  if (negative) {
    if (f->sign == TSI_SIGN_NEVER) return 0;
    // `negative` and `exceptZero` both hide the sign on a zero, which is what
    // makes a value that rounded away read `0` rather than `-0`.
    if (zero && (f->sign == TSI_SIGN_NEGATIVE || f->sign == TSI_SIGN_EXCEPT_ZERO)) return 0;
    return 1;
  }
  if (f->sign == TSI_SIGN_ALWAYS) return 2;
  if (f->sign == TSI_SIGN_EXCEPT_ZERO && !zero) return 2;
  return 0;
}

static int tsi_is_zero(const TsiExact *e) {
  for (int i = 0; i < e->len; i++) {
    if (e->digits[i] != '0') return 0;
  }
  return 1;
}

TsString *ts_intl_number_format(TsNumberFormat *f, double value) {
  const TsiNumbers *n = &TSI_NUMBERS[TSI_LOCALE_NUMBERS[f->locale]];
  int negative = value < 0 || (value == 0 && signbit(value));
  const TsiAffix *set = f->style == TSI_STYLE_PERCENT ? n->percent : n->plain;

  char bytes[1024];
  TsiOut o = { bytes, 0, sizeof bytes };
  if (isnan(value)) {
    tsi_put_str(&o, n->nan);
    return tsi_str_take(bytes, (int64_t)o.at);
  }
  if (isinf(value)) {
    const TsiAffix *a = &set[tsi_subpattern(f, negative, 0)];
    tsi_put_str(&o, a->prefix);
    tsi_put_str(&o, n->infinity);
    tsi_put_str(&o, a->suffix);
    return tsi_str_take(bytes, (int64_t)o.at);
  }

  // Everything from here is decimal arithmetic on the digits, so a percent and
  // an exponent are the point moving rather than a double being multiplied and
  // losing the answer: `1e21` as a percent is 1e23, which no double holds.
  TsiExact e;
  tsi_exact(value, &e);
  if (f->style == TSI_STYLE_PERCENT) tsi_shift(&e, 2);
  int exponent = 0;
  if (f->notation != TSI_NOTATION_STANDARD && !tsi_is_zero(&e)) {
    // The exponent is the leading digit's place, and rounding can move it:
    // 99.995 to three places is 100, whose leading digit is one place further
    // along. The standard formats, checks, and asks again a place up.
    int magnitude = tsi_magnitude(&e) - 1;
    TsiExact base = e;
    for (int again = 0; again < 2; again++) {
      exponent = f->notation == TSI_NOTATION_ENGINEERING
        ? (int)floor((double)magnitude / 3.0) * 3
        : magnitude;
      e = base;
      tsi_shift(&e, -exponent);
      tsi_apply_digits(f, &e, negative);
      if (tsi_is_zero(&e) || tsi_magnitude(&e) - 1 == magnitude - exponent) break;
      magnitude += 1;
    }
  } else {
    tsi_apply_digits(f, &e, negative);
  }
  int zero = tsi_is_zero(&e);

  const TsiAffix *a = &set[tsi_subpattern(f, negative, zero)];
  tsi_put_str(&o, a->prefix);

  // The integer half, padded to `minimumIntegerDigits` and grouped. The
  // leading zeros the expansion carries are dropped first: `%.*f` writes 0.5
  // as `0.500...` and a percent moves the point over that zero, so the digits
  // in front of it would read `050`.
  char head[128];
  int width = e.point < 0 ? 0 : e.point;
  int lead = 0;
  while (lead + 1 < width && e.digits[lead] == '0') lead++;
  width -= lead;
  int pad = f->min_integer > width ? f->min_integer - width : 0;
  if (pad + width > (int)sizeof head) pad = 0;
  for (int i = 0; i < pad; i++) head[i] = '0';
  memcpy(head + pad, e.digits + lead, (size_t)width);
  width += pad;
  if (width == 0) {
    head[0] = '0';
    width = 1;
  }
  int cuts[33];
  int count = tsi_groups(f, n, width, cuts);
  int from = 0;
  for (int i = 0; i < count; i++) {
    if (i > 0) tsi_put_str(&o, n->group);
    tsi_put_digits(&o, n, head + from, cuts[i] - from);
    from = cuts[i];
  }
  if (e.len > e.point) {
    tsi_put_str(&o, n->decimal);
    tsi_put_digits(&o, n, e.digits + e.point, e.len - e.point);
  }
  if (f->notation != TSI_NOTATION_STANDARD) {
    tsi_put_str(&o, n->exponent);
    if (exponent < 0) tsi_put_str(&o, n->exponent_minus);
    char digits[8];
    int at = snprintf(digits, sizeof digits, "%d", exponent < 0 ? -exponent : exponent);
    tsi_put_digits(&o, n, digits, at);
  }
  tsi_put_str(&o, a->suffix);
  return tsi_str_take(bytes, (int64_t)o.at);
}

/// `(1234.5).toLocaleString(locales, options)`, which is one construction and
/// one format and no object left over.
///
/// The formatter lives on the stack: everything it holds is a small integer
/// the caller folded, so there is nothing to count and nothing to free. Node
/// builds a whole `Intl.NumberFormat` here and throws it away.
TsString *ts_intl_number_once(
  double value, TsString *tag, double style, double notation, double sign,
  double grouping, double mode, double trailing, double min_integer,
  double min_fraction, double max_fraction, double min_significant,
  double max_significant, double increment
) {
  TsNumberFormat f;
  tsi_number_init(&f, tag, style, notation, sign, grouping, mode, trailing, min_integer,
                  min_fraction, max_fraction, min_significant, max_significant, increment);
  return ts_intl_number_format(&f, value);
}

// -------------------------------------------------------------- list formats

enum {
  TSI_LIST_CONJUNCTION = 0,
  TSI_LIST_DISJUNCTION = 1,
  TSI_LIST_UNIT = 2,
};

enum {
  TSI_LIST_LONG = 0,
  TSI_LIST_SHORT = 1,
  TSI_LIST_NARROW = 2,
};

/// Which of the eight pieces of a pattern is which.
enum {
  TSI_PAIR_BEFORE = 0,
  TSI_PAIR_BETWEEN = 1,
  TSI_PAIR_AFTER = 2,
  TSI_MANY_BEFORE = 3,
  TSI_MANY_AFTER_FIRST = 4,
  TSI_MANY_BETWEEN = 5,
  TSI_MANY_BEFORE_LAST = 6,
  TSI_MANY_AFTER = 7,
};

struct TsListFormat {
  int32_t rc;
  int32_t kind;
  int32_t locale;
  int32_t which;
};

void ts_intl_list_dup(void *v) {
  TsListFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("dup of a ListFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_LIST_FORMAT)
    rc_fail("dup of a ListFormat with a corrupt kind, probably already freed", f);
#endif
  f->rc++;
}

void ts_intl_list_drop(void *v) {
  TsListFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("drop of a ListFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_LIST_FORMAT)
    rc_fail("drop of a ListFormat with a corrupt kind, probably already freed", f);
#endif
  if (--f->rc > 0) return;
  ts_free(f, (int64_t)sizeof(TsListFormat));
}

TS_ELEM_OPS(ts_elem_list_format, void, ts_intl_list_dup, ts_intl_list_drop);

/// `new Intl.ListFormat(locales, { type, style })`. Both options are constants
/// the caller folded, as everywhere else here.
TsListFormat *ts_intl_list_new(TsString *tag, double type, double style) {
  int at = -1;
  if (tag && ts_str_bytes(tag) > 0) {
    int64_t len = ts_str_bytes(tag);
    at = tsi_resolve(tsi_cstr(tag), (size_t)len);
  }
  if (at < 0) at = tsi_host_locale();
  TsListFormat *f = ts_alloc((int64_t)sizeof(TsListFormat));
  memset(f, 0, sizeof *f);
  f->rc = 1;
  f->kind = TS_OBJ_LIST_FORMAT;
  f->locale = at;
  f->which = (int32_t)type * 3 + (int32_t)style;
  return f;
}

TsString *ts_intl_list_locale(TsListFormat *f) {
  return ts_str_new_lit(TSI_LOCALE_TAG[f->locale]);
}

/// `format(["a", "b", "c"])`: the pieces of the pattern with the items between
/// them.
///
/// A list of two has a pattern of its own, which is why English writes
/// `a and b` but `a, b, and c`. An empty list is the empty string and a list of
/// one is that one item, both of which the standard says out loud.
TsString *ts_intl_list_format(TsListFormat *f, TsArray *items) {
  const uint16_t *set = TSI_LISTS[TSI_LOCALE_LIST[f->locale]];
  const TsiListPattern *p = &TSI_LIST_PATTERN[set[f->which]];
  int64_t n = items ? items->len : 0;
  TsString **at = items ? (TsString **)(void *)items->data : NULL;
  if (n == 0) return ts_str_new_lit("");
  if (n == 1) {
    ts_str_dup(at[0]);
    return at[0];
  }
  size_t room = 0;
  for (int64_t i = 0; i < n; i++) room += (size_t)at[i]->len;
  for (int i = 0; i < 8; i++) room += strlen(p->piece[i]) * (size_t)n;
  char *bytes;
  TsString *out = tsi_str_grow((int64_t)room + 1, &bytes);
  TsiOut o = { bytes, 0, room + 1 };
  if (n == 2) {
    tsi_put_str(&o, p->piece[TSI_PAIR_BEFORE]);
    tsi_put(&o, at[0]->data, (size_t)at[0]->len);
    tsi_put_str(&o, p->piece[TSI_PAIR_BETWEEN]);
    tsi_put(&o, at[1]->data, (size_t)at[1]->len);
    tsi_put_str(&o, p->piece[TSI_PAIR_AFTER]);
  } else {
    tsi_put_str(&o, p->piece[TSI_MANY_BEFORE]);
    for (int64_t i = 0; i < n; i++) {
      if (i == 1) tsi_put_str(&o, p->piece[TSI_MANY_AFTER_FIRST]);
      else if (i == n - 1) tsi_put_str(&o, p->piece[TSI_MANY_BEFORE_LAST]);
      else if (i > 0) tsi_put_str(&o, p->piece[TSI_MANY_BETWEEN]);
      tsi_put(&o, at[i]->data, (size_t)at[i]->len);
    }
    tsi_put_str(&o, p->piece[TSI_MANY_AFTER]);
  }
  out->len = (int64_t)o.at;
  out->u16len = u16_len_of(bytes, (int64_t)o.at);
  return out;
}

// ------------------------------------------------------------- plural rules

/// The categories, in the order the tables try them. `other` is what a value
/// matching none of the five is, and is the only one every locale has.
static const char *const TSI_PLURAL_NAME[6] = {
  "zero", "one", "two", "few", "many", "other",
};

struct TsPluralRules {
  int32_t rc;
  int32_t kind;
  int32_t locale;
  /// 0 for cardinal, 1 for ordinal.
  int32_t ordinal;
  int32_t min_integer;
  int32_t min_fraction;
  int32_t max_fraction;
  int32_t min_significant;
  int32_t max_significant;
  int32_t mode;
};

void ts_intl_plural_dup(void *v) {
  TsPluralRules *p = v;
  if (!p || p->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (p->rc < 0) rc_fail("dup of a PluralRules whose count is already negative", p);
  if (p->kind != TS_OBJ_PLURAL_RULES)
    rc_fail("dup of a PluralRules with a corrupt kind, probably already freed", p);
#endif
  p->rc++;
}

void ts_intl_plural_drop(void *v) {
  TsPluralRules *p = v;
  if (!p || p->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (p->rc < 0) rc_fail("drop of a PluralRules whose count is already negative", p);
  if (p->kind != TS_OBJ_PLURAL_RULES)
    rc_fail("drop of a PluralRules with a corrupt kind, probably already freed", p);
#endif
  if (--p->rc > 0) return;
  ts_free(p, (int64_t)sizeof(TsPluralRules));
}

TS_ELEM_OPS(ts_elem_plural_rules, void, ts_intl_plural_dup, ts_intl_plural_drop);

TsPluralRules *ts_intl_plural_new(
  TsString *tag, double ordinal, double min_integer, double min_fraction,
  double max_fraction, double min_significant, double max_significant, double mode
) {
  int at = -1;
  if (tag && ts_str_bytes(tag) > 0) {
    int64_t len = ts_str_bytes(tag);
    at = tsi_resolve(tsi_cstr(tag), (size_t)len);
  }
  if (at < 0) at = tsi_host_locale();
  TsPluralRules *p = ts_alloc((int64_t)sizeof(TsPluralRules));
  memset(p, 0, sizeof *p);
  p->rc = 1;
  p->kind = TS_OBJ_PLURAL_RULES;
  p->locale = at;
  p->ordinal = (int32_t)ordinal;
  p->min_integer = tsi_option(min_integer, 1, 21, "minimumIntegerDigits");
  p->min_significant = (int32_t)min_significant;
  p->max_significant = (int32_t)max_significant;
  if (p->min_significant > 0) {
    tsi_option(min_significant, 1, 21, "minimumSignificantDigits");
    tsi_option(max_significant, 1, 21, "maximumSignificantDigits");
    if (p->min_significant > p->max_significant) tsi_range("maximumSignificantDigits");
  } else {
    p->min_fraction = tsi_option(min_fraction, 0, 100, "minimumFractionDigits");
    p->max_fraction = tsi_option(max_fraction, 0, 100, "maximumFractionDigits");
    if (p->min_fraction > p->max_fraction) tsi_range("maximumFractionDigits");
  }
  p->mode = (int32_t)mode;
  return p;
}

TsString *ts_intl_plural_locale(TsPluralRules *p) {
  return ts_str_new_lit(TSI_LOCALE_TAG[p->locale]);
}

/// The six operands a rule may name, out of a formatted number.
///
/// `n` is the value, `i` its integer part, `v` how many fraction digits were
/// written and `f` what they say; `w` and `t` are the same two with the
/// trailing zeros dropped, which is why `1.0` and `1.00` are one category and
/// `1` another. `c` and `e` are the compact exponent, which `select` never has.
typedef struct {
  double n;
  double i;
  /// The last six integer digits, which is every modulus a rule uses and is
  /// exact where the value itself is past what a double holds.
  int64_t low;
  int32_t v;
  int32_t w;
  int64_t f;
  int64_t t;
} TsiOperands;

static void tsi_operands(const TsiExact *e, TsiOperands *o) {
  memset(o, 0, sizeof *o);
  int point = e->point < 0 ? 0 : e->point;
  double whole = 0;
  int64_t low = 0;
  for (int k = 0; k < point; k++) {
    whole = whole * 10 + (e->digits[k] - '0');
    low = (low * 10 + (e->digits[k] - '0')) % 1000000;
  }
  o->i = whole;
  o->low = low;
  o->v = e->len - point;
  double scale = 1;
  for (int k = point; k < e->len; k++) {
    o->f = o->f * 10 + (e->digits[k] - '0');
    scale *= 10;
  }
  int w = o->v;
  while (w > 0 && e->digits[point + w - 1] == '0') w--;
  o->w = w;
  o->t = 0;
  for (int k = point; k < point + w; k++) o->t = o->t * 10 + (e->digits[k] - '0');
  o->n = whole + (double)o->f / scale;
}

/// One operand's value, with the relation's modulus applied.
///
/// Every modulus CLDR uses is a divisor of a million, so the last six integer
/// digits answer for `i` and for a whole `n` however large the value is.
static double tsi_operand_value(const TsiOperands *o, int operand, uint32_t modulus) {
  double value;
  switch (operand) {
    case 0: value = modulus && o->v == 0 ? (double)(o->low % modulus) : o->n; break;
    case 1: value = modulus ? (double)(o->low % modulus) : o->i; break;
    case 2: value = o->v; break;
    case 3: value = o->w; break;
    case 4: value = (double)o->f; break;
    case 5: value = (double)o->t; break;
    default: value = 0; break;
  }
  if (modulus && operand != 0 && operand != 1) value = fmod(value, (double)modulus);
  if (modulus && operand == 0 && o->v != 0) value = fmod(value, (double)modulus);
  return value;
}

/// Whether a value is one of the integers a relation lists. A fractional value
/// is in no range, which is what makes `n = 1` false for 1.5.
static int tsi_in_ranges(double value, uint16_t first, uint16_t count) {
  if (value != floor(value)) return 0;
  for (uint16_t k = 0; k < count; k++) {
    const TsiPluralRange *r = &TSI_PLURAL_RANGE[first + k];
    if (value >= (double)r->lo && value <= (double)r->hi) return 1;
  }
  return 0;
}

static int tsi_plural_of(int set, const TsiOperands *o) {
  for (int category = 0; category < 5; category++) {
    TsiSpan rule = TSI_PLURAL_SET[set][category];
    for (uint16_t g = 0; g < rule.count; g++) {
      TsiSpan group = TSI_PLURAL_GROUP[rule.first + g];
      int all = 1;
      for (uint16_t r = 0; r < group.count && all; r++) {
        const TsiPluralRelation *rel = &TSI_PLURAL_RELATION[group.first + r];
        double value = tsi_operand_value(o, rel->operand, rel->modulus);
        int in = tsi_in_ranges(value, rel->first, rel->count);
        all = rel->negated ? !in : in;
      }
      if (all) return category;
    }
  }
  return 5;
}

/// `select(n)`, which is the category of the number *as this locale's rules
/// would write it*: the digit options decide `v` and `f`, so
/// `{ minimumFractionDigits: 1 }` makes 1 a `other` in English and 1 a `one`
/// without.
TsString *ts_intl_plural_select(TsPluralRules *p, double value) {
  if (isnan(value) || isinf(value)) return ts_str_new_lit("other");
  TsiExact e;
  tsi_exact(value, &e);
  TsNumberFormat f;
  memset(&f, 0, sizeof f);
  f.min_integer = p->min_integer;
  f.min_fraction = p->min_fraction;
  f.max_fraction = p->max_fraction;
  f.min_significant = p->min_significant;
  f.max_significant = p->max_significant;
  f.mode = p->mode;
  f.increment = 1;
  tsi_apply_digits(&f, &e, value < 0);
  TsiOperands o;
  tsi_operands(&e, &o);
  const uint16_t *table = p->ordinal ? TSI_LOCALE_ORDINAL : TSI_LOCALE_CARDINAL;
  return ts_str_new_lit(TSI_PLURAL_NAME[tsi_plural_of(table[p->locale], &o)]);
}

TsArray *ts_intl_plural_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_LOCALE_HAS_PLURAL);
}

TsArray *ts_intl_plural_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_LOCALE_HAS_PLURAL);
}
