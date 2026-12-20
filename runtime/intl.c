// `Intl`, which is ECMA-402's own surface reached by the name every engine
// gives it: `new Intl.NumberFormat("de-DE").format(x)`.
//
// **This is ICU4C, which is the implementation node is.** node bundles ICU4C,
// bun bundles ICU4C behind JavaScriptCore, and deno bundles a filtered ICU4C
// behind V8; none of the three reads its locale data from anywhere else and
// none of them uses ICU4X. Binding the same library is the only route where
// the output is node's *by construction* rather than by a measurement that has
// to be retaken after every release.
//
// It replaced a table generated out of node through `formatToParts`. That
// table was 108 KB for plain numbers and on its way past 2 MB with currency
// and compact notation in it, and every rule behind it had to be rediscovered
// by differential sweep: that a compact pattern varies with the plural
// category, with whether the mantissa has a fraction, with the sign, with the
// style and with the currency symbol's spacing group, and that `fr` writes
// 1000 as `mille` with no number in the pattern at all. All of that is ICU's
// to know.
//
// **The options are read where they are written**, and they compile to a
// *skeleton*: ICU's own one-line spelling of a number format, which is what
// ECMA-402's option bag was designed to map onto. `{ style: "currency",
// currency: "EUR", currencySign: "accounting" }` is the constant string
// `currency/EUR sign-accounting` before the program runs, so what node does on
// every construction is done here once, at compile time.
//
// The data is meant to be sliced per program rather than carried whole.
// `icupkg` takes a package apart at the granularity a program actually
// reaches: one resource bundle per locale, and separate ones for `curr/`,
// `unit/`, `coll/`, `brkitr/`, `zone/`, `region/` and `lang/`. `NEXT-ICU.md`
// has that design and the `--icu` flags it needs.

#include "rt.h"

#include <ctype.h>
#include <math.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

#include <unicode/ubrk.h>
#include <unicode/ucal.h>
#include <unicode/ucol.h>
#include <unicode/udat.h>
#include <unicode/udata.h>
#include <unicode/udateintervalformat.h>
#include <unicode/udatpg.h>
#include <unicode/uldnames.h>
#include <unicode/ulistformatter.h>
#include <unicode/unorm2.h>
#include <unicode/ucurr.h>
#include <unicode/utypes.h>
#include <unicode/ufieldpositer.h>
#include <unicode/uformattedvalue.h>
#include <unicode/uloc.h>
#include <unicode/unumberformatter.h>
#include <unicode/unumberrangeformatter.h>
#include <unicode/unumsys.h>
#include <unicode/upluralrules.h>
#include <unicode/ureldatefmt.h>
#include <unicode/ures.h>
#include <unicode/uenum.h>
#include <unicode/ustring.h>
#include <unicode/utypes.h>

// The two record shapes a segment takes, in layout order, which is
// alphabetical and is not the order node enumerates them in. `abi-check`
// holds both against the compiler's own layout.
typedef struct {
  double index;
  TsString *input;
  TsString *segment;
} TsRecSegment;

typedef struct {
  double index;
  TsString *input;
  // A byte, which is what the shape's `i1` takes in a struct, so the field
  // after it lands where the emitter puts it on every pointer width: at
  // twenty-four with eight-byte pointers and at sixteen with four. A word
  // here matched on x86-64 by padding and put `segment` eight bytes past
  // where a wasm32 program read it.
  bool isWordLike;
  TsString *segment;
} TsRecWordSegment;

// One `{ type, value }`, which is what every `formatToParts` here answers.
// Both orders agree, node enumerating it as written and the layout sorting to
// the same, which `abi-check` compares anyway.
typedef struct {
  TsString *type;
  TsString *value;
} TsRecIntlPart;

// The same with the third key a range carries: which half of it a piece came
// from. In layout order, which is alphabetical and is not node's enumeration
// order.
typedef struct {
  TsString *source;
  TsString *type;
  TsString *value;
} TsRecIntlRangePart;

// The same with a third key that is there on some pieces and not on others:
// `Intl.RelativeTimeFormat` names the unit on the number and leaves the key
// off the text around it. A field that may be undefined is what gives a layout
// its presence word, and the word is the last thing in it, so the two states
// are a bit rather than a null: node's `Object.keys` lists `unit` on the one
// and not on the other, which a null pointer could not have said.
typedef struct {
  TsString *type;
  TsString *unit;
  TsString *value;
  int32_t present;
} TsRecIntlRelativePart;

typedef struct {
  TsString *direction;
} TsRecLocaleTextInfo;

typedef struct {
  double firstDay;
  TsArray *weekend;
} TsRecLocaleWeekInfo;

// Which bits of that word are which, in layout order.
#define TSI_REL_HAS_TYPE 1
#define TSI_REL_HAS_UNIT 2
#define TSI_REL_HAS_VALUE 4

#include "collections.h"
#include "date.h"
#include "except.h"
#include "intl.h"
#include "text.h"

// ------------------------------------------------------------- locale lookup

/// Which surface's data a locale is being asked about.
///
/// They do not carry the same set, and reporting one answer for all of them is
/// wrong for every locale that has numbers of its own and borrows the rest:
/// `agq` has `NumberElements` and no `listPattern`, and node reports it under
/// `Intl.NumberFormat` and not under `Intl.ListFormat`.
enum {
  TSI_SURFACE_NUMBER = 0,
  TSI_SURFACE_LIST = 1,
  TSI_SURFACE_PLURAL = 2,
  /// The four ICU packages that carry a set of their own. `coll/` and
  /// `brkitr/` are separate packages rather than keys in a locale's bundle,
  /// and the display names and the relative units are keys in it, so what
  /// `tsi_available` asks differs per surface and each gets its own number.
  TSI_SURFACE_COLLATOR = 3,
  TSI_SURFACE_RELATIVE = 4,
  TSI_SURFACE_DISPLAY = 5,
  TSI_SURFACE_SEGMENTER = 6,
  TSI_SURFACE_DATETIME = 7,
  TSI_SURFACE_DURATION = 8,
};

#define TSI_PATH_NUMBER TSI_SURFACE_NUMBER
#define TSI_PATH_LIST TSI_SURFACE_LIST
#define TSI_PATH_PLURAL TSI_SURFACE_PLURAL
#define TSI_PATH_COLLATOR TSI_SURFACE_COLLATOR
#define TSI_PATH_RELATIVE TSI_SURFACE_RELATIVE
#define TSI_PATH_DISPLAY TSI_SURFACE_DISPLAY
#define TSI_PATH_SEGMENTER TSI_SURFACE_SEGMENTER
#define TSI_PATH_DATETIME TSI_SURFACE_DATETIME
#define TSI_PATH_DURATION TSI_SURFACE_DURATION

/// The locale a request settles on, as the identifier ICU takes.
///
/// ECMA-402 resolves a tag by removing subtags from the right until something
/// is available, which is `BestAvailableLocale`, and hands the result to ICU.
/// Doing that here rather than leaving it to ICU's own resource fallback is
/// what keeps the answer node's: the two are different walks and they part
/// company on tags such as `sr-Latn`.
typedef struct {
  char id[ULOC_FULLNAME_CAPACITY];
} TsiLocale;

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

enum { TSI_TAG_OK = 0, TSI_TAG_BASE = 1, TSI_TAG_TAIL = 2 };

/// Where a tag stops fitting, if it does: in its language, script, region and
/// variants, or after them. V8 names a tag that fails in the second place
/// lowercased, having lowercased it to look further, and one that fails in
/// the first as written.
static int tsi_tag_fault(const char *in, size_t len) {
  if (len == 0) return TSI_TAG_BASE;
  const char *parts[64];
  size_t sizes[64];
  int n = 0;
  size_t from = 0;
  for (size_t at = 0; at <= len; at++) {
    if (at != len && in[at] != '-') continue;
    size_t part = at - from;
    if (part == 0) return at == len && n > 0 ? TSI_TAG_TAIL : TSI_TAG_BASE;
    if (part > 8 || n == 64) return TSI_TAG_BASE;
    for (size_t i = 0; i < part; i++) {
      if (!tsi_alnum(in[from + i])) return TSI_TAG_BASE;
    }
    parts[n] = in + from;
    sizes[n++] = part;
    from = at + 1;
  }
  int alpha = 1;
  for (size_t k = 0; k < sizes[0]; k++) alpha &= tsi_alpha(parts[0][k]);
  if (!alpha || !(sizes[0] == 2 || sizes[0] == 3 || sizes[0] >= 5)) return TSI_TAG_BASE;
  int i = 1;
  int where = TSI_SCRIPT;
  int variants = 0;
  int doubled = 0;
  for (; i < n && sizes[i] != 1; i++) {
    int role = tsi_subtag_role(parts[i], sizes[i], where);
    if (role < 0 || role == TSI_EXTENSION || role == TSI_LANGUAGE) return TSI_TAG_BASE;
    if (role == TSI_VARIANT) {
      for (int v = i - variants; v < i; v++) {
        if (sizes[v] == sizes[i] && strncasecmp(parts[v], parts[i], sizes[i]) == 0) doubled = 1;
      }
      variants++;
    }
    where = tsi_after(role);
  }
  if (doubled) return TSI_TAG_TAIL;
  char seen[36] = {0};
  while (i < n) {
    char single = (char)tolower((unsigned char)parts[i][0]);
    int slot = isdigit((unsigned char)single) ? single - '0' : 10 + (single - 'a');
    if (seen[slot]) return TSI_TAG_TAIL;
    seen[slot] = 1;
    int start = ++i;
    size_t least = single == 'x' ? 1 : 2;
    for (; i < n && (single == 'x' || sizes[i] != 1); i++) {
      if (sizes[i] < least) return TSI_TAG_TAIL;
    }
    if (i == start) return TSI_TAG_TAIL;
  }
  return TSI_TAG_OK;
}

/// Whether a tag fits ECMA-402's grammar, which is stricter than ICU's reader:
/// a Unicode locale identifier, `-` between subtags and nothing else. ICU
/// takes `en-GB-oed`, a grandfathered tag, `de-DE-` with its empty subtag,
/// `en_US` and `x-private`; the standard and every engine refuse all four.
/// Three letters after a region is a language and not a variant, which is the
/// whole of why `en-GB-oed` fits nothing. An extension's subtags are two to
/// eight characters and a private-use one's one to eight; neither a singleton
/// nor a variant may appear twice.
static int tsi_structural(const char *in, size_t len) {
  return tsi_tag_fault(in, len) == TSI_TAG_OK;
}

/// A tag that is not structurally a language tag, refused the way every engine
/// refuses one: V8 names the tag, and `Intl.Locale` alone says it otherwise.
static void tsi_check_tag(TsString *tag) {
  int64_t len = ts_str_bytes(tag);
  const char *text = tsi_cstr(tag);
  int fault = tsi_tag_fault(text, (size_t)len);
  if (fault == TSI_TAG_OK) return;
  char named[257];
  int64_t shown = len > 256 ? 256 : len;
  for (int64_t i = 0; i < shown; i++) named[i] = fault == TSI_TAG_TAIL ? (char)tolower((unsigned char)text[i]) : text[i];
  named[shown] = 0;
  char msg[300];
  snprintf(msg, sizeof msg, "Invalid language tag: %s", named);
  tsi_throw_named("RangeError", msg);
}

static void tsi_check_tags(TsArray *tags) {
  for (int64_t i = 0; tags && i < tags->len; i++) {
    tsi_check_tag(((TsString **)(void *)tags->data)[i]);
  }
}

/// The canonical BCP-47 spelling of a tag: `iw` is `he`, `de-DD` is `de-DE`.
/// Checked already, so this cannot throw.
static void tsi_canonical_tag(const char *in, char *out, int32_t cap) {
  UErrorCode err = U_ZERO_ERROR;
  char id[ULOC_FULLNAME_CAPACITY];
  uloc_forLanguageTag(in, id, sizeof id, NULL, &err);
  uloc_toLanguageTag(id, out, cap, true, &err);
  if (U_FAILURE(err)) out[0] = 0;
}

/// Whether ICU has a resource bundle of this locale's own, which is what
/// `supportedLocalesOf` reports and is not the same question as what
/// formatting it produces: a locale with no list data of its own still formats
/// a list, by falling back, and is not in that surface's answer.
/// Whether ICU carries data of this locale's own for this surface.
///
/// `ures_open` throughout and `ures_openDirect` nowhere, which is not a
/// preference. The direct open puts an *unresolved* alias in ICU's bundle
/// cache, and every later `ures_open` of the same locale finds that entry
/// instead of walking it: asking about `nb` for one surface then made it
/// answer `root` for the next, so it dropped out of whichever set happened to
/// be asked second. One process, one cache, and the order the program calls
/// in is not something this may depend on.
///
/// Two things then tell a locale of its own from a locale that borrowed: the
/// warning, which is what a tag with no bundle anywhere gets when it lands on
/// the default locale, and the actual locale behind the answer, which is
/// `root` for a borrow and the alias's target for an alias. `nb` is the second
/// case and `und` the first.
static int tsi_available(const char *id, int surface) {
  UErrorCode err = U_ZERO_ERROR;
  if (surface == TSI_SURFACE_PLURAL) {
    // The plural rules are a mapping from locale to rule set in one
    // supplemental bundle rather than a key in each locale's own.
    UResourceBundle *all = ures_openDirect(NULL, "plurals", &err);
    UResourceBundle *locales = ures_getByKey(all, "locales", NULL, &err);
    UResourceBundle *one = ures_getByKey(locales, id, NULL, &err);
    int has = U_SUCCESS(err);
    if (one) ures_close(one);
    if (locales) ures_close(locales);
    if (all) ures_close(all);
    return has;
  }
  // `Intl.ListFormat` is the one that carries a key rather than a package:
  // `agq` and `haw` have numbers of their own and borrow their lists, and node
  // reports them under the one surface and not the other.
  // A duration's data of its own is the unit list's, that being what joins it.
  if (surface == TSI_SURFACE_DURATION) surface = TSI_SURFACE_LIST;
  if (surface == TSI_SURFACE_LIST) {
    UResourceBundle *b = ures_open(NULL, id, &err);
    if (U_FAILURE(err) || err == U_USING_DEFAULT_WARNING) {
      if (b) ures_close(b);
      return 0;
    }
    UResourceBundle *k = ures_getByKey(b, "listPattern", NULL, &err);
    int has = 0;
    if (U_SUCCESS(err)) {
      const char *from = ures_getLocaleByType(k, ULOC_ACTUAL_LOCALE, &err);
      has = U_SUCCESS(err) && from && strcmp(from, "root") != 0;
    }
    if (k) ures_close(k);
    ures_close(b);
    return has;
  }
  // Two surfaces read a package of their own, and the locale being in it is
  // the whole answer: ICU carries no `coll/` entry for one that borrows its
  // collation, which is how `agq` is in every other set and not in that one.
  //
  // `Segmenter` is not one of them, though `brkitr/` is a package too: node
  // lists `th` and `agq` under it and ICU has a break-iterator entry for
  // neither, so what it reports is the general set. A dictionary-based break
  // is data the root bundle carries rather than the locale's own.
  const char *pkg = NULL;
  switch (surface) {
    case TSI_SURFACE_COLLATOR:
      pkg = U_ICUDATA_NAME U_TREE_SEPARATOR_STRING "coll"; break;
    case TSI_SURFACE_DISPLAY:
      pkg = U_ICUDATA_NAME U_TREE_SEPARATOR_STRING "lang"; break;
    default: break;
  }
  UResourceBundle *b = ures_open(pkg, id, &err);
  int has = U_SUCCESS(err) && err != U_USING_DEFAULT_WARNING;
  if (has) {
    const char *from = ures_getLocaleByType(b, ULOC_ACTUAL_LOCALE, &err);
    has = U_SUCCESS(err) && from && strcmp(from, "root") != 0;
  }
  if (b) ures_close(b);
  return has;
}

/// ECMA-402's `BestAvailableLocale`: the longest prefix of the canonical form
/// the data has, subtag by subtag.
///
/// ICU reads `LANG=C`, and a WASI host with no `LANG` at all, as
/// `en_US_POSIX`, whose collation is code point order. V8 takes the POSIX
/// variant for plain `en-US`, so node sorts and formats there as everywhere.
static void tsi_default_locale(TsiLocale *out) {
  UErrorCode err = U_ZERO_ERROR;
  uloc_getBaseName(uloc_getDefault(), out->id, sizeof out->id, &err);
  if (U_FAILURE(err) || out->id[0] == 0 || strcmp(out->id, "en_US_POSIX") == 0)
    snprintf(out->id, sizeof out->id, "en_US");
}

/// The locale a constructor was given, or the host's where it was given none.
///
/// The tag goes to ICU as ICU spells it and ICU's own resource fallback finds
/// the data, which is what V8 does and is therefore what node's answer is. An
/// availability walk of this project's own belongs to `supportedLocalesOf` and
/// nowhere else: `nb` is an alias ICU follows for a formatter and reports as
/// its own bundle for a lookup, and walking it here formatted Norwegian as
/// English.
/// Whether a keyword value is one the resolved locale actually offers, which
/// is defined below and needed here: an identifier is cleaned before ICU sees
/// it and resolved again for `resolvedOptions`.
static int tsi_keyword_ok(const char *key, const char *value, const char *locale);

/// Keywords the data does not have, taken off an identifier.
///
/// `en-US-u-nu-bogus` is a well-formed tag naming a numbering system nothing
/// has, and ICU refuses to open a format on it at all: `U_UNSUPPORTED_ERROR`,
/// where node drops the keyword and formats in `latn`. So the drop happens
/// before ICU sees the identifier, which is what `ResolveLocale` does with the
/// same values.
static void tsi_drop_unknown(char *id, int32_t cap) {
  UErrorCode err = U_ZERO_ERROR;
  char base[ULOC_FULLNAME_CAPACITY];
  uloc_getBaseName(id, base, sizeof base, &err);
  if (U_FAILURE(err)) return;
  UEnumeration *keys = uloc_openKeywords(id, &err);
  if (U_FAILURE(err) || !keys) {
    if (keys) uenum_close(keys);
    return;
  }
  char drop[8][32];
  int n = 0;
  const char *key;
  while ((key = uenum_next(keys, NULL, &err)) != NULL && U_SUCCESS(err) && n < 8) {
    char value[ULOC_KEYWORDS_CAPACITY];
    UErrorCode one = U_ZERO_ERROR;
    int32_t got = uloc_getKeywordValue(id, key, value, sizeof value, &one);
    if (U_FAILURE(one) || got <= 0) continue;
    if (!tsi_keyword_ok(key, value, base)) snprintf(drop[n++], sizeof drop[0], "%s", key);
  }
  uenum_close(keys);
  for (int i = 0; i < n; i++) {
    err = U_ZERO_ERROR;
    uloc_setKeywordValue(drop[i], NULL, id, cap, &err);
  }
}

static void tsi_locale_of(TsString *tag, int surface, TsiLocale *out) {
  (void)surface;
  if (!tag || ts_str_bytes(tag) == 0) {
    tsi_default_locale(out);
    return;
  }
  tsi_check_tag(tag);
  UErrorCode err = U_ZERO_ERROR;
  uloc_forLanguageTag(tsi_cstr(tag), out->id, sizeof out->id, NULL, &err);
  if (U_FAILURE(err) || out->id[0] == 0) {
    tsi_default_locale(out);
    return;
  }
  tsi_drop_unknown(out->id, (int32_t)sizeof out->id);
}


/// Whether a surface lists a locale as one of its own, which is not the same
/// question `tsi_available` answers.
///
/// That one is `supportedLocalesOf`'s, and it says yes to `de-DE` under
/// `Intl.Collator` because the tag a program asked about is the tag it gets
/// back where any prefix of it has data. This one is `BestAvailableLocale`'s,
/// and it has to say no there, because `new Intl.Collator("de-DE")` reports
/// `de`: there is no `coll/de_DE`.
///
/// The set is the package's own list rather than a walk, so an alias counts as
/// its own locale: `coll/nb.res` holds one `%%ALIAS` to `no` and node reports
/// `nb` all the same. Two surfaces are not a package at all, `Intl.PluralRules`
/// being a mapping in one supplemental bundle and `Intl.ListFormat` a key in
/// each locale's, and for those the question `tsi_available` asks is already
/// the exact one.
static int tsi_listed(const char *id, int surface) {
  if (surface == TSI_SURFACE_DURATION) surface = TSI_SURFACE_LIST;
  if (surface == TSI_SURFACE_PLURAL || surface == TSI_SURFACE_LIST) {
    return tsi_available(id, surface);
  }
  if (surface == TSI_SURFACE_COLLATOR) {
    // The `coll/` package's own list, read once. It is not the same question
    // as whether the bundle opens: `coll/yue.res` is there and the list leaves
    // it out, and node reports `en-US` for `new Intl.Collator("yue-HK")`.
    static char *names;
    static int32_t len;
    if (!names) {
      UErrorCode err = U_ZERO_ERROR;
      UEnumeration *all = ures_openAvailableLocales(
        U_ICUDATA_NAME U_TREE_SEPARATOR_STRING "coll", &err);
      int32_t cap = 8192;
      names = malloc((size_t)cap);
      len = 0;
      if (names && U_SUCCESS(err) && all) {
        const char *one;
        while ((one = uenum_next(all, NULL, &err)) != NULL && U_SUCCESS(err)) {
          int32_t n = (int32_t)strlen(one) + 1;
          if (len + n + 1 > cap) break;
          memcpy(names + len, one, (size_t)n);
          len += n;
        }
      }
      if (all) uenum_close(all);
      if (names) names[len] = 0;
    }
    for (int32_t at = 0; at < len; at += (int32_t)strlen(names + at) + 1) {
      if (strcmp(names + at, id) == 0) return 1;
    }
    // A bundle of its own that the list leaves out, which `coll/zh_CN.res` is
    // and `coll/yue.res` is not: the first carries data and the second is 96
    // bytes of `%%ALIAS`, and node reports `zh-CN` for the one and `en-US` for
    // the other.
    UErrorCode err = U_ZERO_ERROR;
    UResourceBundle *b = ures_open(U_ICUDATA_NAME U_TREE_SEPARATOR_STRING "coll", id, &err);
    int own = 0;
    if (err == U_ZERO_ERROR && b) {
      const char *from = ures_getLocaleByType(b, ULOC_ACTUAL_LOCALE, &err);
      own = U_SUCCESS(err) && from && strcmp(from, id) == 0;
    }
    if (b) ures_close(b);
    return own;
  }
  // Opened without a warning is the whole test for the rest. A locale the
  // package has answers `U_ZERO_ERROR`, and one it reaches by falling back
  // answers `U_USING_FALLBACK_WARNING`. An alias counts as its own locale,
  // `zh_CN.res` being 96 bytes pointing at `zh_Hans_CN` and node reporting
  // `zh-CN` for it.
  UErrorCode err = U_ZERO_ERROR;
  UResourceBundle *b = ures_open(NULL, id, &err);
  int has = err == U_ZERO_ERROR;
  if (b) ures_close(b);
  return has;
}

/// `BestAvailableLocale`: the longest prefix of an identifier the surface has
/// data of its own for.
///
/// Not the identifier the formatter is opened with, which is the tag as ICU
/// spells it so ICU's own resource fallback can find the data. This is the
/// other question, and it is the one `resolvedOptions().locale` answers:
/// `new Intl.Collator("de-DE")` is `de` because there is no `coll/de_DE`, and
/// `new Intl.NumberFormat("de-DE")` is `de-DE` because there is a `de_DE`.
/// Where nothing on the way down has data, the answer is the host's locale,
/// which is what the standard's `DefaultLocale` is.
static void tsi_best_available(const char *base, int surface, char *out, int32_t cap) {
  snprintf(out, (size_t)cap, "%s", base);
  while (out[0] != 0) {
    if (tsi_listed(out, surface)) return;
    // The same locale with its script filled in, which is how `zh_CN` finds
    // `zh_Hans_CN`: node reports `zh-CN` for `new Intl.Collator("zh-CN")` and
    // `de` for `new Intl.Collator("de-DE")`, and what separates them is that
    // `coll/` has a `zh_Hans_CN` and no `de_Latn_DE`. What is answered is the
    // locale as asked rather than the one that matched.
    UErrorCode err = U_ZERO_ERROR;
    char likely[ULOC_FULLNAME_CAPACITY];
    uloc_addLikelySubtags(out, likely, sizeof likely, &err);
    if (U_SUCCESS(err) && strcmp(likely, out) != 0 && tsi_listed(likely, surface)) return;
    char *cut = strrchr(out, '_');
    if (!cut) break;
    *cut = 0;
  }
  // The host's, as it stands. `ResolveLocale` does not walk this one: node
  // reports `en-US` for `new Intl.PluralRules("agq")` and not the `en` a walk
  // would have found.
  TsiLocale host;
  tsi_default_locale(&host);
  snprintf(out, (size_t)cap, "%s", host.id);
}

/// Which Unicode extension keys a surface reads, which the standard calls its
/// `[[RelevantExtensionKeys]]` and which decides what survives into the
/// resolved tag. `-u-nu-thai` is part of `Intl.NumberFormat`'s answer and is
/// dropped from `Intl.ListFormat`'s, both for the same tag.
static const char *const *tsi_relevant_keys(int surface, int32_t *n) {
  static const char *const NUMBERS[] = { "numbers" };
  static const char *const DATE[] = { "calendar", "numbers", "hours" };
  static const char *const COLL[] = { "collation", "colnumeric", "colcasefirst" };
  switch (surface) {
    case TSI_SURFACE_NUMBER:
    case TSI_SURFACE_DURATION:
    case TSI_SURFACE_RELATIVE: *n = 1; return NUMBERS;
    case TSI_SURFACE_DATETIME: *n = 3; return DATE;
    case TSI_SURFACE_COLLATOR: *n = 3; return COLL;
    default: *n = 0; return NUMBERS;
  }
}

/// Whether a keyword value is one the resolved locale actually offers.
///
/// The standard drops a value the data does not have rather than failing on
/// it, so `en-US-u-nu-bogus` is `en-US` with `latn` and not a `RangeError`.
static int tsi_keyword_ok(const char *key, const char *value, const char *locale) {
  if (strcmp(key, "numbers") == 0) {
    UErrorCode err = U_ZERO_ERROR;
    UNumberingSystem *ns = unumsys_openByName(value, &err);
    // An algorithmic system spells a number in words or in letters rather
    // than in digits, and ECMA-402 does not let one be asked for. The name has
    // to come back the same, too: ICU finds `ARAB` and the standard's list
    // holds `arab`, so node answers `latn` for the first.
    const char *name = U_SUCCESS(err) && ns ? unumsys_getName(ns) : NULL;
    int ok = name && !unumsys_isAlgorithmic(ns) && strcmp(name, value) == 0;
    if (ns) unumsys_close(ns);
    return ok;
  }
  if (strcmp(key, "hours") == 0) {
    return strcmp(value, "h11") == 0 || strcmp(value, "h12") == 0
        || strcmp(value, "h23") == 0 || strcmp(value, "h24") == 0;
  }
  if (strcmp(key, "colnumeric") == 0) {
    return strcmp(value, "yes") == 0 || strcmp(value, "no") == 0;
  }
  if (strcmp(key, "colcasefirst") == 0) {
    return strcmp(value, "upper") == 0 || strcmp(value, "lower") == 0
        || strcmp(value, "no") == 0;
  }
  // A key with no rule here is one nothing in this file reads, so it is left
  // alone rather than judged.
  if (strcmp(key, "calendar") != 0 && strcmp(key, "collation") != 0) return 1;
  // A calendar or a collation, whose sets are the locale's own.
  UErrorCode err = U_ZERO_ERROR;
  UEnumeration *values = strcmp(key, "calendar") == 0
    ? ucal_getKeywordValuesForLocale("calendar", locale, false, &err)
    : ucol_getKeywordValuesForLocale("collation", locale, false, &err);
  int ok = 0;
  if (U_SUCCESS(err) && values) {
    const char *one;
    while ((one = uenum_next(values, NULL, &err)) != NULL && U_SUCCESS(err)) {
      if (strcmp(one, value) == 0) {
        ok = 1;
        break;
      }
    }
  }
  if (values) uenum_close(values);
  // `search` is a collation ICU offers and the standard reserves: it is what
  // `usage: "search"` selects and is not a `collation` a program may ask for.
  if (strcmp(key, "collation") == 0
      && (strcmp(value, "search") == 0 || strcmp(value, "standard") == 0)) {
    return 0;
  }
  return ok;
}

/// `ResolveLocale`: the best available locale for this surface, carrying the
/// extension keywords the surface reads and the data offers.
static void tsi_resolve(const char *asked, int surface, TsiLocale *out) {
  UErrorCode err = U_ZERO_ERROR;
  char base[ULOC_FULLNAME_CAPACITY];
  uloc_getBaseName(asked, base, sizeof base, &err);
  if (U_FAILURE(err)) snprintf(base, sizeof base, "%s", asked);
  char best[ULOC_FULLNAME_CAPACITY];
  tsi_best_available(base, surface, best, sizeof best);
  snprintf(out->id, sizeof out->id, "%s", best);
  int32_t count = 0;
  const char *const *keys = tsi_relevant_keys(surface, &count);
  for (int32_t i = 0; i < count; i++) {
    err = U_ZERO_ERROR;
    char value[ULOC_KEYWORDS_CAPACITY];
    int32_t n = uloc_getKeywordValue(asked, keys[i], value, sizeof value, &err);
    if (U_FAILURE(err) || n <= 0) continue;
    if (!tsi_keyword_ok(keys[i], value, best)) continue;
    err = U_ZERO_ERROR;
    char with[ULOC_FULLNAME_CAPACITY * 2];
    snprintf(with, sizeof with, "%s", out->id);
    uloc_setKeywordValue(keys[i], value, with, sizeof with, &err);
    if (U_SUCCESS(err)) snprintf(out->id, sizeof out->id, "%s", with);
  }
}

/// The identifier a formatter is opened with: the locale asked for, carrying
/// the keywords the option bag wrote.
///
/// `numberingSystem` and `calendar` are options as well as locale keywords,
/// and ICU takes both as keywords, so this is where the option becomes one.
/// A value the data does not have is dropped rather than refused, which is
/// what node does: `{ numberingSystem: "bogus" }` formats in `latn` and
/// `{ calendar: "bogus" }` in `gregory`, and `roman` is dropped too because it
/// is algorithmic and ECMA-402 admits only the digit systems.
///
/// The keywords arrive as `k=v;k=v` in BCP-47's spelling, which is not ICU's:
/// `gregory` is `gregorian` and `phonebk` is `phonebook`, and
/// `uloc_toLegacyType` is the converter.
static void tsi_apply_keywords(char *out, int32_t cap, const char *base,
                               TsString *keywords) {
  snprintf(out, (size_t)cap, "%s", base);
  if (!keywords || ts_str_bytes(keywords) == 0) return;
  char text[256];
  snprintf(text, sizeof text, "%s", tsi_cstr(keywords));
  char *at = text;
  while (at && *at) {
    char *end = strchr(at, ';');
    if (end) *end = 0;
    char *eq = strchr(at, '=');
    if (eq) {
      *eq = 0;
      const char *key = at;
      const char *value = eq + 1;
      // The hour cycle is applied by the caller, after the styled path has
      // read the locale without it.
      // A type is lowercase in the standard's lists and `uloc_toLegacyType`
      // lowercases what it is given, so `ARAB` would have found `arab` and
      // been applied where node answers `latn`.
      int cased = 0;
      for (const char *c = value; *c; c++) {
        if (*c >= 'A' && *c <= 'Z') cased = 1;
      }
      if (strcmp(key, "hours") != 0 && !cased) {
        const char *legacy = uloc_toLegacyType(key, value);
        if (!legacy) legacy = value;
        if (tsi_keyword_ok(key, legacy, base)) {
          UErrorCode err = U_ZERO_ERROR;
          char with[ULOC_FULLNAME_CAPACITY];
          snprintf(with, sizeof with, "%s", out);
          uloc_setKeywordValue(key, legacy, with, sizeof with, &err);
          if (U_SUCCESS(err)) snprintf(out, (size_t)cap, "%s", with);
        }
      }
    }
    at = end ? end + 1 : NULL;
  }
}

/// One keyword's value out of the `k=v;k=v` the compiler wrote, or null.
static const char *tsi_keyword_of(TsString *keywords, const char *key, char *out,
                                  int32_t cap) {
  if (!keywords || ts_str_bytes(keywords) == 0) return NULL;
  char text[256];
  snprintf(text, sizeof text, "%s", tsi_cstr(keywords));
  size_t klen = strlen(key);
  char *at = text;
  while (at && *at) {
    char *end = strchr(at, ';');
    if (end) *end = 0;
    if (strncmp(at, key, klen) == 0 && at[klen] == '=') {
      snprintf(out, (size_t)cap, "%s", at + klen + 1);
      return out;
    }
    at = end ? end + 1 : NULL;
  }
  return NULL;
}

/// One relevant extension key, against the option that may have overridden it.
///
/// Three rules, all node's and all measured. An option the data does not have
/// changes nothing, so `{ collation: "bogus" }` on `de-DE-u-co-phonebk` still
/// reports `de-u-co-phonebk`. An option that says something else than the tag
/// takes the key *off* rather than replacing it, so `th-TH-u-nu-thai` with
/// `{ numberingSystem: "arab" }` reports `th-TH`. And an option where the tag
/// said nothing is added for the collator's three keys and not for `nu`, `ca`
/// or `hc`: `{ collation: "phonebk" }` reports `de-u-co-phonebk` and
/// `{ numberingSystem: "arab" }` reports `en-US`.
static void tsi_option_key(char *id, int32_t cap, const char *key, const char *value,
                           int add) {
  if (!value || !value[0]) return;
  char base[ULOC_FULLNAME_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  uloc_getBaseName(id, base, sizeof base, &err);
  if (U_FAILURE(err)) snprintf(base, sizeof base, "%s", id);
  // `*` is what a `hour12` writes: it settles the cycle without naming one, so
  // there is nothing to compare and the key comes off.
  const char *legacy = strcmp(value, "*") == 0 ? NULL : uloc_toLegacyType(key, value);
  if (!legacy && strcmp(value, "*") != 0) legacy = value;
  if (legacy && !tsi_keyword_ok(key, legacy, base)) return;
  char have[ULOC_KEYWORDS_CAPACITY];
  err = U_ZERO_ERROR;
  int32_t n = uloc_getKeywordValue(id, key, have, sizeof have, &err);
  int there = U_SUCCESS(err) && n > 0;
  err = U_ZERO_ERROR;
  if (there) {
    if (legacy && strcmp(have, legacy) == 0) return;
    uloc_setKeywordValue(key, NULL, id, cap, &err);
    return;
  }
  if (add && legacy) uloc_setKeywordValue(key, legacy, id, cap, &err);
}

/// The identifier `resolvedOptions().locale` is resolved from, which is the
/// one the call asked for with the options' own answers folded in.
static void tsi_asked_with(const TsiLocale *loc, char *out, int32_t cap) {
  snprintf(out, (size_t)cap, "%s", loc->id);
}

/// The same, answered once per identifier and surface.
///
/// The walk above is bundle opens per level and `resolvedOptions` asks for it
/// on every call, where node keeps the answer on the object: a
/// `new Intl.ListFormat("de-DE").resolvedOptions()` in a loop was 94
/// milliseconds against node's 14 for 200,000 of them. Sixteen entries per
/// thread and none evicted, an identifier and a surface answering one locale
/// for the life of the program.
#define TSI_LOCALE_CACHE 16

typedef struct {
  int32_t surface;
  char asked[ULOC_FULLNAME_CAPACITY * 2];
  TsiLocale out;
  /// The BCP-47 spelling of the answer, which is the whole of what
  /// `resolvedOptions` wanted: `uloc_toLanguageTag` in its strict form is the
  /// rest of the cost once the walk is gone.
  char tag[96];
} TsiLocaleEntry;

static _Thread_local TsiLocaleEntry tsi_locale_cache[TSI_LOCALE_CACHE];
static _Thread_local int32_t tsi_locale_cached;

static TsiLocaleEntry *tsi_locale_entry(const char *asked, int surface) {
  for (int32_t i = 0; i < tsi_locale_cached; i++) {
    if (tsi_locale_cache[i].surface != surface) continue;
    if (strcmp(tsi_locale_cache[i].asked, asked) != 0) continue;
    return &tsi_locale_cache[i];
  }
  TsiLocale out;
  tsi_resolve(asked, surface, &out);
  if (tsi_locale_cached >= TSI_LOCALE_CACHE) return NULL;
  TsiLocaleEntry *at = &tsi_locale_cache[tsi_locale_cached];
  at->surface = surface;
  snprintf(at->asked, sizeof at->asked, "%s", asked);
  at->out = out;
  UErrorCode err = U_ZERO_ERROR;
  int32_t n = uloc_toLanguageTag(out.id, at->tag, sizeof at->tag, true, &err);
  if (U_FAILURE(err) || n <= 0) snprintf(at->tag, sizeof at->tag, "und");
  tsi_locale_cached++;
  return at;
}

static void tsi_resolved_locale(const char *asked, int surface, TsiLocale *out) {
  TsiLocaleEntry *at = tsi_locale_entry(asked, surface);
  if (at) {
    *out = at->out;
    return;
  }
  tsi_resolve(asked, surface, out);
}

static TsString *tsi_locale_tag(const TsiLocale *loc);

/// The tag `resolvedOptions().locale` answers, which is one lookup and one
/// string once the table has it.
static TsString *tsi_resolved_tag(const char *asked, int surface) {
  TsiLocaleEntry *at = tsi_locale_entry(asked, surface);
  if (at) return ts_str_new_lit(at->tag);
  TsiLocale out;
  tsi_resolve(asked, surface, &out);
  return tsi_locale_tag(&out);
}

/// The locale a formatter is opened on, where that is not the tag.
///
/// Three surfaces carry a set narrower than the package: collation, the plural
/// rules and the list patterns are each a locale's own or not there at all. So
/// for those the tag is resolved before ICU sees it, which is what node does:
/// `agq` has neither plural rules nor list patterns, and ICU's own fallback
/// finds root's and answers `other` and `a, b` where node answers `one` and
/// `a and b`. The other five agree either way, their available set being the
/// whole package, and they hand ICU the tag as the trap in `NEXT-ICU.md` says
/// to.
static void tsi_open_locale(TsString *tag, int surface, TsiLocale *out) {
  TsiLocale asked;
  tsi_locale_of(tag, surface, &asked);
  tsi_resolved_locale(asked.id, surface, out);
}

/// The BCP-47 tag `resolvedOptions().locale` answers.
static TsString *tsi_locale_tag(const TsiLocale *loc) {
  char tag[ULOC_FULLNAME_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  uloc_toLanguageTag(loc->id, tag, sizeof tag, true, &err);
  return ts_str_new_lit(U_SUCCESS(err) ? tag : "und");
}

// ------------------------------------------------------------------- strings

/// UTF-16 out of ICU as a string of this runtime's, which is UTF-8.
///
/// One pass, not three. A preflight to size the buffer walks the string once
/// and the conversion walks it again, and `u16_len_of` over the result walks
/// it a third time to recover a length ICU has already given: a UTF-16 unit
/// is at most three UTF-8 bytes, a surrogate pair being two units and four
/// bytes, so the bound is `3n` and the count is `n`. That is worth having on
/// a path a program runs in a loop.
///
/// Written here rather than by ICU's converter, because ICU can hand back a
/// lone surrogate and a string holds one as the three bytes its unit spells,
/// where the converter would answer nothing or U+FFFD. That happens for the
/// exponent of a scientific format in the locales whose digits are astral,
/// Chakma and Adlam among them, and `normalize` leaves one where it finds it.
static TsString *tsi_from_utf16(const UChar *from, int32_t len) {
  char *bytes;
  TsString *s = tsi_str_grow((int64_t)len * 3 + 1, &bytes);
  // A formatted number is ASCII in most of the world, and a byte-wide copy
  // beats the converter for one: the check is the same walk the conversion
  // would do and it stops at the first unit that needs more than a byte.
  int32_t ascii = 0;
  while (ascii < len && from[ascii] < 0x80) {
    bytes[ascii] = (char)from[ascii];
    ascii++;
  }
  if (ascii == len) {
    s->len = len;
    s->u16len = len;
    return s;
  }
  char *o = bytes + ascii;
  for (int32_t i = ascii; i < len; i++) {
    uint32_t cp = from[i];
    if (cp >= 0xD800 && cp <= 0xDBFF && i + 1 < len && from[i + 1] >= 0xDC00 && from[i + 1] <= 0xDFFF) {
      cp = 0x10000 + ((cp - 0xD800) << 10) + (from[i + 1] - 0xDC00u);
      i++;
    }
    if (cp < 0x80) {
      *o++ = (char)cp;
    } else if (cp < 0x800) {
      *o++ = (char)(0xC0 | cp >> 6);
      *o++ = (char)(0x80 | (cp & 0x3F));
    } else if (cp < 0x10000) {
      *o++ = (char)(0xE0 | cp >> 12);
      *o++ = (char)(0x80 | ((cp >> 6) & 0x3F));
      *o++ = (char)(0x80 | (cp & 0x3F));
    } else {
      *o++ = (char)(0xF0 | cp >> 18);
      *o++ = (char)(0x80 | ((cp >> 12) & 0x3F));
      *o++ = (char)(0x80 | ((cp >> 6) & 0x3F));
      *o++ = (char)(0x80 | (cp & 0x3F));
    }
  }
  *o = 0;
  s->len = o - bytes;
  s->u16len = len;
  return s;
}

/// A string's code units, which is what ICU reads. The bytes are WTF-8, a
/// lone surrogate among them being the three bytes its unit spells, so they
/// are read here rather than by ICU's converter, which answers nothing at all
/// for input that is not UTF-8.
static int32_t tsi_units_of(const char *text, int64_t n, UChar *out, int32_t cap) {
  const unsigned char *d = (const unsigned char *)text;
  int32_t w = 0;
  for (int64_t i = 0; i < n && w < cap;) {
    const unsigned char c = d[i];
    uint32_t cp;
    if (c < 0x80) {
      cp = c;
      i += 1;
    } else if (c < 0xE0) {
      cp = (uint32_t)(c & 0x1F) << 6 | (d[i + 1] & 0x3Fu);
      i += 2;
    } else if (c < 0xF0) {
      cp = (uint32_t)(c & 0x0F) << 12 | (uint32_t)(d[i + 1] & 0x3F) << 6 | (d[i + 2] & 0x3Fu);
      i += 3;
    } else {
      cp = (uint32_t)(c & 0x07) << 18 | (uint32_t)(d[i + 1] & 0x3F) << 12 | (uint32_t)(d[i + 2] & 0x3F) << 6 |
           (d[i + 3] & 0x3Fu);
      i += 4;
    }
    if (cp < 0x10000) {
      out[w++] = (UChar)cp;
    } else if (w + 1 < cap) {
      out[w++] = (UChar)(0xD800 + ((cp - 0x10000) >> 10));
      out[w++] = (UChar)(0xDC00 + ((cp - 0x10000) & 0x3FF));
    } else {
      break;
    }
  }
  return w;
}

static int32_t tsi_to_utf16(TsString *s, UChar *out, int32_t cap) {
  if (!s) return 0;
  return tsi_units_of(tsi_bytes(s), s->len, out, cap);
}

[[noreturn]] static void tsi_icu_failed(UErrorCode err) {
  char message[160];
  snprintf(message, sizeof message, "Intl could not be set up: %s", u_errorName(err));
  tsi_throw_named("RangeError", message);
}

// `String.prototype.normalize(form)`, which is ICU's normaliser under the four
// names the standard gives it.
//
// Here rather than in `text.c` because ICU is what knows the tables, and this
// is the file that has it. The text goes to UTF-16 and back, which is what
// every other ICU call here does: the normaliser's whole interface is over
// code units.
static TsString *tsi_normalize_with(TsString *s, const UNormalizer2 *n2, UErrorCode err);

TsString *ts_str_normalize(TsString *s, TsString *form) {
  if (!s || s->len == 0) {
    if (s) ts_str_dup(s);
    return s ? s : ts_str_new_lit("");
  }
  const char *f = form ? tsi_cstr(form) : "NFC";
  UErrorCode err = U_ZERO_ERROR;
  const UNormalizer2 *n2 = NULL;
  if (!f || strcmp(f, "NFC") == 0) n2 = unorm2_getNFCInstance(&err);
  else if (strcmp(f, "NFD") == 0) n2 = unorm2_getNFDInstance(&err);
  else if (strcmp(f, "NFKC") == 0) n2 = unorm2_getNFKCInstance(&err);
  else if (strcmp(f, "NFKD") == 0) n2 = unorm2_getNFKDInstance(&err);
  else {
    tsi_throw_named("RangeError",
                    "The normalization form should be one of NFC, NFD, NFKC, NFKD.");
  }
  return tsi_normalize_with(s, n2, err);
}

// The two canonical forms, written at the call. ICU compiles their tables in,
// where the compatibility forms' are `nfkc.nrm` in the data, so a program that
// only ever writes these is sliced without it.
TsString *ts_str_canonical(TsString *s, int32_t decompose) {
  if (!s || s->len == 0) {
    if (s) ts_str_dup(s);
    return s ? s : ts_str_new_lit("");
  }
  UErrorCode err = U_ZERO_ERROR;
  const UNormalizer2 *n2 = decompose ? unorm2_getNFDInstance(&err) : unorm2_getNFCInstance(&err);
  return tsi_normalize_with(s, n2, err);
}

static TsString *tsi_normalize_with(TsString *s, const UNormalizer2 *n2, UErrorCode err) {
  if (U_FAILURE(err) || !n2) tsi_icu_failed(err);
  int64_t bytes = ts_str_bytes(s);
  // One UTF-16 unit per byte bounds the input, and a decomposition can grow:
  // three units per input unit is the standard's own bound for the four forms
  // here, and the call is asked again with the length it wants if it is not.
  int32_t cap = (int32_t)bytes + 1;
  UChar *in = tsi_xalloc_k((size_t)cap * sizeof(UChar), TS_K_MISC);
  int32_t n = tsi_to_utf16(s, in, cap);
  int32_t out_cap = n * 3 + 8;
  UChar *out = tsi_xalloc_k((size_t)out_cap * sizeof(UChar), TS_K_MISC);
  err = U_ZERO_ERROR;
  int32_t wrote = unorm2_normalize(n2, in, n, out, out_cap, &err);
  if (err == U_BUFFER_OVERFLOW_ERROR) {
    tsi_stat_release((size_t)out_cap * sizeof(UChar));
    free(out);
    out_cap = wrote + 1;
    out = tsi_xalloc_k((size_t)out_cap * sizeof(UChar), TS_K_MISC);
    err = U_ZERO_ERROR;
    wrote = unorm2_normalize(n2, in, n, out, out_cap, &err);
  }
  tsi_stat_release((size_t)cap * sizeof(UChar));
  free(in);
  if (U_FAILURE(err)) {
    tsi_stat_release((size_t)out_cap * sizeof(UChar));
    free(out);
    tsi_icu_failed(err);
  }
  TsString *r = tsi_from_utf16(out, wrote);
  tsi_stat_release((size_t)out_cap * sizeof(UChar));
  free(out);
  return r;
}


/// The same, naming the skeleton, which is what a syntax error is about: the
/// options the program wrote became that string and the message is useless
/// without it.
[[noreturn]] static void tsi_skeleton_failed(UErrorCode err, const UChar *skel, int32_t n) {
  char text[256];
  UErrorCode e = U_ZERO_ERROR;
  u_strToUTF8(text, sizeof text, NULL, skel, n, &e);
  char message[512];
  snprintf(message, sizeof message, "Intl could not read the skeleton `%s`: %s",
           U_SUCCESS(e) ? text : "?", u_errorName(err));
  tsi_throw_named("RangeError", message);
}

// --------------------------------------------------- canonical and supported

/// One tag in its canonical spelling. Checked already, so this cannot throw.
static TsString *tsi_canonical_str(TsString *tag) {
  char out[ULOC_FULLNAME_CAPACITY];
  tsi_canonical_tag(tsi_cstr(tag), out, sizeof out);
  return ts_str_new_lit(out);
}

/// `Intl.getCanonicalLocales`, which answers a list whatever it was given.
///
/// Every tag is checked before anything is allocated: an array half built when
/// a later tag throws is unreachable and uncounted, and there is no unwinding
/// cleanup here to give it back.
// ------------------------------------------------------- supported values

/// The units ECMA-402 sanctions, which is a closed list rather than anything
/// ICU knows: `crates/ferrits/src/build/lower/intl.rs` refuses a `unit` outside it while
/// compiling, and this is the same forty-five in the order the standard writes
/// them, which is sorted.
static const char *const TSI_UNITS[] = {
  "acre", "bit", "byte", "celsius", "centimeter", "day", "degree", "fahrenheit",
  "fluid-ounce", "foot", "gallon", "gigabit", "gigabyte", "gram", "hectare", "hour",
  "inch", "kilobit", "kilobyte", "kilogram", "kilometer", "liter", "megabit",
  "megabyte", "meter", "microsecond", "mile", "mile-scandinavian", "milliliter",
  "millimeter", "millisecond", "minute", "month", "nanosecond", "ounce", "percent",
  "petabyte", "pound", "second", "stone", "terabit", "terabyte", "week", "yard",
  "year",
};

/// The currency codes `Intl.supportedValuesOf("currency")` answers, which is
/// ISO 4217's own list and not a question ICU can be asked.
///
/// Five of ICU's own answers were measured against node's 162 and none is it:
/// `UCURR_ALL` is 308, `COMMON` 270, `NON_DEPRECATED` 186, the two together
/// 159, and `ALL` filtered by `ucurr_isAvailable` today is 167. What node
/// answers is `SVC`, `XDR`, `XSU` and `ZWL` beyond the 159 and `VEF` short of
/// it, which is a list rather than a rule, so it is a list here too.
static const char *const TSI_CURRENCIES[] = {
  "AED", "AFN", "ALL", "AMD", "ANG", "AOA", "ARS", "AUD", "AWG",
  "AZN", "BAM", "BBD", "BDT", "BGN", "BHD", "BIF", "BMD", "BND",
  "BOB", "BRL", "BSD", "BTN", "BWP", "BYN", "BZD", "CAD", "CDF",
  "CHF", "CLP", "CNY", "COP", "CRC", "CUC", "CUP", "CVE", "CZK",
  "DJF", "DKK", "DOP", "DZD", "EGP", "ERN", "ETB", "EUR", "FJD",
  "FKP", "GBP", "GEL", "GHS", "GIP", "GMD", "GNF", "GTQ", "GYD",
  "HKD", "HNL", "HRK", "HTG", "HUF", "IDR", "ILS", "INR", "IQD",
  "IRR", "ISK", "JMD", "JOD", "JPY", "KES", "KGS", "KHR", "KMF",
  "KPW", "KRW", "KWD", "KYD", "KZT", "LAK", "LBP", "LKR", "LRD",
  "LSL", "LYD", "MAD", "MDL", "MGA", "MKD", "MMK", "MNT", "MOP",
  "MRU", "MUR", "MVR", "MWK", "MXN", "MYR", "MZN", "NAD", "NGN",
  "NIO", "NOK", "NPR", "NZD", "OMR", "PAB", "PEN", "PGK", "PHP",
  "PKR", "PLN", "PYG", "QAR", "RON", "RSD", "RUB", "RWF", "SAR",
  "SBD", "SCR", "SDG", "SEK", "SGD", "SHP", "SLE", "SLL", "SOS",
  "SRD", "SSP", "STN", "SVC", "SYP", "SZL", "THB", "TJS", "TMT",
  "TND", "TOP", "TRY", "TTD", "TWD", "TZS", "UAH", "UGX", "USD",
  "UYU", "UZS", "VES", "VND", "VUV", "WST", "XAF", "XCD", "XCG",
  "XDR", "XOF", "XPF", "XSU", "YER", "ZAR", "ZMW", "ZWG", "ZWL",
};

static int tsi_str_before(const void *a, const void *b) {
  TsString *const *x = a;
  TsString *const *y = b;
  return strcmp(tsi_cstr(*x), tsi_cstr(*y));
}

/// One name onto the list, unless it is already the last one on it.
///
/// The enumerations ICU answers with are sorted and may repeat, and the
/// standard's lists have each value once.
static void tsi_push_name(TsArray *out, const char *name) {
  TsString *s = ts_str_new_lit(name);
  ts_store_ptr(ts_array_push_slot(out), s);
}

/// `Intl.supportedValuesOf(key)`, which is the one member here that answers
/// about the package rather than about a formatter.
///
/// Six keys and six enumerations, each sorted and each under the name BCP-47
/// gives it rather than ICU's: `gregorian` is `gregory` here as it is
/// everywhere else. A key the standard does not have is a `RangeError` naming
/// it, which is what node answers.
TsArray *ts_intl_supported_values(TsString *key) {
  const char *want = tsi_cstr(key);
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  UErrorCode err = U_ZERO_ERROR;
  UEnumeration *values = NULL;
  const char *legacy_key = NULL;
  if (strcmp(want, "unit") == 0) {
    for (size_t i = 0; i < sizeof TSI_UNITS / sizeof TSI_UNITS[0]; i++) {
      tsi_push_name(out, TSI_UNITS[i]);
    }
    return out;
  }
  if (strcmp(want, "calendar") == 0) {
    values = ucal_getKeywordValuesForLocale("calendar", "und", false, &err);
    legacy_key = "calendar";
  } else if (strcmp(want, "collation") == 0) {
    values = ucol_getKeywordValues("collation", &err);
    legacy_key = "collation";
  } else if (strcmp(want, "currency") == 0) {
    for (size_t i = 0; i < sizeof TSI_CURRENCIES / sizeof TSI_CURRENCIES[0]; i++) {
      tsi_push_name(out, TSI_CURRENCIES[i]);
    }
    return out;
  } else if (strcmp(want, "numberingSystem") == 0) {
    values = unumsys_openAvailableNames(&err);
  } else if (strcmp(want, "timeZone") == 0) {
    // The zones with a place behind them, which is 418 and is node's list:
    // `UCAL_ZONE_TYPE_CANONICAL` is 459 and carries the thirteen `SystemV/`
    // names, which no engine reports.
    values = ucal_openTimeZoneIDEnumeration(UCAL_ZONE_TYPE_CANONICAL_LOCATION, NULL, NULL,
                                            &err);
  } else {
    char message[128];
    snprintf(message, sizeof message, "Invalid key : %s", want);
    tsi_throw_named("RangeError", message);
  }
  if (U_SUCCESS(err) && values) {
    const char *one;
    while ((one = uenum_next(values, NULL, &err)) != NULL && U_SUCCESS(err)) {
      // `standard` and `search` are the two collations the standard reserves:
      // one is what every locale has and the other is what `usage: "search"`
      // selects, and neither is a value a program may ask for.
      if (legacy_key && strcmp(legacy_key, "collation") == 0
          && (strcmp(one, "standard") == 0 || strcmp(one, "search") == 0)) {
        continue;
      }
      // A numbering system that spells numbers in words or letters rather than
      // in digits, which ECMA-402 does not admit.
      if (strcmp(want, "numberingSystem") == 0) {
        UErrorCode look = U_ZERO_ERROR;
        UNumberingSystem *ns = unumsys_openByName(one, &look);
        int digits = U_SUCCESS(look) && ns && !unumsys_isAlgorithmic(ns);
        if (ns) unumsys_close(ns);
        if (!digits) continue;
      }
      const char *tag = legacy_key ? uloc_toUnicodeLocaleType(legacy_key, one) : NULL;
      tsi_push_name(out, tag ? tag : one);
    }
  }
  if (values) uenum_close(values);
  if (out->len > 1) {
    qsort(out->data, (size_t)out->len, sizeof(void *), tsi_str_before);
  }
  // The enumerations may name a value twice, and the standard's lists hold
  // each once.
  int64_t kept = 0;
  TsString **at = (TsString **)(void *)out->data;
  for (int64_t i = 0; i < out->len; i++) {
    if (kept > 0 && strcmp(tsi_cstr(at[kept - 1]), tsi_cstr(at[i])) == 0) {
      ts_str_drop(at[i]);
      continue;
    }
    at[kept++] = at[i];
  }
  out->len = kept;
  return out;
}

TsArray *ts_intl_canonical_one(TsString *tag) {
  tsi_check_tag(tag);
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  TsString *one = tsi_canonical_str(tag);
  ts_store_ptr(ts_array_push_slot(out), one);
  return out;
}

TsArray *ts_intl_canonical_many(TsArray *tags) {
  tsi_check_tags(tags);
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (int64_t i = 0; tags && i < tags->len; i++) {
    TsString *one = tsi_canonical_str(((TsString **)(void *)tags->data)[i]);
    ts_store_ptr(ts_array_push_slot(out), one);
  }
  return out;
}

/// `supportedLocalesOf`: the tags there is data under, in the order they were
/// asked for and in their canonical spelling.
///
/// A tag with no data is left out and a tag that is not a tag at all is a
/// `RangeError`, which are two different answers to what looks like one
/// question: `zz` is a language nobody has data for and comes back empty, and
/// `en-GB-oed` fits no grammar and stops the call.
static int tsi_has_data(TsString *tag, int surface) {
  UErrorCode err = U_ZERO_ERROR;
  char id[ULOC_FULLNAME_CAPACITY];
  char base[ULOC_FULLNAME_CAPACITY];
  uloc_forLanguageTag(tsi_cstr(tag), id, sizeof id, NULL, &err);
  if (U_FAILURE(err)) return 0;
  err = U_ZERO_ERROR;
  uloc_getBaseName(id, base, sizeof base, &err);
  size_t n = strlen(base);
  while (n > 0) {
    base[n] = 0;
    if (tsi_available(base, surface)) return 1;
    char *cut = strrchr(base, '_');
    if (!cut) break;
    n = (size_t)(cut - base);
  }
  return 0;
}

static TsArray *tsi_supported_one(TsString *tag, int surface) {
  tsi_check_tag(tag);
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  if (tsi_has_data(tag, surface)) {
    TsString *one = tsi_canonical_str(tag);
    ts_store_ptr(ts_array_push_slot(out), one);
  }
  return out;
}

static TsArray *tsi_supported_many(TsArray *tags, int surface) {
  tsi_check_tags(tags);
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (int64_t i = 0; tags && i < tags->len; i++) {
    TsString *tag = ((TsString **)(void *)tags->data)[i];
    if (tsi_has_data(tag, surface)) {
      TsString *one = tsi_canonical_str(tag);
      ts_store_ptr(ts_array_push_slot(out), one);
    }
  }
  return out;
}

TsArray *ts_intl_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_PATH_NUMBER);
}

TsArray *ts_intl_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_PATH_NUMBER);
}

TsArray *ts_intl_list_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_PATH_LIST);
}

TsArray *ts_intl_list_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_PATH_LIST);
}

TsArray *ts_intl_plural_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_PATH_PLURAL);
}

TsArray *ts_intl_plural_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_PATH_PLURAL);
}

TsArray *ts_intl_collator_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_PATH_COLLATOR);
}

TsArray *ts_intl_collator_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_PATH_COLLATOR);
}

TsArray *ts_intl_reltime_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_PATH_RELATIVE);
}

TsArray *ts_intl_reltime_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_PATH_RELATIVE);
}

TsArray *ts_intl_display_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_PATH_DISPLAY);
}

TsArray *ts_intl_display_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_PATH_DISPLAY);
}

// ------------------------------------------------------------------- parts

/// One `{ type, value }` onto the end of the list being built.
///
/// The shape's counting operations travel on the array rather than being named
/// here, for the reason every record does: a shape's id is interning order and
/// the runtime can never know one.
static void tsi_push_part(TsArray *out, const char *type, const UChar *text, int32_t n) {
  TsRecIntlPart *r = ts_alloc((int64_t)sizeof(TsRecIntlPart));
  r->type = ts_str_new_lit(type);
  r->value = tsi_from_utf16(text, n);
  void *p = r;
  ts_store_ptr(ts_array_push_slot(out), p);
}

/// One field ICU reported, as where it sits and what node calls it.
typedef struct {
  int32_t from;
  int32_t to;
  const char *type;
} TsiSpan;

/// The list being collected, which starts on the stack.
///
/// A number writes at most a dozen fields and a date about the same, but a
/// list writes two per item and a program may format any number of them, so
/// this grows rather than being sized by a bound nothing enforces.
#define TSI_SPAN_STACK 32

typedef struct {
  TsiSpan *at;
  int32_t len;
  int32_t cap;
  TsiSpan stack[TSI_SPAN_STACK];
} TsiSpans;

static void tsi_spans_open(TsiSpans *s) {
  s->at = s->stack;
  s->len = 0;
  s->cap = TSI_SPAN_STACK;
}

static void tsi_span(TsiSpans *s, int32_t from, int32_t to, const char *type) {
  if (s->len == s->cap) {
    int32_t cap = s->cap * 2;
    TsiSpan *bigger = ts_alloc((int64_t)sizeof(TsiSpan) * cap);
    memcpy(bigger, s->at, sizeof(TsiSpan) * (size_t)s->len);
    if (s->at != s->stack) ts_free(s->at, (int64_t)sizeof(TsiSpan) * s->cap);
    s->at = bigger;
    s->cap = cap;
  }
  s->at[s->len].from = from;
  s->at[s->len].to = to;
  s->at[s->len].type = type;
  s->len++;
}

static void tsi_spans_close(TsiSpans *s) {
  if (s->at != s->stack) ts_free(s->at, (int64_t)sizeof(TsiSpan) * s->cap);
}

/// Which field owns a position, which is the innermost one covering it.
static int32_t tsi_owner(const TsiSpans *s, int32_t at) {
  int32_t best = -1;
  for (int32_t i = 0; i < s->len; i++) {
    if (s->at[i].from > at || s->at[i].to <= at) continue;
    if (best < 0) {
      best = i;
      continue;
    }
    int32_t here = s->at[i].to - s->at[i].from;
    int32_t had = s->at[best].to - s->at[best].from;
    if (here < had || (here == had && s->at[i].from > s->at[best].from)) best = i;
  }
  return best;
}

/// The parts a set of fields makes, which is node's shape.
///
/// **The fields nest.** A number's integer field spans `1,234,567` whole and
/// the group separators sit inside it, where node writes five parts and gives
/// the pieces of the outer field its own name rather than the separator's. So
/// the answer is the innermost field covering each position, and a run of one
/// owner is one part; the positions no field covers are the literals, which is
/// what an Arabic negative's leading U+061C is in every engine.
static TsArray *tsi_flatten_parts(const UChar *text, int32_t len, const TsiSpans *s,
                                  const TsElemOps *ops) {
  TsArray *out = ts_array_new(tsi_elem_width(ops), 0, ops);
  int32_t at = 0;
  while (at < len) {
    int32_t owner = tsi_owner(s, at);
    int32_t to = at + 1;
    while (to < len && tsi_owner(s, to) == owner) to++;
    tsi_push_part(out, owner < 0 ? "literal" : s->at[owner].type, text + at, to - at);
    at = to;
  }
  return out;
}

/// The pieces of one `UFormattedValue`.
static TsArray *tsi_value_parts(const UFormattedValue *v, int32_t category,
                                const char *(*name)(int32_t, double), double value,
                                const TsElemOps *ops) {
  UErrorCode err = U_ZERO_ERROR;
  int32_t len = 0;
  const UChar *text = ufmtval_getString(v, &len, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UConstrainedFieldPosition *pos = ucfpos_open(&err);
  ucfpos_constrainCategory(pos, category, &err);
  if (U_FAILURE(err)) {
    if (pos) ucfpos_close(pos);
    tsi_icu_failed(err);
  }
  TsiSpans spans;
  tsi_spans_open(&spans);
  while (ufmtval_nextPosition(v, pos, &err) && U_SUCCESS(err)) {
    int32_t from = 0, to = 0;
    ucfpos_getIndexes(pos, &from, &to, &err);
    if (U_FAILURE(err)) break;
    tsi_span(&spans, from, to, name(ucfpos_getField(pos, &err), value));
  }
  ucfpos_close(pos);
  if (U_FAILURE(err)) {
    tsi_spans_close(&spans);
    tsi_icu_failed(err);
  }
  TsArray *out = tsi_flatten_parts(text, len, &spans, ops);
  tsi_spans_close(&spans);
  return out;
}

// ------------------------------------------------------------- number format

struct TsNumberFormat {
  int32_t rc;
  int32_t kind;
  /// Whether this object owns the formatter. One built from a locale and a
  /// skeleton the compiler could see is shared through a slot and outlives
  /// every object that names it, so closing it here would close it for the
  /// next one.
  int32_t owned;
  UNumberFormatter *fmt;
  /// Reused rather than opened per call: `unumf_openResult` is a malloc and
  /// `unumf_closeResult` a free, and `format` is the loop body.
  UFormattedNumber *result;
  /// The range formatter, opened on the first `formatRange` and not before:
  /// most programs never write one, and it is a second `unumrf_open` over the
  /// same skeleton.
  UNumberRangeFormatter *range;
  UFormattedNumberRange *range_result;
  /// What the range formatter is opened from, which `unumf` has no way to
  /// answer once it holds one. Two counted pointers rather than a copy of the
  /// text, so a construction pays two increments for a member it may never
  /// reach.
  TsString *skeleton;
  TsString *keywords;
  double low;
  double high;
  TsiLocale locale;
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
  if (f->result) unumf_closeResult(f->result);
  if (f->range_result) unumrf_closeResult(f->range_result);
  if (f->range) unumrf_close(f->range);
  if (f->skeleton) ts_str_drop(f->skeleton);
  if (f->keywords) ts_str_drop(f->keywords);
  if (f->owned && f->fmt) unumf_close(f->fmt);
  ts_free(f, (int64_t)sizeof(TsNumberFormat));
}

TS_ELEM_OPS(ts_elem_number_format, void, ts_intl_number_dup, ts_intl_number_drop);

/// `new Intl.NumberFormat(locales, options)`, where the options have already
/// become one skeleton string at compile time.
///
/// That is the whole of what this type exists for. Node negotiates the locale,
/// resolves the options against what the data has and builds the state on
/// every construction, which is 3.3 microseconds against 0.21 to format with
/// the result; here the skeleton is a constant the emitter wrote.
/// The precision stem a currency amount needs when the call wrote one bound
/// and not the other.
///
/// The other bound is the currency's own count, which yen writes as nought
/// and dinar as three: the specification raises an unwritten maximum to meet
/// the minimum and lowers an unwritten minimum to meet the maximum, and the
/// count itself is `ucurr_getDefaultFractionDigits`. That table is ICU's, so
/// the compiler leaves this stem off and it is finished here, once, behind the
/// slot.
static int32_t tsi_currency_precision(
  const UChar *skel, int32_t n, double low, double high, UChar *out, int32_t cap
) {
  // Exactly one written is the case the compiler left open. Neither written
  // is the currency's own count, which ICU applies without being told, and
  // both written is a stem the compiler already emitted.
  if ((low < 0) == (high < 0)) return 0;
  // The code sits in the `currency/XXX` stem the compiler wrote.
  int32_t at = -1;
  for (int32_t i = 0; i + 12 <= n; i++) {
    if (skel[i] == 'c' && skel[i + 8] == '/' && skel[i + 1] == 'u' && skel[i + 2] == 'r') {
      at = i + 9;
      break;
    }
  }
  if (at < 0) return 0;
  UChar code[4] = { skel[at], skel[at + 1], skel[at + 2], 0 };
  UErrorCode err = U_ZERO_ERROR;
  int32_t digits = ucurr_getDefaultFractionDigits(code, &err);
  if (U_FAILURE(err)) digits = 2;
  int32_t min = low >= 0 ? (int32_t)low : (digits < (int32_t)high ? digits : (int32_t)high);
  int32_t max = high >= 0 ? (int32_t)high : (digits > min ? digits : min);
  int32_t k = 0;
  if (k < cap) out[k++] = ' ';
  if (k < cap) out[k++] = '.';
  for (int32_t i = 0; i < min && k < cap; i++) out[k++] = '0';
  for (int32_t i = min; i < max && k < cap; i++) out[k++] = '#';
  return k;
}

static UNumberFormatter *tsi_number_open(
  TsString *tag, TsString *skeleton, TsString *keywords, double low, double high,
  TsiLocale *loc
) {
  UChar skel[288];
  int32_t n = tsi_to_utf16(skeleton, skel, 256);
  n += tsi_currency_precision(skel, n, low, high, skel + n, 288 - n);
  tsi_locale_of(tag, TSI_PATH_NUMBER, loc);
  // `numberingSystem` is an option as well as a locale keyword, and the
  // identifier is where ICU takes either. `loc` keeps the locale as it was
  // asked for, which is what `resolvedOptions().locale` answers.
  char id[ULOC_FULLNAME_CAPACITY];
  tsi_apply_keywords(id, sizeof id, loc->id, keywords);
  UErrorCode err = U_ZERO_ERROR;
  UNumberFormatter *fmt = unumf_openForSkeletonAndLocale(skel, n, id, &err);
  if (U_FAILURE(err)) tsi_skeleton_failed(err, skel, n);
  return fmt;
}

/// The formatter for a locale and a skeleton the compiler could see, opened
/// once for the whole program.
///
/// This is what a whole-program compiler has and a JIT does not. Any string
/// can reach `new Intl.NumberFormat(x)` in node, so node negotiates the
/// locale, resolves the options and builds the state on every construction:
/// 6.9 microseconds against 0.2 to format with the result. Here the locale and
/// the options were written at the call, so the answer is the same object
/// every time and the slot is where it lives. A tag read out of a request
/// header gets no slot and is opened per call, as node's is.
/// The number formatters a program opened on a locale the compiler could not
/// see, which is the same table the date half keeps and for the same reason:
/// a slot needs a written locale and a tag out of a request header has none.
/// `unumf_openForSkeletonAndLocale` is 6 microseconds against 0.2 to format
/// with the result.
#define TSI_NUMBER_CACHE 8

typedef struct {
  char key[384];
  UNumberFormatter *fmt;
  TsiLocale loc;
} TsiNumberEntry;

static _Thread_local TsiNumberEntry tsi_number_cache[TSI_NUMBER_CACHE];
static _Thread_local int32_t tsi_number_cached;

static UNumberFormatter *tsi_number_kept(TsString *tag, TsString *skeleton,
                                         TsString *keywords, double low, double high,
                                         TsiLocale *loc, int *owned) {
  *owned = 0;
  TsiLocale asked;
  tsi_locale_of(tag, TSI_PATH_NUMBER, &asked);
  char key[384];
  snprintf(key, sizeof key, "%s\x01%s\x01%s\x01%d\x01%d", asked.id,
           skeleton ? tsi_cstr(skeleton) : "", keywords ? tsi_cstr(keywords) : "",
           (int)low, (int)high);
  for (int32_t i = 0; i < tsi_number_cached; i++) {
    if (strcmp(tsi_number_cache[i].key, key) != 0) continue;
    *loc = tsi_number_cache[i].loc;
    return tsi_number_cache[i].fmt;
  }
  UNumberFormatter *fmt = tsi_number_open(tag, skeleton, keywords, low, high, loc);
  if (tsi_number_cached >= TSI_NUMBER_CACHE) {
    *owned = 1;
    return fmt;
  }
  snprintf(tsi_number_cache[tsi_number_cached].key, sizeof tsi_number_cache[0].key,
           "%s", key);
  tsi_number_cache[tsi_number_cached].fmt = fmt;
  tsi_number_cache[tsi_number_cached].loc = *loc;
  tsi_number_cached++;
  return fmt;
}

static UNumberFormatter *tsi_number_shared(
  UNumberFormatter **slot, TsString *tag, TsString *skeleton, TsString *keywords,
  double low, double high, TsiLocale *loc, int *owned
) {
  *owned = 0;
  if (!slot) return tsi_number_kept(tag, skeleton, keywords, low, high, loc, owned);
  if (*slot) {
    tsi_locale_of(tag, TSI_PATH_NUMBER, loc);
    return *slot;
  }
  UNumberFormatter *fmt = tsi_number_open(tag, skeleton, keywords, low, high, loc);
  *slot = fmt;
  return fmt;
}

TsNumberFormat *ts_intl_number_new(
  UNumberFormatter **slot, TsString *tag, TsString *skeleton, TsString *keywords,
  double low, double high
) {
  TsNumberFormat *f = ts_alloc((int64_t)sizeof(TsNumberFormat));
  memset(f, 0, sizeof *f);
  f->rc = 1;
  f->kind = TS_OBJ_NUMBER_FORMAT;
  int owned = 0;
  f->fmt = tsi_number_shared(slot, tag, skeleton, keywords, low, high, &f->locale, &owned);
  f->owned = owned;
  f->skeleton = skeleton;
  if (skeleton) ts_str_dup(skeleton);
  f->keywords = keywords;
  if (keywords) ts_str_dup(keywords);
  f->low = low;
  f->high = high;
  UErrorCode err = U_ZERO_ERROR;
  f->result = unumf_openResult(&err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return f;
}

TsString *ts_intl_number_locale(TsNumberFormat *f, TsString *numbering) {
  char id[ULOC_FULLNAME_CAPACITY * 2];
  tsi_asked_with(&f->locale, id, sizeof id);
  tsi_option_key(id, sizeof id, "numbers", numbering ? tsi_cstr(numbering) : NULL, 0);
  return tsi_resolved_tag(id, TSI_SURFACE_NUMBER);
}

/// The answers ICU gives about a locale that cannot change, kept.
///
/// `resolvedOptions` asks the same questions of the same locale on every call:
/// which numbering system it uses, which calendar it prefers and which
/// collation, and each is a resource walk or an enumeration. Node keeps the
/// answers on the object; this keeps them per locale, which is the same work
/// done once. Sixty-four entries per thread and none evicted.
#define TSI_ANSWERS 64

typedef struct {
  char key[128];
  char value[48];
} TsiAnswer;

static _Thread_local TsiAnswer tsi_answers[TSI_ANSWERS];
static _Thread_local int32_t tsi_answered;

static const char *tsi_recall(const char *key) {
  for (int32_t i = 0; i < tsi_answered; i++) {
    if (strcmp(tsi_answers[i].key, key) == 0) return tsi_answers[i].value;
  }
  return NULL;
}

static void tsi_remember(const char *key, const char *value) {
  // A key too long to hold is not held, rather than held truncated: two
  // identifiers that agree for the first hundred and twenty-eight bytes would
  // otherwise answer each other's question.
  if (tsi_answered >= TSI_ANSWERS) return;
  if (strlen(key) >= sizeof tsi_answers[0].key) return;
  if (strlen(value) >= sizeof tsi_answers[0].value) return;
  snprintf(tsi_answers[tsi_answered].key, sizeof tsi_answers[0].key, "%s", key);
  snprintf(tsi_answers[tsi_answered].value, sizeof tsi_answers[0].value, "%s", value);
  tsi_answered++;
}

/// The numbering system a locale resolves to, which is the locale's own where
/// nothing named one: `ar-EG` is `arab` and `en-US` is `latn`, and neither
/// wrote a keyword.
static TsString *tsi_numbering_of(const char *id) {
  char key[192];
  snprintf(key, sizeof key, "nu\x01%s", id);
  const char *had = tsi_recall(key);
  if (had) return ts_str_new_lit(had);
  UErrorCode err = U_ZERO_ERROR;
  UNumberingSystem *ns = unumsys_open(id, &err);
  const char *name = U_SUCCESS(err) && ns ? unumsys_getName(ns) : NULL;
  const char *answer = name ? name : "latn";
  tsi_remember(key, answer);
  TsString *out = ts_str_new_lit(answer);
  if (ns) unumsys_close(ns);
  return out;
}

/// The calendar or the collation a locale prefers, which is the first value
/// `ucal` or `ucol` lists for it. Written into the caller's buffer, because a
/// table with no room left still has to answer.
static void tsi_preferred(const char *key, const char *base, const char *fallback,
                          char *out, int32_t cap) {
  char at[128];
  snprintf(at, sizeof at, "%s\x01%s", key, base);
  const char *had = tsi_recall(at);
  if (had) {
    snprintf(out, (size_t)cap, "%s", had);
    return;
  }
  UErrorCode err = U_ZERO_ERROR;
  UEnumeration *values = strcmp(key, "calendar") == 0
    ? ucal_getKeywordValuesForLocale("calendar", base, true, &err)
    : ucol_getKeywordValuesForLocale("collation", base, true, &err);
  const char *first = values ? uenum_next(values, NULL, &err) : NULL;
  snprintf(out, (size_t)cap, "%s", U_SUCCESS(err) && first ? first : fallback);
  if (values) uenum_close(values);
  tsi_remember(at, out);
}

TsString *ts_intl_number_numbering(TsNumberFormat *f, TsString *written) {
  char id[ULOC_FULLNAME_CAPACITY];
  char kv[64];
  snprintf(kv, sizeof kv, "numbers=%s", written ? tsi_cstr(written) : "");
  TsString *keywords = written && ts_str_bytes(written) > 0 ? ts_str_new_lit(kv) : NULL;
  tsi_apply_keywords(id, sizeof id, f->locale.id, keywords);
  if (keywords) ts_str_drop(keywords);
  return tsi_numbering_of(id);
}

/// A currency's own fraction digits, finished the way the standard finishes
/// them: an unwritten maximum rises to meet the minimum and an unwritten
/// minimum falls to meet the maximum, and the default either falls back to is
/// the currency's, which yen writes as nought and dinar as three.
double ts_intl_fraction_digits(void *unused, TsString *code, double low, double high,
                               double want_max) {
  (void)unused;
  UErrorCode err = U_ZERO_ERROR;
  UChar iso[8];
  int32_t n = tsi_to_utf16(code, iso, 7);
  iso[n] = 0;
  int32_t digits = n > 0 ? ucurr_getDefaultFractionDigits(iso, &err) : 2;
  if (U_FAILURE(err)) digits = 2;
  double base = (double)digits;
  double min = low >= 0 ? low : (high >= 0 && high < base ? high : base);
  double max = high >= 0 ? high : (base > min ? base : min);
  return want_max > 0 ? max : min;
}

/// One formatted number, read out of ICU's own buffer rather than copied into
/// one first: `unumf_resultToString` copies, and the value ICU keeps is a
/// pointer this can convert straight from.
static TsString *tsi_number_write(UNumberFormatter *fmt, UFormattedNumber *r, double value) {
  UErrorCode err = U_ZERO_ERROR;
  unumf_formatDouble(fmt, value, r, &err);
  const UFormattedValue *v = unumf_resultAsValue(r, &err);
  int32_t n = 0;
  const UChar *out = ufmtval_getString(v, &n, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return tsi_from_utf16(out, n);
}

TsString *ts_intl_number_format(TsNumberFormat *f, double value) {
  return tsi_number_write(f->fmt, f->result, value);
}

/// Which of node's part names an ICU number field is.
///
/// Three of them are the value's rather than the field's. A sign is a minus or
/// a plus by what was formatted and not by what was written, which is what
/// makes `signDisplay: "always"` of NaN a `plusSign`; and the integer field is
/// where `NaN` and `∞` land, which node reports under names of their own.
static const char *tsi_number_field(int32_t field, double value) {
  switch (field) {
    case UNUM_INTEGER_FIELD:
      if (isnan(value)) return "nan";
      if (isinf(value)) return "infinity";
      return "integer";
    case UNUM_FRACTION_FIELD: return "fraction";
    case UNUM_DECIMAL_SEPARATOR_FIELD: return "decimal";
    case UNUM_EXPONENT_SYMBOL_FIELD: return "exponentSeparator";
    // ICU writes no sign on a positive exponent, so the only one that reaches
    // here is the minus.
    case UNUM_EXPONENT_SIGN_FIELD: return "exponentMinusSign";
    case UNUM_EXPONENT_FIELD: return "exponentInteger";
    case UNUM_GROUPING_SEPARATOR_FIELD: return "group";
    case UNUM_CURRENCY_FIELD: return "currency";
    case UNUM_PERCENT_FIELD: return "percentSign";
    case UNUM_SIGN_FIELD:
      // A negative zero writes its sign, so `value < 0` is not the question.
      return (value < 0 || (value == 0 && signbit(value))) ? "minusSign" : "plusSign";
    case UNUM_MEASURE_UNIT_FIELD: return "unit";
    case UNUM_COMPACT_FIELD: return "compact";
    case UNUM_APPROXIMATELY_SIGN_FIELD: return "approximatelySign";
    // `UNUM_PERMILL_FIELD` is the one ECMA-402 has no style for, so nothing a
    // program can write reaches it.
    default: return "literal";
  }
}

/// The same where the style is `unit`, which renames one field.
///
/// `{ style: "unit", unit: "percent" }` writes the same `%` a percent style
/// does and ICU reports it under the same field, but a part is named for the
/// style that asked for it: node writes `unit` here and keeps `percentSign`
/// for the style of that name. Nothing else moves, a measure unit already
/// having a field of its own.
static const char *tsi_number_field_unit(int32_t field, double value) {
  if (field == UNUM_PERCENT_FIELD) return "unit";
  return tsi_number_field(field, value);
}

/// Which of the two a format's parts are named by, which is the style the
/// skeleton was built from. `unit/` is the stem that style writes and it is
/// the first one, so this reads back what the compiler already decided rather
/// than reading the option bag a second time.
static const char *(*tsi_number_namer(TsNumberFormat *f))(int32_t, double) {
  if (f->skeleton && strncmp(tsi_cstr(f->skeleton), "unit/", 5) == 0) {
    return tsi_number_field_unit;
  }
  return tsi_number_field;
}

/// The range formatter, opened on the first `formatRange` and kept.
///
/// ICU's own, over the same skeleton the plain formatter was built from: what
/// a range collapses and how it writes two numbers that turn out to be equal
/// are rules with a hundred locales behind them, and `~5` for `formatRange(5,
/// 5)` is one of them.
static UNumberRangeFormatter *tsi_number_range(TsNumberFormat *f) {
  if (f->range) return f->range;
  UChar skel[288];
  int32_t n = tsi_to_utf16(f->skeleton, skel, 256);
  n += tsi_currency_precision(skel, n, f->low, f->high, skel + n, 288 - n);
  char id[ULOC_FULLNAME_CAPACITY];
  tsi_apply_keywords(id, sizeof id, f->locale.id, f->keywords);
  UErrorCode err = U_ZERO_ERROR;
  f->range = unumrf_openForSkeletonWithCollapseAndIdentityFallback(
    skel, n, UNUM_RANGE_COLLAPSE_AUTO, UNUM_IDENTITY_FALLBACK_APPROXIMATELY, id, NULL,
    &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  f->range_result = unumrf_openResult(&err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return f->range;
}

static const UFormattedValue *tsi_number_range_value(TsNumberFormat *f, double from,
                                                     double to) {
  UNumberRangeFormatter *range = tsi_number_range(f);
  UErrorCode err = U_ZERO_ERROR;
  unumrf_formatDoubleRange(range, from, to, f->range_result, &err);
  const UFormattedValue *v = unumrf_resultAsValue(f->range_result, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return v;
}

TsString *ts_intl_number_format_range(TsNumberFormat *f, double from, double to) {
  const UFormattedValue *v = tsi_number_range_value(f, from, to);
  UErrorCode err = U_ZERO_ERROR;
  int32_t n = 0;
  const UChar *out = ufmtval_getString(v, &n, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return tsi_from_utf16(out, n);
}

/// Which half of a range each of its two spans is, trimmed to the text that
/// actually belongs to a number.
///
/// ICU's spans reach over the invisible marks a right-to-left locale writes
/// around a number, and node's do not: `ar-EG` puts U+061C at the end of the
/// first half and node reports it beside the separator, as `shared`. So the
/// bounds are pulled in to the outermost position a field covers.
typedef struct {
  int32_t from[2];
  int32_t to[2];
} TsiRangeSides;

static void tsi_range_sides(const UFormattedValue *v, const TsiSpans *spans,
                            TsiRangeSides *out) {
  for (int i = 0; i < 2; i++) {
    out->from[i] = 0;
    out->to[i] = 0;
  }
  UErrorCode err = U_ZERO_ERROR;
  UConstrainedFieldPosition *pos = ucfpos_open(&err);
  ucfpos_constrainCategory(pos, UFIELD_CATEGORY_NUMBER_RANGE_SPAN, &err);
  while (U_SUCCESS(err) && ufmtval_nextPosition(v, pos, &err)) {
    int32_t from = 0, to = 0;
    ucfpos_getIndexes(pos, &from, &to, &err);
    if (U_FAILURE(err)) break;
    int which = ucfpos_getField(pos, &err) == 0 ? 0 : 1;
    // Only the edge facing the separator. `ar-EG` opens the whole range with
    // U+061C and node reports that one as the first half's, where the one
    // between the two halves is `shared`.
    if (which == 0) {
      while (to > from && tsi_owner(spans, to - 1) < 0) to--;
    } else {
      while (from < to && tsi_owner(spans, from) < 0) from++;
    }
    out->from[which] = from;
    out->to[which] = to;
  }
  if (pos) ucfpos_close(pos);
}

static const char *tsi_side_at(const TsiRangeSides *sides, int32_t at) {
  if (at >= sides->from[0] && at < sides->to[0]) return "startRange";
  if (at >= sides->from[1] && at < sides->to[1]) return "endRange";
  return "shared";
}

/// The same question of ICU's raw spans, which is what the affix walk needs:
/// it is matching text rather than deciding what a piece belongs to.
static const char *tsi_range_source(const UFormattedValue *v, int32_t at) {
  UErrorCode err = U_ZERO_ERROR;
  UConstrainedFieldPosition *pos = ucfpos_open(&err);
  ucfpos_constrainCategory(pos, UFIELD_CATEGORY_NUMBER_RANGE_SPAN, &err);
  const char *out = "shared";
  while (U_SUCCESS(err) && ufmtval_nextPosition(v, pos, &err)) {
    int32_t from = 0, to = 0;
    ucfpos_getIndexes(pos, &from, &to, &err);
    if (U_FAILURE(err) || at < from || at >= to) continue;
    out = ucfpos_getField(pos, &err) == 0 ? "startRange" : "endRange";
    break;
  }
  if (pos) ucfpos_close(pos);
  return out;
}

/// The fields of one half of a range, laid over the span it occupies.
///
/// The span's text is that half formatted on its own wherever the locale did
/// not collapse the two affixes into one, and where it did there is nothing
/// inside the span but the digits ICU already named.
static void tsi_range_affixes(TsNumberFormat *f, const UFormattedValue *v,
                              TsiSpans *spans, const UChar *text, double from,
                              double to) {
  UErrorCode err = U_ZERO_ERROR;
  UConstrainedFieldPosition *pos = ucfpos_open(&err);
  ucfpos_constrainCategory(pos, UFIELD_CATEGORY_NUMBER_RANGE_SPAN, &err);
  while (U_SUCCESS(err) && ufmtval_nextPosition(v, pos, &err)) {
    int32_t begin = 0, end = 0;
    ucfpos_getIndexes(pos, &begin, &end, &err);
    if (U_FAILURE(err)) break;
    double side = ucfpos_getField(pos, &err) == 0 ? from : to;
    UErrorCode one = U_ZERO_ERROR;
    unumf_formatDouble(f->fmt, side, f->result, &one);
    const UFormattedValue *alone = unumf_resultAsValue(f->result, &one);
    int32_t len = 0;
    const UChar *lone = U_SUCCESS(one) ? ufmtval_getString(alone, &len, &one) : NULL;
    // Where the span's text sits inside the single format. The two are equal
    // where the locale wrote both affixes, and the span is the shorter of the
    // two where it wrote one: `摂氏 -1 ～ 1 度` writes the unit once and its
    // start span is `-1`, which is at offset 3 of `摂氏 -1 度`.
    int32_t width = end - begin;
    int32_t at = -1;
    for (int32_t k = 0; k + width <= len && at < 0; k++) {
      if (u_strncmp(lone + k, text + begin, width) == 0) at = k;
    }
    if (at < 0) continue;
    UConstrainedFieldPosition *inner = ucfpos_open(&one);
    ucfpos_constrainCategory(inner, UFIELD_CATEGORY_NUMBER, &one);
    while (U_SUCCESS(one) && ufmtval_nextPosition(alone, inner, &one)) {
      int32_t a = 0, b = 0;
      ucfpos_getIndexes(inner, &a, &b, &one);
      if (U_FAILURE(one)) break;
      if (a < at || b > at + width) continue;
      tsi_span(spans, begin + a - at, begin + b - at,
               tsi_number_namer(f)(ucfpos_getField(inner, &one), side));
    }
    ucfpos_close(inner);
  }
  if (pos) ucfpos_close(pos);
}

TsArray *ts_intl_number_range_parts(TsNumberFormat *f, double from, double to,
                                    const TsElemOps *ops) {
  const UFormattedValue *v = tsi_number_range_value(f, from, to);
  UErrorCode err = U_ZERO_ERROR;
  int32_t len = 0;
  const UChar *text = ufmtval_getString(v, &len, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  TsiSpans spans;
  tsi_spans_open(&spans);
  UConstrainedFieldPosition *pos = ucfpos_open(&err);
  ucfpos_constrainCategory(pos, UFIELD_CATEGORY_NUMBER, &err);
  if (U_FAILURE(err)) {
    if (pos) ucfpos_close(pos);
    tsi_spans_close(&spans);
    tsi_icu_failed(err);
  }
  // What a range reports of the text *inside* a span is the digits and little
  // else: `$3.00 – $5.00` names the `3`, the `.` and the `00` and not the
  // `$`, no range names a sign at all, and `ja-JP` names the first half's
  // currency and not the second's. So each half is formatted on its own
  // first and its fields are laid over the span, and what ICU reports of the
  // range fills in around them.
  tsi_range_affixes(f, v, &spans, text, from, to);
  // The value's own sign decides `minusSign` against `plusSign`, and a range
  // has two: the piece is the start's where it sits in the start's span.
  while (ufmtval_nextPosition(v, pos, &err) && U_SUCCESS(err)) {
    int32_t begin = 0, end = 0;
    ucfpos_getIndexes(pos, &begin, &end, &err);
    if (U_FAILURE(err)) break;
    if (tsi_owner(&spans, begin) >= 0) continue;
    const char *side = tsi_range_source(v, begin);
    double which = strcmp(side, "endRange") == 0 ? to : from;
    tsi_span(&spans, begin, end, tsi_number_namer(f)(ucfpos_getField(pos, &err), which));
  }
  ucfpos_close(pos);
  TsiRangeSides sides;
  tsi_range_sides(v, &spans, &sides);
  TsArray *out = ts_array_new(tsi_elem_width(ops), 0, ops);
  int32_t at = 0;
  while (at < len) {
    int32_t owner = tsi_owner(&spans, at);
    const char *side = tsi_side_at(&sides, at);
    int32_t stop = at + 1;
    while (stop < len && tsi_owner(&spans, stop) == owner
           && strcmp(tsi_side_at(&sides, stop), side) == 0) {
      stop++;
    }
    TsRecIntlRangePart *r = ts_alloc((int64_t)sizeof(TsRecIntlRangePart));
    r->type = ts_str_new_lit(owner < 0 ? "literal" : spans.at[owner].type);
    r->value = tsi_from_utf16(text + at, stop - at);
    r->source = ts_str_new_lit(side);
    void *p = r;
    ts_store_ptr(ts_array_push_slot(out), p);
    at = stop;
  }
  tsi_spans_close(&spans);
  return out;
}

TsArray *ts_intl_number_parts(TsNumberFormat *f, double value, const TsElemOps *ops) {
  UErrorCode err = U_ZERO_ERROR;
  unumf_formatDouble(f->fmt, value, f->result, &err);
  const UFormattedValue *v = unumf_resultAsValue(f->result, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return tsi_value_parts(v, UFIELD_CATEGORY_NUMBER, tsi_number_namer(f), value, ops);
}

/// `(1234.5).toLocaleString(locales, options)`, which is one construction and
/// one format and no object left over.
TsString *ts_intl_number_once(
  UNumberFormatter **slot, double value, TsString *tag, TsString *skeleton,
  TsString *keywords, double low, double high
) {
  TsiLocale loc;
  int owned = 0;
  UNumberFormatter *fmt =
    tsi_number_shared(slot, tag, skeleton, keywords, low, high, &loc, &owned);
  // The result travels with the slot too, for the same reason: a
  // `toLocaleString` in a loop was a malloc and a free per iteration.
  static UFormattedNumber *shared;
  UErrorCode err = U_ZERO_ERROR;
  UFormattedNumber *r = slot ? shared : NULL;
  if (!r) {
    r = unumf_openResult(&err);
    if (U_FAILURE(err)) tsi_icu_failed(err);
    if (slot) shared = r;
  }
  TsString *out = tsi_number_write(fmt, r, value);
  if (!slot) unumf_closeResult(r);
  if (owned) unumf_close(fmt);
  return out;
}

TsString *ts_intl_decimal_once(
  UNumberFormatter **slot, TsString *decimal, TsString *tag, TsString *skeleton,
  TsString *keywords, double low, double high
) {
  TsiLocale loc;
  int owned = 0;
  UNumberFormatter *fmt =
    tsi_number_shared(slot, tag, skeleton, keywords, low, high, &loc, &owned);
  static UFormattedNumber *shared;
  UErrorCode err = U_ZERO_ERROR;
  UFormattedNumber *r = slot ? shared : NULL;
  if (!r) {
    r = unumf_openResult(&err);
    if (U_FAILURE(err)) tsi_icu_failed(err);
    if (slot) shared = r;
  }
  const char *bytes = decimal ? tsi_bytes(decimal) : "0";
  int32_t len = decimal ? (int32_t)decimal->len : 1;
  unumf_formatDecimal(fmt, bytes, len, r, &err);
  const UFormattedValue *v = unumf_resultAsValue(r, &err);
  int32_t n = 0;
  const UChar *ustr = ufmtval_getString(v, &n, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  TsString *out = tsi_from_utf16(ustr, n);
  if (!slot) unumf_closeResult(r);
  if (owned) unumf_close(fmt);
  return out;
}

// --------------------------------------------------------------- list format

struct TsListFormat {
  int32_t rc;
  int32_t kind;
  UListFormatter *fmt;
  /// Reused rather than opened per call, as the number formatter's is.
  UFormattedList *result;
  TsiLocale locale;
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
  if (f->result) ulistfmt_closeResult(f->result);
  if (f->fmt) ulistfmt_close(f->fmt);
  ts_free(f, (int64_t)sizeof(TsListFormat));
}

TS_ELEM_OPS(ts_elem_list_format, void, ts_intl_list_dup, ts_intl_list_drop);

/// `new Intl.ListFormat(locales, { type, style })`. Both options are constants
/// the caller folded, as everywhere else here.
TsListFormat *ts_intl_list_new(TsString *tag, double type, double style) {
  static const UListFormatterType TYPES[3] = {
    ULISTFMT_TYPE_AND, ULISTFMT_TYPE_OR, ULISTFMT_TYPE_UNITS,
  };
  static const UListFormatterWidth WIDTHS[3] = {
    ULISTFMT_WIDTH_WIDE, ULISTFMT_WIDTH_SHORT, ULISTFMT_WIDTH_NARROW,
  };
  TsiLocale locale;
  tsi_open_locale(tag, TSI_PATH_LIST, &locale);
  TsListFormat *f = ts_alloc((int64_t)sizeof(TsListFormat));
  memset(f, 0, sizeof *f);
  f->rc = 1;
  f->kind = TS_OBJ_LIST_FORMAT;
  f->locale = locale;
  UErrorCode err = U_ZERO_ERROR;
  f->fmt = ulistfmt_openForType(f->locale.id, TYPES[(int)type], WIDTHS[(int)style], &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  f->result = ulistfmt_openResult(&err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return f;
}

TsString *ts_intl_list_locale(TsListFormat *f) {
  return tsi_resolved_tag(f->locale.id, TSI_SURFACE_LIST);
}

/// `format(["a", "b", "c"])`. An empty list is the empty string and a list of
/// one is that one item, both of which the standard says out loud.
/// The list formatted into the formatter's own result, which is what both
/// `format` and `formatToParts` read.
///
/// The result owns its copy of the text, so the scratch this builds is freed
/// before the value is handed back.
static const UFormattedValue *tsi_list_value(TsListFormat *f, TsArray *items) {
  int64_t n = items ? items->len : 0;
  TsString **at = items ? (TsString **)(void *)items->data : NULL;
  // ICU takes the items as UTF-16, so they go into one scratch buffer rather
  // than one allocation each, and the pointers into it are what it is handed.
  // A list of four short items is then two allocations rather than nine, and
  // the stack answers for every list a program actually writes.
  UChar stack_text[512];
  const UChar *stack_ptr[16];
  int32_t stack_len[16];
  int64_t room = 0;
  for (int64_t i = 0; i < n; i++) room += at[i]->len + 1;
  int heap = room > (int64_t)(sizeof stack_text / sizeof(UChar)) || n > 16;
  UChar *text = heap ? ts_alloc((int64_t)sizeof(UChar) * room) : stack_text;
  const UChar **parts = heap ? ts_alloc((int64_t)sizeof(UChar *) * n) : stack_ptr;
  int32_t *lens = heap ? ts_alloc((int64_t)sizeof(int32_t) * n) : stack_len;
  int32_t used = 0;
  for (int64_t i = 0; i < n; i++) {
    const int32_t wrote = tsi_units_of(tsi_bytes(at[i]), at[i]->len, text + used, (int32_t)(room - used));
    parts[i] = text + used;
    lens[i] = wrote;
    used += wrote + 1;
  }
  UErrorCode err = U_ZERO_ERROR;
  ulistfmt_formatStringsToResult(f->fmt, parts, lens, (int32_t)n, f->result, &err);
  const UFormattedValue *v = ulistfmt_resultAsValue(f->result, &err);
  if (heap) {
    ts_free(text, (int64_t)sizeof(UChar) * room);
    ts_free((void *)parts, (int64_t)sizeof(UChar *) * n);
    ts_free(lens, (int64_t)sizeof(int32_t) * n);
  }
  return U_SUCCESS(err) ? v : NULL;
}

TsString *ts_intl_list_format(TsListFormat *f, TsArray *items) {
  int64_t n = items ? items->len : 0;
  TsString **at = items ? (TsString **)(void *)items->data : NULL;
  if (n == 0) return ts_str_new_lit("");
  if (n == 1) {
    ts_str_dup(at[0]);
    return at[0];
  }
  const UFormattedValue *v = tsi_list_value(f, items);
  if (!v) return ts_str_new_lit("");
  UErrorCode err = U_ZERO_ERROR;
  int32_t out_len = 0;
  const UChar *out = ufmtval_getString(v, &out_len, &err);
  return U_SUCCESS(err) ? tsi_from_utf16(out, out_len) : ts_str_new_lit("");
}

/// ICU's two list fields under node's names for them. A list covers its whole
/// string with these, so the gap the shared walk fills never comes up here.
static const char *tsi_list_field(int32_t field, double unused) {
  (void)unused;
  return field == ULISTFMT_ELEMENT_FIELD ? "element" : "literal";
}

TsArray *ts_intl_list_parts(TsListFormat *f, TsArray *items, const TsElemOps *ops) {
  const UFormattedValue *v = tsi_list_value(f, items);
  if (!v) return ts_array_new(tsi_elem_width(ops), 0, ops);
  return tsi_value_parts(v, UFIELD_CATEGORY_LIST, tsi_list_field, 0, ops);
}

// -------------------------------------------------------------- plural rules

struct TsPluralRules {
  int32_t rc;
  int32_t kind;
  int32_t owned;
  UPluralRules *rules;
  UFormattedNumber *result;
  /// The digit options, which decide the answer rather than only its shape:
  /// the category is the number's *as written*, so a minimum fraction digit
  /// moves English's 1 from `one` to `other`. ICU takes that as a formatted
  /// number rather than as a double, which is what `uplrules_selectFormatted`
  /// is for, and is why the six operands never have to be computed here.
  UNumberFormatter *fmt;
  /// The range formatter `selectRange` needs, opened on the first call: a
  /// category over two numbers is CLDR's plural *ranges* table rather than
  /// anything the two ends give.
  UNumberRangeFormatter *range;
  UFormattedNumberRange *range_result;
  TsString *skeleton;
  TsiLocale locale;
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
  if (p->result) unumf_closeResult(p->result);
  if (p->range_result) unumrf_closeResult(p->range_result);
  if (p->range) unumrf_close(p->range);
  if (p->skeleton) ts_str_drop(p->skeleton);
  if (p->rules) uplrules_close(p->rules);
  if (p->owned && p->fmt) unumf_close(p->fmt);
  ts_free(p, (int64_t)sizeof(TsPluralRules));
}

TS_ELEM_OPS(ts_elem_plural_rules, void, ts_intl_plural_dup, ts_intl_plural_drop);

TsPluralRules *ts_intl_plural_new(
  UNumberFormatter **slot, TsString *tag, double ordinal, TsString *skeleton
) {
  if (tag && ts_str_bytes(tag) > 0) tsi_check_tag(tag);
  TsPluralRules *p = ts_alloc((int64_t)sizeof(TsPluralRules));
  memset(p, 0, sizeof *p);
  p->rc = 1;
  p->kind = TS_OBJ_PLURAL_RULES;
  int owned = 0;
  p->fmt = tsi_number_shared(slot, tag, skeleton, NULL, -1, -1, &p->locale, &owned);
  p->owned = owned;
  p->skeleton = skeleton;
  if (skeleton) ts_str_dup(skeleton);
  // The rules are the resolved locale's and the number format inside them is
  // the tag's, which is what node does: `agq` has no plural rules of its own,
  // so `new Intl.PluralRules("agq").select(1)` is `one` there and `other`
  // under ICU's own fallback to root.
  TsiLocale rules;
  tsi_resolved_locale(p->locale.id, TSI_SURFACE_PLURAL, &rules);
  UErrorCode err = U_ZERO_ERROR;
  p->rules = uplrules_openForType(
    rules.id, (int)ordinal ? UPLURAL_TYPE_ORDINAL : UPLURAL_TYPE_CARDINAL, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  p->result = unumf_openResult(&err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return p;
}

TsString *ts_intl_plural_locale(TsPluralRules *p) {
  return tsi_resolved_tag(p->locale.id, TSI_SURFACE_PLURAL);
}

/// `select(n)`, which is the category of the number *as this locale's rules
/// would write it*.
///
/// The answer is one of six words, so it is one of six strings rather than a
/// fresh one per call: a `select` in a loop was an allocation and a free an
/// iteration for a string the program almost always only compares.
/// The plural categories a locale has, in CLDR's own order rather than
/// alphabetical: `ar` is zero, one, two, few, many, other, and node reports
/// that order. ICU's enumeration is not sorted, so the rank is here.
TsArray *ts_intl_plural_categories(TsPluralRules *p, const TsElemOps *ops) {
  static const char *const ORDER[6] = { "zero", "one", "two", "few", "many", "other" };
  int have[6] = { 0, 0, 0, 0, 0, 0 };
  UErrorCode err = U_ZERO_ERROR;
  UEnumeration *keywords = uplrules_getKeywords(p->rules, &err);
  if (U_SUCCESS(err) && keywords) {
    const char *one;
    while ((one = uenum_next(keywords, NULL, &err)) != NULL && U_SUCCESS(err)) {
      for (int i = 0; i < 6; i++) {
        if (strcmp(one, ORDER[i]) == 0) have[i] = 1;
      }
    }
  }
  if (keywords) uenum_close(keywords);
  TsArray *out = ts_array_new(tsi_elem_width(ops), 0, ops);
  for (int i = 0; i < 6; i++) {
    if (!have[i]) continue;
    TsString *name = ts_str_new_lit(ORDER[i]);
    ts_store_ptr(ts_array_push_slot(out), name);
  }
  return out;
}

/// `selectRange(a, b)`, whose answer is CLDR's plural *ranges* data: `1-2` is
/// `other` in English and `few` in Russian, and neither follows from the two
/// ends. ICU takes it as a formatted range, which is why the digit options
/// reach it the way they reach `select`.
TsString *ts_intl_plural_select_range(TsPluralRules *p, double from, double to) {
  if (!p->range) {
    UErrorCode open = U_ZERO_ERROR;
    UChar skel[288];
    int32_t n = tsi_to_utf16(p->skeleton, skel, 256);
    p->range = unumrf_openForSkeletonWithCollapseAndIdentityFallback(
      skel, n, UNUM_RANGE_COLLAPSE_AUTO, UNUM_IDENTITY_FALLBACK_APPROXIMATELY,
      p->locale.id, NULL, &open);
    if (U_FAILURE(open)) tsi_icu_failed(open);
    p->range_result = unumrf_openResult(&open);
    if (U_FAILURE(open)) tsi_icu_failed(open);
  }
  UErrorCode err = U_ZERO_ERROR;
  unumrf_formatDoubleRange(p->range, from, to, p->range_result, &err);
  UChar out[64];
  int32_t n = uplrules_selectForRange(p->rules, p->range_result, out, 64, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return tsi_from_utf16(out, n);
}

TsString *ts_intl_plural_select(TsPluralRules *p, double value) {
  static const char *const NAMES[6] = {
    "zero", "one", "two", "few", "many", "other",
  };
  static TsString *kept[6];
  UErrorCode err = U_ZERO_ERROR;
  unumf_formatDouble(p->fmt, value, p->result, &err);
  UChar out[16];
  int32_t n = uplrules_selectFormatted(p->rules, p->result, out, 16, &err);
  // The six words differ in their length and first letter taken together, so
  // that pair picks one without comparing any of them: `one` and `other` share
  // a letter and not a length, and nothing else shares either.
  int at = 5;
  if (U_SUCCESS(err) && n > 0) {
    switch ((int)out[0] * 8 + n) {
      case 'z' * 8 + 4: at = 0; break;
      case 'o' * 8 + 3: at = 1; break;
      case 't' * 8 + 3: at = 2; break;
      case 'f' * 8 + 3: at = 3; break;
      case 'm' * 8 + 4: at = 4; break;
      default: at = 5; break;
    }
  }
  if (!kept[at]) {
    kept[at] = ts_str_new_lit(NAMES[at]);
    kept[at]->rc = TS_RC_PERSISTENT;
  }
  return kept[at];
}

// ------------------------------------------------------------------ collator

/// `Intl.Collator`, which is `ucol_*`.
///
/// This is the surface a table read out of node could not have reached at all:
/// `Intl.Collator.prototype.compare` answers an ordering and never a weight,
/// so the sort keys behind it cannot be read back from the engine. Binding the
/// library is what makes it exist here.
struct TsCollator {
  int32_t rc;
  int32_t kind;
  UCollator *coll;
  TsiLocale locale;
};

void ts_intl_collator_dup(void *v) {
  TsCollator *c = v;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("dup of a Collator whose count is already negative", c);
  if (c->kind != TS_OBJ_COLLATOR)
    rc_fail("dup of a Collator with a corrupt kind, probably already freed", c);
#endif
  c->rc++;
}

void ts_intl_collator_drop(void *v) {
  TsCollator *c = v;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("drop of a Collator whose count is already negative", c);
  if (c->kind != TS_OBJ_COLLATOR)
    rc_fail("drop of a Collator with a corrupt kind, probably already freed", c);
#endif
  if (--c->rc > 0) return;
  if (c->coll) ucol_close(c->coll);
  ts_free(c, (int64_t)sizeof(TsCollator));
}

TS_ELEM_OPS(ts_elem_collator, void, ts_intl_collator_dup, ts_intl_collator_drop);

/// `new Intl.Collator(locales, options)`.
///
/// The three options ICU spells as locale keywords go on the identifier rather
/// than through `ucol_setAttribute`, because that is where the standard puts
/// them too: `de-DE-u-co-phonebk-kn-true` and `{ collation: "phonebk",
/// numeric: true }` are the same request, and a program may write either.
TsCollator *ts_intl_collator_new(TsString *tag, double usage, double sensitivity,
                                 double ignore_punct, double numeric,
                                 double case_first, TsString *collation) {
  TsiLocale locale;
  tsi_open_locale(tag, TSI_PATH_COLLATOR, &locale);
  TsCollator *c = ts_alloc((int64_t)sizeof(TsCollator));
  memset(c, 0, sizeof *c);
  c->rc = 1;
  c->kind = TS_OBJ_COLLATOR;
  c->locale = locale;
  // Only `collation` goes on the identifier, because only it selects a
  // different table: `de-DE-u-co-phonebk` is a collation ICU opens and
  // `numeric` and `caseFirst` are attributes of whichever one it opened.
  // `usage: "search"` is a collation of its own by the same rule, and a
  // written `collation` wins over it as the standard's order does.
  char id[ULOC_FULLNAME_CAPACITY * 2];
  const char *co = NULL;
  if (collation && ts_str_bytes(collation) > 0) {
    // BCP-47's `phonebk` is ICU's `phonebook`, as its `gregory` is ICU's
    // `gregorian`. An unconverted one is not an error: `ucol_open` takes the
    // locale and quietly gives back its default collation, which reads as the
    // option having done nothing.
    const char *legacy = uloc_toLegacyType("collation", tsi_cstr(collation));
    co = legacy ? legacy : tsi_cstr(collation);
  } else if ((int)usage == 1) {
    co = "search";
  }
  snprintf(id, sizeof id, "%s", c->locale.id);
  UErrorCode err = U_ZERO_ERROR;
  // Set rather than appended: the locale may already carry a `@collation=`
  // from its own tag, and `de@collation=phonebook@collation=search` is not an
  // identifier ICU reads.
  if (co) {
    uloc_setKeywordValue("collation", co, id, sizeof id, &err);
    if (U_FAILURE(err)) {
      err = U_ZERO_ERROR;
      snprintf(id, sizeof id, "%s", c->locale.id);
    }
  }
  c->coll = ucol_open(id, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  // Written `false` is not the same as nothing written, here as below: a `kn`
  // or `kf` keyword on the tag sets the attribute and `da` puts uppercase
  // first without either, so an option that says otherwise has to turn it off
  // rather than leave it alone. Both arrive as -1 for an option the call did
  // not write.
  if (numeric >= 0) {
    ucol_setAttribute(c->coll, UCOL_NUMERIC_COLLATION,
                      (int)numeric ? UCOL_ON : UCOL_OFF, &err);
  }
  if (case_first >= 0) {
    static const UColAttributeValue FIRST[3] = {
      UCOL_OFF, UCOL_UPPER_FIRST, UCOL_LOWER_FIRST,
    };
    ucol_setAttribute(c->coll, UCOL_CASE_FIRST, FIRST[(int)case_first], &err);
  }
  // Sensitivity is ICU's strength, plus the one case the two libraries spell
  // differently: `case` is a tertiary comparison with the accents turned off,
  // which no single strength says.
  static const UColAttributeValue STRENGTH[4] = {
    UCOL_PRIMARY, UCOL_SECONDARY, UCOL_PRIMARY, UCOL_TERTIARY,
  };
  ucol_setStrength(c->coll, STRENGTH[(int)sensitivity]);
  if ((int)sensitivity == 2) {
    ucol_setAttribute(c->coll, UCOL_CASE_LEVEL, UCOL_ON, &err);
  }
  if (ignore_punct >= 0) {
    ucol_setAttribute(c->coll, UCOL_ALTERNATE_HANDLING,
                      (int)ignore_punct ? UCOL_SHIFTED : UCOL_NON_IGNORABLE, &err);
  }
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return c;
}

/// The locale a collator settled on, carrying the collation the call asked
/// for: `new Intl.Collator("de-DE", { collation: "phonebk" })` is
/// `de-u-co-phonebk` in node, because the standard resolves the option through
/// the same `co` key a locale keyword would have written.
TsString *ts_intl_collator_locale(TsCollator *c, TsString *collation, TsString *numeric,
                                  TsString *case_first) {
  char id[ULOC_FULLNAME_CAPACITY * 2];
  tsi_asked_with(&c->locale, id, sizeof id);
  // The collation is the one key an option may *add* to the locale:
  // `new Intl.Collator("de", { collation: "phonebk" })` reports
  // `de-u-co-phonebk`, where `{ numeric: true }` and `{ caseFirst: "upper" }`
  // report the bare tag as a numbering system does.
  tsi_option_key(id, sizeof id, "collation", collation ? tsi_cstr(collation) : NULL, 1);
  tsi_option_key(id, sizeof id, "colnumeric", numeric ? tsi_cstr(numeric) : NULL, 0);
  tsi_option_key(id, sizeof id, "colcasefirst",
                 case_first ? tsi_cstr(case_first) : NULL, 0);
  return tsi_resolved_tag(id, TSI_SURFACE_COLLATOR);
}

/// `compare(a, b)`, which answers -1, 0 or 1 as node's does.
///
/// `ucol_strcollUTF8` rather than a conversion either side: a string here is
/// already UTF-8 and ICU compares that form directly, so sorting an array of
/// them allocates nothing at all.
/// The three ECMA-402 options ICU keeps as attributes, read back off the
/// collator rather than folded: `th` ignores punctuation without being asked,
/// and `numeric` and `caseFirst` reach a collator through the locale's `kn`
/// and `kf` keywords as well as through the option bag.
int32_t ts_intl_collator_shifted(TsCollator *c) {
  UErrorCode err = U_ZERO_ERROR;
  return ucol_getAttribute(c->coll, UCOL_ALTERNATE_HANDLING, &err) == UCOL_SHIFTED;
}

int32_t ts_intl_collator_numeric(TsCollator *c) {
  UErrorCode err = U_ZERO_ERROR;
  return ucol_getAttribute(c->coll, UCOL_NUMERIC_COLLATION, &err) == UCOL_ON;
}

TsString *ts_intl_collator_case_first(TsCollator *c) {
  UErrorCode err = U_ZERO_ERROR;
  switch (ucol_getAttribute(c->coll, UCOL_CASE_FIRST, &err)) {
    case UCOL_UPPER_FIRST: return ts_str_new_lit("upper");
    case UCOL_LOWER_FIRST: return ts_str_new_lit("lower");
    default: return ts_str_new_lit("false");
  }
}

/// Which collation a comparison uses, under BCP-47's name for it.
///
/// The option where the call wrote one the locale offers, then the locale's
/// own `co` keyword, then `default`. A value neither has is dropped rather
/// than reported, which is what node does with `en-u-co-bogus`.
TsString *ts_intl_collator_collation(TsCollator *c, TsString *written) {
  char base[ULOC_FULLNAME_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  uloc_getBaseName(c->locale.id, base, sizeof base, &err);
  if (U_FAILURE(err)) snprintf(base, sizeof base, "%s", c->locale.id);
  // The written option first, then the locale's own keyword, then the locale's
  // default. A written value the data does not have is skipped rather than
  // reported, and the tag's stands behind it: `de-DE-u-co-phonebk` with
  // `{ collation: "bogus" }` is `phonebk` in node.
  const char *legacy = NULL;
  char keyword[ULOC_KEYWORDS_CAPACITY];
  for (int pass = 0; pass < 2 && !legacy; pass++) {
    const char *want = NULL;
    if (pass == 0) {
      want = written && ts_str_bytes(written) > 0 ? tsi_cstr(written) : NULL;
    } else {
      err = U_ZERO_ERROR;
      int32_t n =
        uloc_getKeywordValue(c->locale.id, "collation", keyword, sizeof keyword, &err);
      if (U_SUCCESS(err) && n > 0) want = keyword;
    }
    if (!want) continue;
    const char *one = uloc_toLegacyType("collation", want);
    if (!one) one = want;
    if (tsi_keyword_ok("collation", one, base)) legacy = one;
  }
  // The locale's own default where the call named none it has, which is not
  // always `standard`: `zh` sorts by pinyin and node reports that.
  // `commonlyUsed` puts the default first, and `standard` is the one node
  // spells `default`.
  char preferred[48];
  if (!legacy) {
    tsi_preferred("collation", base, "standard", preferred, sizeof preferred);
    legacy = preferred;
  }
  if (strcmp(legacy, "standard") == 0) return ts_str_new_lit("default");
  const char *tag = uloc_toUnicodeLocaleType("collation", legacy);
  return ts_str_new_lit(tag ? tag : legacy);
}

double ts_intl_collator_compare(TsCollator *c, TsString *a, TsString *b) {
  UErrorCode err = U_ZERO_ERROR;
  UCollationResult r = ucol_strcollUTF8(
    c->coll, a ? tsi_cstr(a) : "", a ? (int32_t)ts_str_bytes(a) : 0,
    b ? tsi_cstr(b) : "", b ? (int32_t)ts_str_bytes(b) : 0, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return r == UCOL_LESS ? -1 : (r == UCOL_GREATER ? 1 : 0);
}

/// `a.localeCompare(b, locales, options)`. A call site whose locale is written
/// keeps its collator in `slot`; one reading its locale at run time has none,
/// and the thread keeps the last collator it made for those, keyed by what
/// made it, so a sort through a computed tag opens ICU once rather than per
/// comparison.
static _Thread_local TsCollator *tsi_compare_collator;
static _Thread_local double tsi_compare_key[5];
static _Thread_local char *tsi_compare_tag;
static _Thread_local char *tsi_compare_collation;

static bool tsi_same_text(const char *held, TsString *s) {
  if (!held || !s) return !held && !s;
  return strcmp(held, tsi_cstr(s)) == 0;
}

static char *tsi_copy_text(TsString *s) { return s ? strdup(tsi_cstr(s)) : NULL; }

double ts_intl_collator_once(TsCollator **slot, TsString *a, TsString *b, TsString *tag, double usage,
                             double sensitivity, double ignore_punct, double numeric, double case_first,
                             TsString *collation) {
  if (slot) {
    if (!*slot) *slot = ts_intl_collator_new(tag, usage, sensitivity, ignore_punct, numeric, case_first, collation);
    return ts_intl_collator_compare(*slot, a, b);
  }
  double key[5] = {usage, sensitivity, ignore_punct, numeric, case_first};
  if (!tsi_compare_collator || memcmp(key, tsi_compare_key, sizeof key) != 0 ||
      !tsi_same_text(tsi_compare_tag, tag) || !tsi_same_text(tsi_compare_collation, collation)) {
    TsCollator *made = ts_intl_collator_new(tag, usage, sensitivity, ignore_punct, numeric, case_first, collation);
    if (tsi_compare_collator) ts_intl_collator_drop(tsi_compare_collator);
    free(tsi_compare_tag);
    free(tsi_compare_collation);
    tsi_compare_collator = made;
    memcpy(tsi_compare_key, key, sizeof key);
    tsi_compare_tag = tsi_copy_text(tag);
    tsi_compare_collation = tsi_copy_text(collation);
  }
  return ts_intl_collator_compare(tsi_compare_collator, a, b);
}

// ------------------------------------------------------- relative time format

/// `Intl.RelativeTimeFormat`, which is `ureldatefmt_*`.
struct TsRelativeFormat {
  int32_t rc;
  int32_t kind;
  URelativeDateTimeFormatter *fmt;
  /// `numeric: "always"` is `ureldatefmt_formatNumeric` and `"auto"` is
  /// `ureldatefmt_format`, which are two entry points rather than an option:
  /// the second is what turns -1 day into `yesterday` where it has a word for
  /// it and falls back to the first where it does not.
  int32_t numeric;
  TsiLocale locale;
};

void ts_intl_reltime_dup(void *v) {
  TsRelativeFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("dup of a RelativeTimeFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_RELATIVE_FORMAT)
    rc_fail("dup of a RelativeTimeFormat with a corrupt kind, probably already freed", f);
#endif
  f->rc++;
}

void ts_intl_reltime_drop(void *v) {
  TsRelativeFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("drop of a RelativeTimeFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_RELATIVE_FORMAT)
    rc_fail("drop of a RelativeTimeFormat with a corrupt kind, probably already freed", f);
#endif
  if (--f->rc > 0) return;
  if (f->fmt) ureldatefmt_close(f->fmt);
  ts_free(f, (int64_t)sizeof(TsRelativeFormat));
}

TS_ELEM_OPS(ts_elem_relative_format, void, ts_intl_reltime_dup, ts_intl_reltime_drop);

TsRelativeFormat *ts_intl_reltime_new(TsString *tag, double numeric, double style) {
  static const UDateRelativeDateTimeFormatterStyle STYLES[3] = {
    UDAT_STYLE_LONG, UDAT_STYLE_SHORT, UDAT_STYLE_NARROW,
  };
  TsiLocale locale;
  tsi_locale_of(tag, TSI_PATH_RELATIVE, &locale);
  TsRelativeFormat *f = ts_alloc((int64_t)sizeof(TsRelativeFormat));
  memset(f, 0, sizeof *f);
  f->rc = 1;
  f->kind = TS_OBJ_RELATIVE_FORMAT;
  f->numeric = (int32_t)numeric;
  f->locale = locale;
  UErrorCode err = U_ZERO_ERROR;
  // The number format is handed over rather than left to ICU's own. ECMA-402
  // formats the count with a plain decimal format, which groups by the
  // locale's `minimumGroupingDigits`: `es` writes 1234 with no separator and
  // 12345 with one. What `ureldatefmt_open` builds for a null does group the
  // four-digit one, so `hace 1.234,5 años` was a divergence node does not
  // have. Adopted, so closing the formatter closes this too.
  UNumberFormat *nf = unum_open(UNUM_DECIMAL, NULL, 0, f->locale.id, NULL, &err);
  if (U_FAILURE(err)) {
    err = U_ZERO_ERROR;
    nf = NULL;
  }
  if (nf) {
    // The classic formatter's own default is one, where the skeleton path this
    // project's `Intl.NumberFormat` takes reads the locale's. `AUTO` is what
    // asks for the locale's here, which is the `useGrouping: "auto"` ECMA-402
    // gives a relative format.
    unum_setAttribute(nf, UNUM_MINIMUM_GROUPING_DIGITS,
                      UNUM_MINIMUM_GROUPING_DIGITS_AUTO);
  }
  f->fmt = ureldatefmt_open(f->locale.id, nf, STYLES[(int)style],
                            UDISPCTX_CAPITALIZATION_NONE, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return f;
}

TsString *ts_intl_reltime_locale(TsRelativeFormat *f) {
  return tsi_resolved_tag(f->locale.id, TSI_SURFACE_RELATIVE);
}

/// The unit, which arrives as the string the call wrote.
///
/// Not folded while compiling as the option constants are, because this one is
/// an argument rather than an option: a program reads it out of the same place
/// it read the number. Singular and plural are the same unit, which is what
/// the standard says, and anything else is a `RangeError` naming it, as node's
/// is.
TsString *ts_intl_reltime_numbering(TsRelativeFormat *f) {
  return tsi_numbering_of(f->locale.id);
}

static URelativeDateTimeUnit tsi_rel_unit(TsString *unit) {
  static const struct { const char *name; URelativeDateTimeUnit unit; } UNITS[] = {
    { "year", UDAT_REL_UNIT_YEAR },     { "quarter", UDAT_REL_UNIT_QUARTER },
    { "month", UDAT_REL_UNIT_MONTH },   { "week", UDAT_REL_UNIT_WEEK },
    { "day", UDAT_REL_UNIT_DAY },       { "hour", UDAT_REL_UNIT_HOUR },
    { "minute", UDAT_REL_UNIT_MINUTE }, { "second", UDAT_REL_UNIT_SECOND },
  };
  const char *s = unit ? tsi_cstr(unit) : "";
  size_t n = unit ? (size_t)ts_str_bytes(unit) : 0;
  // A trailing `s` is the plural spelling of the same unit and nothing else,
  // so it is taken off before the comparison rather than doubling the table.
  if (n > 1 && s[n - 1] == 's') n--;
  for (size_t i = 0; i < sizeof UNITS / sizeof UNITS[0]; i++) {
    if (strlen(UNITS[i].name) == n && memcmp(UNITS[i].name, s, n) == 0) {
      return UNITS[i].unit;
    }
  }
  char msg[160];
  snprintf(msg, sizeof msg, "Invalid unit argument for format() '%s'",
           unit ? tsi_cstr(unit) : "undefined");
  tsi_throw_named("RangeError", msg);
}

TsString *ts_intl_reltime_format(TsRelativeFormat *f, double value, TsString *unit) {
  URelativeDateTimeUnit u = tsi_rel_unit(unit);
  UErrorCode err = U_ZERO_ERROR;
  UChar out[256];
  int32_t n = f->numeric
    ? ureldatefmt_formatNumeric(f->fmt, value, u, out, 256, &err)
    : ureldatefmt_format(f->fmt, value, u, out, 256, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return tsi_from_utf16(out, n);
}

/// The same split into the pieces node names.
///
/// Two categories over one text, as the date range is: the number's own fields
/// name the numeric pieces and everything they do not cover is a `literal`.
/// What is not read off ICU is the `unit`, which is the singular name the call
/// passed rather than anything in the text: `3 months ago` names `month`.
///
/// A format that resolved to a phrase has no number in it at all, so `auto`
/// answers one literal and no piece carries a unit. That is node's shape and
/// the reason the key is optional rather than always there.
TsArray *ts_intl_reltime_parts(TsRelativeFormat *f, double value, TsString *unit,
                               const TsElemOps *ops) {
  URelativeDateTimeUnit u = tsi_rel_unit(unit);
  UErrorCode err = U_ZERO_ERROR;
  UFormattedRelativeDateTime *result = ureldatefmt_openResult(&err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  if (f->numeric) {
    ureldatefmt_formatNumericToResult(f->fmt, value, u, result, &err);
  } else {
    ureldatefmt_formatToResult(f->fmt, value, u, result, &err);
  }
  const UFormattedValue *v = ureldatefmt_resultAsValue(result, &err);
  if (U_FAILURE(err)) {
    ureldatefmt_closeResult(result);
    tsi_icu_failed(err);
  }
  int32_t len = 0;
  const UChar *text = ufmtval_getString(v, &len, &err);
  if (U_FAILURE(err) || !text) {
    ureldatefmt_closeResult(result);
    tsi_icu_failed(err);
  }
  TsiSpans spans;
  tsi_spans_open(&spans);
  UConstrainedFieldPosition *pos = ucfpos_open(&err);
  ucfpos_constrainCategory(pos, UFIELD_CATEGORY_NUMBER, &err);
  while (U_SUCCESS(err) && ufmtval_nextPosition(v, pos, &err)) {
    int32_t from = 0, to = 0;
    ucfpos_getIndexes(pos, &from, &to, &err);
    if (U_FAILURE(err)) break;
    tsi_span(&spans, from, to, tsi_number_field(ucfpos_getField(pos, &err), value));
  }
  if (pos) ucfpos_close(pos);
  TsArray *out = ts_array_new(tsi_elem_width(ops), 0, ops);
  int32_t at = 0;
  while (at < len) {
    int32_t owner = tsi_owner(&spans, at);
    int32_t stop = at + 1;
    while (stop < len && tsi_owner(&spans, stop) == owner) stop++;
    TsRecIntlRelativePart *r = ts_alloc((int64_t)sizeof(TsRecIntlRelativePart));
    r->type = ts_str_new_lit(owner < 0 ? "literal" : spans.at[owner].type);
    r->value = tsi_from_utf16(text + at, stop - at);
    // The bit rather than a null: a piece the number did not cover has no
    // `unit` key at all, which is what node's `Object.keys` answers.
    r->present = TSI_REL_HAS_TYPE | TSI_REL_HAS_VALUE;
    if (owner < 0) {
      r->unit = NULL;
    } else {
      r->unit = unit;
      ts_str_dup(unit);
      r->present |= TSI_REL_HAS_UNIT;
    }
    void *p = r;
    ts_store_ptr(ts_array_push_slot(out), p);
    at = stop;
  }
  tsi_spans_close(&spans);
  ureldatefmt_closeResult(result);
  return out;
}

// -------------------------------------------------------------- display names

/// `Intl.DisplayNames`, which is `uldn_*` for four of its six types and two
/// other calls for the rest.
struct TsDisplayNames {
  int32_t rc;
  int32_t kind;
  ULocaleDisplayNames *ldn;
  int32_t type;
  int32_t fallback;
  TsiLocale locale;
};

void ts_intl_display_dup(void *v) {
  TsDisplayNames *d = v;
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("dup of a DisplayNames whose count is already negative", d);
  if (d->kind != TS_OBJ_DISPLAY_NAMES)
    rc_fail("dup of a DisplayNames with a corrupt kind, probably already freed", d);
#endif
  d->rc++;
}

void ts_intl_display_drop(void *v) {
  TsDisplayNames *d = v;
  if (!d || d->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (d->rc < 0) rc_fail("drop of a DisplayNames whose count is already negative", d);
  if (d->kind != TS_OBJ_DISPLAY_NAMES)
    rc_fail("drop of a DisplayNames with a corrupt kind, probably already freed", d);
#endif
  if (--d->rc > 0) return;
  if (d->ldn) uldn_close(d->ldn);
  ts_free(d, (int64_t)sizeof(TsDisplayNames));
}

TS_ELEM_OPS(ts_elem_display_names, void, ts_intl_display_dup, ts_intl_display_drop);

TsDisplayNames *ts_intl_display_new(TsString *tag, double type, double style,
                                    double fallback, double language_display) {
  static const UDisplayContext LENGTH[3] = {
    UDISPCTX_LENGTH_FULL, UDISPCTX_LENGTH_SHORT, UDISPCTX_LENGTH_SHORT,
  };
  TsiLocale locale;
  tsi_locale_of(tag, TSI_PATH_DISPLAY, &locale);
  TsDisplayNames *d = ts_alloc((int64_t)sizeof(TsDisplayNames));
  memset(d, 0, sizeof *d);
  d->rc = 1;
  d->kind = TS_OBJ_DISPLAY_NAMES;
  d->type = (int32_t)type;
  d->fallback = (int32_t)fallback;
  d->locale = locale;
  // `languageDisplay` is ECMA-402's name for the choice between `en-GB` as
  // "British English" and as "English (United Kingdom)", which ICU calls a
  // dialect handling rather than a display length.
  UDisplayContext ctx[3] = {
    (int)language_display == 0 ? UDISPCTX_DIALECT_NAMES : UDISPCTX_STANDARD_NAMES,
    LENGTH[(int)style],
    UDISPCTX_CAPITALIZATION_NONE,
  };
  UErrorCode err = U_ZERO_ERROR;
  d->ldn = uldn_openForContext(d->locale.id, ctx, 3, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return d;
}

TsString *ts_intl_display_locale(TsDisplayNames *d) {
  return tsi_resolved_tag(d->locale.id, TSI_SURFACE_DISPLAY);
}

/// `of(code)`, whose answer is the code itself where there is no name for it
/// and `undefined` where `fallback: "none"` was written.
///
/// The empty string stands for that `undefined`: the member answers
/// `string | undefined` and the emitter reads a zero-length result as the
/// absent one, which keeps the boundary a `TsString *` rather than a tagged
/// pair for a case a program almost never asks for.
TsString *ts_intl_display_of(TsDisplayNames *d, TsString *code) {
  UChar out[256];
  int32_t n = 0;
  UErrorCode err = U_ZERO_ERROR;
  const char *s = code ? tsi_cstr(code) : "";
  switch (d->type) {
    case 0: {
      char id[ULOC_FULLNAME_CAPACITY];
      uloc_forLanguageTag(s, id, sizeof id, NULL, &err);
      if (U_FAILURE(err)) break;
      n = uldn_localeDisplayName(d->ldn, id, out, 256, &err);
      break;
    }
    case 1: n = uldn_regionDisplayName(d->ldn, s, out, 256, &err); break;
    case 2: n = uldn_scriptDisplayName(d->ldn, s, out, 256, &err); break;
    case 3: {
      // A currency's name is `ucurr_getName` rather than a display name, and
      // it lends its buffer rather than filling one.
      UChar iso[4] = { 0, 0, 0, 0 };
      for (int i = 0; i < 3 && s[i]; i++) iso[i] = (UChar)s[i];
      int32_t len = 0;
      UBool none = false;
      const UChar *name = ucurr_getName(iso, d->locale.id, UCURR_LONG_NAME,
                                        &none, &len, &err);
      if (U_SUCCESS(err) && name && !none) return tsi_from_utf16(name, len);
      n = 0;
      break;
    }
    case 4: {
      // BCP-47 spells the Gregorian calendar `gregory` and ICU's resource key
      // is `gregorian`, which is one of a handful of pairs `uloc_toLegacyType`
      // knows and the only one a sweep of the six common calendars finds. The
      // untranslated name came back as the code, which reads as a locale with
      // no data rather than as a spelling this did not convert.
      const char *legacy = uloc_toLegacyType("calendar", s);
      n = uldn_keyValueDisplayName(d->ldn, "calendar", legacy ? legacy : s,
                                   out, 256, &err);
      break;
    }
    default: {
      // `dateTimeField`, whose names belong to the pattern generator rather
      // than to the locale display names.
      static const struct { const char *name; UDateTimePatternField field; } FIELDS[] = {
        { "era", UDATPG_ERA_FIELD },           { "year", UDATPG_YEAR_FIELD },
        { "quarter", UDATPG_QUARTER_FIELD },   { "month", UDATPG_MONTH_FIELD },
        { "weekOfYear", UDATPG_WEEK_OF_YEAR_FIELD },
        { "weekday", UDATPG_WEEKDAY_FIELD },   { "day", UDATPG_DAY_FIELD },
        { "dayPeriod", UDATPG_DAYPERIOD_FIELD }, { "hour", UDATPG_HOUR_FIELD },
        { "minute", UDATPG_MINUTE_FIELD },     { "second", UDATPG_SECOND_FIELD },
        { "timeZoneName", UDATPG_ZONE_FIELD },
      };
      UDateTimePatternGenerator *gen = udatpg_open(d->locale.id, &err);
      if (U_FAILURE(err)) break;
      for (size_t i = 0; i < sizeof FIELDS / sizeof FIELDS[0]; i++) {
        if (strcmp(FIELDS[i].name, s) == 0) {
          n = udatpg_getFieldDisplayName(gen, FIELDS[i].field,
                                         UDATPG_WIDE, out, 256, &err);
          break;
        }
      }
      udatpg_close(gen);
      break;
    }
  }
  if (U_SUCCESS(err) && n > 0) return tsi_from_utf16(out, n);
  // `fallback: "code"` answers the code back and `"none"` answers nothing,
  // which the caller reads as `undefined`.
  return d->fallback ? (code ? (ts_str_dup(code), code) : ts_str_new_lit(""))
                     : ts_str_new_lit("");
}

// ----------------------------------------------------------- date and time

/// `Intl.DateTimeFormat`, which is `udat_*` over a pattern.
///
/// Two ways in, and ECMA-402 makes them exclusive. `dateStyle` and `timeStyle`
/// are CLDR's length patterns read whole, which is what `udat_open` takes as
/// two lengths; everything else is a set of field options that becomes a
/// *skeleton* while compiling, exactly as the number options do, and
/// `udatpg_getBestPattern` turns that into the locale's own pattern.
///
/// The skeleton is what makes the second path a constant. `{ year: "numeric",
/// month: "long", day: "numeric" }` is the four characters `yMMMd` before the
/// program runs, so a formatter built from a written locale and a written
/// option bag is the same one every time and lives in the object rather than
/// being resolved per construction.
struct TsDateTimeFormat {
  int32_t rc;
  int32_t kind;
  /// Whether this object owns the formatter, which is the same question the
  /// number formatter asks: one built from constants lives in a slot and
  /// outlives every object that names it.
  int32_t owned;
  UDateFormat *fmt;
  /// The zone as the call named it, which is not the one the formatter holds:
  /// `resolvedOptions` reports `Asia/Calcutta` where the canonical id is
  /// `Asia/Kolkata`, so the text is kept rather than read back.
  TsString *zone;
  /// The same with its case fixed, which is a walk over every zone the
  /// database has and is kept rather than made per call.
  TsString *zone_cased;
  /// ICU's date interval format, opened on the first `formatRange`: it is a
  /// second pattern generator and a second `udat_open`, and a loop over one
  /// format paid both every turn.
  UDateIntervalFormat *interval;
  UFormattedDateInterval *interval_result;
  TsiLocale locale;
};

/// What a slot holds, which is the formatter *and* the locale it settled on.
///
/// The locale is not free to resolve a second time. `hour12` is not a fixed
/// cycle, so answering it opens a pattern generator, and that is the work the
/// slot exists to do once; a hit that recomputed the identifier would pay it
/// on every construction and leave only the `udat_open` saved.
typedef struct {
  UDateFormat *fmt;
  TsiLocale locale;
} TsiDateShared;

/// The pattern a format writes, read once for the run of questions that ask
/// for it.
///
/// `resolvedOptions` asks eight times over: the cycle, the hour12 flag and one
/// per field, each of them a `udat_toPattern`. One entry is the whole cache,
/// because those eight are always the same format in a row; it is cleared when
/// a format goes back, an address being reused once the allocator has it.
static _Thread_local const UDateFormat *tsi_pattern_of;
static _Thread_local UChar tsi_pattern_text[256];
static _Thread_local int32_t tsi_pattern_len;

static const UChar *tsi_pattern(TsDateTimeFormat *f, int32_t *len) {
  if (tsi_pattern_of != f->fmt) {
    UErrorCode err = U_ZERO_ERROR;
    int32_t n = udat_toPattern(f->fmt, false, tsi_pattern_text, 256, &err);
    if (U_FAILURE(err)) {
      *len = 0;
      return NULL;
    }
    tsi_pattern_len = n;
    tsi_pattern_of = f->fmt;
  }
  *len = tsi_pattern_len;
  return tsi_pattern_text;
}

void ts_intl_datetime_dup(void *v) {
  TsDateTimeFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("dup of a DateTimeFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_DATE_TIME_FORMAT)
    rc_fail("dup of a DateTimeFormat with a corrupt kind, probably already freed", f);
#endif
  f->rc++;
}

void ts_intl_datetime_drop(void *v) {
  TsDateTimeFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("drop of a DateTimeFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_DATE_TIME_FORMAT)
    rc_fail("drop of a DateTimeFormat with a corrupt kind, probably already freed", f);
#endif
  if (--f->rc > 0) return;
  if (f->zone) ts_str_drop(f->zone);
  if (f->zone_cased) ts_str_drop(f->zone_cased);
  if (f->interval_result) udtitvfmt_closeResult(f->interval_result);
  if (f->interval) udtitvfmt_close(f->interval);
  // The pattern cache holds this formatter's text by its address, and an
  // address is reused once the allocator has it back.
  if (tsi_pattern_of == f->fmt) tsi_pattern_of = NULL;
  if (f->owned && f->fmt) udat_close(f->fmt);
  ts_free(f, (int64_t)sizeof(TsDateTimeFormat));
}

TS_ELEM_OPS(ts_elem_date_time_format, void, ts_intl_datetime_dup, ts_intl_datetime_drop);

/// Two ASCII identifiers compared without regard to case, which is what an
/// IANA zone name is matched by.
static int tsi_ascii_same(const char *a, const char *b) {
  for (; *a && *b; a++, b++) {
    char x = *a >= 'A' && *a <= 'Z' ? (char)(*a + 32) : *a;
    char y = *b >= 'A' && *b <= 'Z' ? (char)(*b + 32) : *b;
    if (x != y) return 0;
  }
  return *a == 0 && *b == 0;
}

/// A zone name as the database spells it, which is the identifier as given
/// with its case fixed.
///
/// Not the canonical id: node keeps `Asia/Calcutta` where the canonical form
/// is `Asia/Kolkata`, and fixes the case of `america/new_york`. So the
/// available zones are walked for a case-insensitive match, and a name none of
/// them matches is handed back as it came.
static TsString *tsi_zone_cased(TsString *tz) {
  UErrorCode err = U_ZERO_ERROR;
  const char *want = tsi_cstr(tz);
  UEnumeration *zones = ucal_openTimeZones(&err);
  if (U_SUCCESS(err) && zones) {
    const char *one;
    while ((one = uenum_next(zones, NULL, &err)) != NULL && U_SUCCESS(err)) {
      if (tsi_ascii_same(one, want)) {
        TsString *out = ts_str_new_lit(one);
        uenum_close(zones);
        return out;
      }
    }
  }
  if (zones) uenum_close(zones);
  ts_str_dup(tz);
  return tz;
}

/// A time zone the call named, as the UTF-16 `udat_open` takes.
///
/// An unknown one is a `RangeError` naming it, which is what node answers and
/// is not something the compiler can decide: the zone may be read out of a
/// request. ICU has no "is this a zone" call that does not also open one, so
/// the check is that the canonical id comes back.
static int tsi_zone_of(TsString *tz, UChar *out, int32_t cap, int32_t *len) {
  if (!tz || ts_str_bytes(tz) == 0) {
    *len = 0;
    return 1;
  }
  UErrorCode err = U_ZERO_ERROR;
  UChar want[128];
  int32_t n = tsi_to_utf16(tz, want, 128);
  int32_t wrote = ucal_getCanonicalTimeZoneID(want, n, out, cap, NULL, &err);
  if (U_SUCCESS(err) && wrote > 0) {
    *len = wrote;
    return 1;
  }
  // A zone name is case-insensitive in every engine and
  // `ucal_getCanonicalTimeZoneID` is not, so `asia/calcutta` was a
  // `RangeError` here and a format in Kolkata in node. The database's own
  // spelling is what the walk finds.
  TsString *cased = tsi_zone_cased(tz);
  err = U_ZERO_ERROR;
  n = tsi_to_utf16(cased, want, 128);
  wrote = n > 0 ? ucal_getCanonicalTimeZoneID(want, n, out, cap, NULL, &err) : 0;
  ts_str_drop(cased);
  if (U_FAILURE(err) || wrote <= 0) {
    char msg[160];
    snprintf(msg, sizeof msg, "Invalid time zone specified: %s", tsi_cstr(tz));
    tsi_throw_named("RangeError", msg);
  }
  *len = wrote;
  return 1;
}

/// `hour12` as the cycle it means, which the locale decides and not this.
///
/// It is not a fixed pair, and it is not the locale's *default* cycle either:
/// `de-DE` and `ja-JP` both default to h23 and `hour12: true` is h12 in the
/// first and h11 in the second. What decides it is which twelve-hour form
/// CLDR allows the region, and the pattern generator already answers that.
/// Asking it for a twelve-hour skeleton gives `h:mm a` nearly everywhere and
/// `aK:mm` for Japan, so the letter that comes back is the cycle.
///
/// `false` is h23 for every locale measured, twenty of them, and h24 is a
/// cycle no region prefers.
static const char *tsi_hour12_cycle(const char *id, int on) {
  if (!on) return "h23";
  UErrorCode err = U_ZERO_ERROR;
  UDateTimePatternGenerator *gen = udatpg_open(id, &err);
  if (U_FAILURE(err)) {
    if (gen) udatpg_close(gen);
    return "h12";
  }
  static const UChar TWELVE[2] = { 'h', 'm' };
  UChar pattern[128];
  int32_t n = udatpg_getBestPattern(gen, TWELVE, 2, pattern, 128, &err);
  udatpg_close(gen);
  if (U_FAILURE(err)) return "h12";
  for (int32_t i = 0; i < n; i++) {
    if (pattern[i] == 'K') return "h11";
  }
  return "h12";
}

/// Which hour cycle a format writes: the one the call named, or the one the
/// locale allows for the half `hour12` asked for.
static const char *tsi_cycle_of(TsString *keywords, const char *locale, double hour12) {
  static char written[16];
  if (tsi_keyword_of(keywords, "hours", written, sizeof written)) return written;
  if (hour12 >= 0) return tsi_hour12_cycle(locale, (int)hour12);
  return NULL;
}

/// The hour run in a pattern, as its letter and where it sits.
///
/// Quoted text is skipped, because a literal `h` inside one is a letter and
/// not a field: German writes `HH 'Uhr'`, and taking the `h` in `Uhr` for an
/// hour rewrites the word.
static int tsi_hour_run(const UChar *pattern, int32_t n, int32_t *at, int32_t *len) {
  int quoted = 0;
  for (int32_t i = 0; i < n; i++) {
    if (pattern[i] == '\'') {
      quoted = !quoted;
      continue;
    }
    if (quoted) continue;
    UChar c = pattern[i];
    if (c != 'h' && c != 'H' && c != 'K' && c != 'k') continue;
    int32_t j = i;
    while (j < n && pattern[j] == c) j++;
    *at = i;
    *len = j - i;
    return 1;
  }
  return 0;
}

/// Rebuild a styled format whose hour cycle the call changed.
///
/// `dateStyle` and `timeStyle` are CLDR's length patterns read whole, and
/// there is no skeleton for a letter to sit in, so the cycle has to be applied
/// to the pattern itself. Handing the styles to a keyworded locale is not it:
/// that answers with *that* locale's own length pattern, which disagrees about
/// the hour's width in both directions and matches node in neither.
///
/// What does match, over thirty-five locales, is the walk node makes. Where
/// the style's own cycle is already the one asked for, the pattern stands.
/// Where it is not, the pattern becomes a skeleton, the day period and the
/// hour come out of it, the wanted letter goes back in at the width the style
/// wrote, and the generator answers with the locale's own pattern for that:
/// `en-US` widens from `h:mm:ss a` to `HH:mm:ss` and `ko-KR` does not, because
/// its own twenty-four hour format is `H시 m분 s초`.
static void tsi_recycle_hour(UDateFormat **fmt, const char *id, const char *plain,
                             const char *keyword, const UChar *zone_at, int32_t zone_len,
                             double date_style, double time_style) {
  UErrorCode err = U_ZERO_ERROR;
  UDateFormat *was = udat_open((UDateFormatStyle)(int)time_style,
                               (UDateFormatStyle)(int)date_style,
                               plain, zone_at, zone_len, NULL, 0, &err);
  if (U_FAILURE(err)) {
    if (was) udat_close(was);
    return;
  }
  UChar before[256];
  int32_t before_n = udat_toPattern(was, false, before, 256, &err);
  udat_close(was);
  if (U_FAILURE(err)) return;
  int32_t at = 0, len = 0;
  if (!tsi_hour_run(before, before_n, &at, &len)) return;
  // The letter the keyword asks for. `hours=` is the only shape this is
  // given, and the four values are the four cycles.
  UChar want = 'H';
  if (strstr(keyword, "h11")) want = 'K';
  else if (strstr(keyword, "h12")) want = 'h';
  else if (strstr(keyword, "h24")) want = 'k';
  if (before[at] == want) return;
  UDateTimePatternGenerator *gen = udatpg_open(plain, &err);
  if (U_FAILURE(err)) {
    if (gen) udatpg_close(gen);
    return;
  }
  UChar skel[128];
  int32_t skel_n = udatpg_getSkeleton(gen, before, before_n, skel, 128, &err);
  udatpg_close(gen);
  if (U_FAILURE(err)) return;
  // Out with the hour and the day period, in with the one the call asked for
  // at the width the style had. The marker goes with it: the generator adds
  // one of its own only where none is asked for, and what it adds is `a`,
  // which is what node writes for every rebuilt pattern. `zh-TW`'s medium time
  // style writes the flexible day period, so one o'clock is 凌晨1:05, and
  // `hourCycle: "h11"` on it is 上午1:05 in node because that pattern is not
  // the style's any more. A style whose cycle is already the one asked for
  // never reaches here, which is what keeps 凌晨 where it belongs.
  UChar built[136];
  int32_t k = 0;
  for (int32_t i = 0; i < skel_n && k < 128; i++) {
    UChar c = skel[i];
    if (c == 'a' || c == 'b' || c == 'B' || c == 'h' || c == 'H' || c == 'K' || c == 'k') {
      continue;
    }
    built[k++] = c;
  }
  for (int32_t i = 0; i < len && k < 136; i++) built[k++] = want;
  // The plain locale's generator, not the keyworded one: the letter is already
  // written into the skeleton, so asking a locale that also carries the cycle
  // would apply it twice. `UDATPG_MATCH_HOUR_FIELD_LENGTH` is what makes the
  // four cases agree with node, `en-GB` widening to `hh:mm:ss a` and `ko-KR`
  // staying at `H:mm:ss`, which are its own formats for those cycles.
  UDateTimePatternGenerator *with = udatpg_open(plain, &err);
  if (U_FAILURE(err)) {
    if (with) udatpg_close(with);
    return;
  }
  UChar pattern[256];
  int32_t pat_n = udatpg_getBestPatternWithOptions(
    with, built, k, UDATPG_MATCH_HOUR_FIELD_LENGTH, pattern, 256, &err);
  udatpg_close(with);
  if (U_FAILURE(err)) return;
  // The letter back, because the generator normalises `K` and `k` away.
  //
  // What it answers is the locale's own pattern for the *family* asked for,
  // twelve hours or twenty-four, and that is what the skeleton is for: `fr`
  // widens to `HH:mm:ss` and `en-US` does not. Which of the family's two
  // letters it writes is the locale's preference rather than the call's, so
  // `hourCycle: "h11"` came back as `hh` and midnight read as 12 where node
  // writes 00. The width is the generator's and the letter is the call's.
  int32_t fix_at = 0, fix_len = 0;
  if (tsi_hour_run(pattern, pat_n, &fix_at, &fix_len)) {
    for (int32_t i = 0; i < fix_len; i++) pattern[fix_at + i] = want;
  }
  UDateFormat *fixed = udat_open(UDAT_PATTERN, UDAT_PATTERN, id,
                                 zone_at, zone_len, pattern, pat_n, &err);
  if (U_FAILURE(err) || !fixed) {
    if (fixed) udat_close(fixed);
    return;
  }
  udat_close(*fmt);
  *fmt = fixed;
}

/// The formatter a locale, a skeleton and the two lengths describe.
///
/// Split out of the constructor because three callers want it: `new
/// Intl.DateTimeFormat`, `Date.prototype.toLocaleString`, which builds no
/// object at all, and the slot both of them share.
static UDateFormat *tsi_datetime_open(TsString *tag, TsString *skeleton, TsString *tz,
                                      TsString *keywords, double hour12,
                                      double date_style, double time_style,
                                      TsiLocale *loc) {
  tsi_locale_of(tag, TSI_PATH_DATETIME, loc);
  // The locale as the call asked for it, which is what `resolvedOptions`
  // answers and is not what the formatter is opened with: a `calendar` written
  // at the call is a keyword on the identifier here and is not part of node's
  // `locale` there.
  char plain[ULOC_FULLNAME_CAPACITY];
  tsi_apply_keywords(plain, sizeof plain, loc->id, keywords);
  // The hour cycle is a keyword on the identifier rather than a letter in the
  // skeleton, because the generator normalises `K` and `k` to whichever of
  // `h` and `H` the locale prefers: `hourCycle: "h11"` came back as h12, so
  // midnight read as 12 where node writes 0. It is also the only place that
  // reaches both ways in, a `dateStyle` having no skeleton to put a letter in.
  //
  // It is applied after the rest and kept apart from them, because the styled
  // path needs the locale *without* it to read the hour's own width out of.
  const char *cycle = tsi_cycle_of(keywords, plain, hour12);
  char id[ULOC_FULLNAME_CAPACITY * 2];
  snprintf(id, sizeof id, "%s", plain);
  if (cycle) {
    UErrorCode set = U_ZERO_ERROR;
    uloc_setKeywordValue("hours", cycle, id, sizeof id, &set);
    if (U_FAILURE(set)) snprintf(id, sizeof id, "%s", plain);
  }
  UChar zone[192];
  int32_t zone_len = 0;
  tsi_zone_of(tz, zone, 192, &zone_len);
  const UChar *zone_at = zone_len > 0 ? zone : NULL;
  UErrorCode err = U_ZERO_ERROR;
  if (date_style >= 0 || time_style >= 0) {
    // `UDAT_NONE` is -1 and is what a style the call left out becomes, which
    // is how `{ timeStyle: "short" }` is a time and no date.
    // On the locale as it was, not the keyworded one. Where the cycle asked
    // for is the one the style already writes, that pattern is the answer and
    // handing the styles to a keyworded locale would quietly lose what else
    // it carries: `zh-TW` writes a flexible day period, so one o'clock is
    // 凌晨1:00, and the keyworded open gave 上午1:00 for the same cycle.
    UDateFormat *styled = udat_open((UDateFormatStyle)(int)time_style,
                                    (UDateFormatStyle)(int)date_style,
                                    plain, zone_at, zone_len, NULL, 0, &err);
    if (U_FAILURE(err)) tsi_icu_failed(err);
    if (cycle) {
      tsi_recycle_hour(&styled, id, plain, cycle, zone_at, zone_len,
                       date_style, time_style);
    }
    return styled;
  }
  UChar want[128];
  int32_t want_len = tsi_to_utf16(skeleton, want, 128);
  UDateTimePatternGenerator *gen = udatpg_open(id, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UChar pattern[256];
  // `UDATPG_MATCH_HOUR_FIELD_LENGTH` is what keeps a written `hour: "2-digit"`
  // two digits. Without it the generator takes the hour's length from the
  // locale's own pattern and `hh` comes back as `h`, so `01:46 PM` was
  // `1:46 PM`. V8 passes the same flag, and it is only the hour: the other
  // fields keep the length the skeleton asked for either way.
  int32_t pat_len = udatpg_getBestPatternWithOptions(
    gen, want, want_len, UDATPG_MATCH_HOUR_FIELD_LENGTH, pattern, 256, &err);
  udatpg_close(gen);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UDateFormat *fmt = udat_open(UDAT_PATTERN, UDAT_PATTERN, id, zone_at, zone_len,
                               pattern, pat_len, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return fmt;
}

/// The formatter for a locale, a skeleton and a zone the compiler could see,
/// opened once for the whole program.
///
/// The number formatter's slot one surface up, and the reason is the same one
/// over a larger bill: a date-time format opens a pattern generator, asks it
/// for the locale's own pattern and opens a formatter on the answer, and every
/// one of those is the same work every time where the options were written at
/// the call. A tag read out of a request header passes no slot and is opened
/// per call, as node's is.
/// The formatters a program opened on a locale the compiler could not see.
///
/// A slot is per call site and needs a written locale. A library method that
/// takes one as a parameter has none, and `Temporal.PlainDate.prototype
/// .toLocaleString` is exactly that shape: opening a `UDateFormat` costs 52
/// microseconds against 0.3 to format with it, so a loop paid the whole of it
/// every turn and node, which caches, was 2.8x faster. The number half needs
/// none of this, `unumf_openForSkeletonAndLocale` being 6 microseconds.
///
/// Eight entries, never evicted, per thread. A formatter here outlives every
/// object that names it exactly as a slot's does, so nothing has to decide
/// when to close one; a program cycling through more locales than that opens
/// the rest per call, as it did before.
#define TSI_DATE_CACHE 8

typedef struct {
  char key[512];
  UDateFormat *fmt;
  TsiLocale loc;
} TsiDateEntry;

static _Thread_local TsiDateEntry tsi_date_cache[TSI_DATE_CACHE];
static _Thread_local int32_t tsi_date_cached;

static void tsi_date_key(char *out, int32_t cap, const char *locale, TsString *skeleton,
                         TsString *tz, TsString *keywords, double hour12,
                         double date_style, double time_style) {
  snprintf(out, (size_t)cap, "%s\x01%s\x01%s\x01%s\x01%d\x01%d\x01%d", locale,
           skeleton ? tsi_cstr(skeleton) : "", tz ? tsi_cstr(tz) : "",
           keywords ? tsi_cstr(keywords) : "", (int)hour12, (int)date_style,
           (int)time_style);
}

static UDateFormat *tsi_datetime_cached(TsString *tag, TsString *skeleton, TsString *tz,
                                        TsString *keywords, double hour12,
                                        double date_style, double time_style,
                                        TsiLocale *loc, int *owned) {
  *owned = 0;
  TsiLocale asked;
  tsi_locale_of(tag, TSI_PATH_DATETIME, &asked);
  char key[512];
  tsi_date_key(key, sizeof key, asked.id, skeleton, tz, keywords, hour12, date_style,
               time_style);
  for (int32_t i = 0; i < tsi_date_cached; i++) {
    if (strcmp(tsi_date_cache[i].key, key) != 0) continue;
    *loc = tsi_date_cache[i].loc;
    return tsi_date_cache[i].fmt;
  }
  UDateFormat *fmt =
    tsi_datetime_open(tag, skeleton, tz, keywords, hour12, date_style, time_style, loc);
  if (tsi_date_cached < TSI_DATE_CACHE) {
    snprintf(tsi_date_cache[tsi_date_cached].key,
             sizeof tsi_date_cache[0].key, "%s", key);
    tsi_date_cache[tsi_date_cached].fmt = fmt;
    tsi_date_cache[tsi_date_cached].loc = *loc;
    tsi_date_cached++;
    return fmt;
  }
  // The table is full, so this one belongs to whoever asked for it.
  *owned = 1;
  return fmt;
}

static UDateFormat *tsi_datetime_shared(TsiDateShared **slot, TsString *tag,
                                        TsString *skeleton, TsString *tz,
                                        TsString *keywords, double hour12,
                                        double date_style, double time_style,
                                        TsiLocale *loc, int *owned) {
  *owned = 0;
  if (!slot) {
    return tsi_datetime_cached(tag, skeleton, tz, keywords, hour12, date_style,
                               time_style, loc, owned);
  }
  if (*slot) {
    *loc = (*slot)->locale;
    return (*slot)->fmt;
  }
  UDateFormat *fmt =
    tsi_datetime_open(tag, skeleton, tz, keywords, hour12, date_style, time_style, loc);
  // Not `ts_alloc`: the arena is per thread and this outlives every object
  // that names it, so a worker that reached the slot first would hand the main
  // thread a formatter in a heap that had already gone.
  TsiDateShared *made = malloc(sizeof *made);
  if (!made) return fmt;
  made->fmt = fmt;
  made->locale = *loc;
  *slot = made;
  return fmt;
}

TsDateTimeFormat *ts_intl_datetime_new(TsiDateShared **slot, TsString *tag,
                                       TsString *skeleton, TsString *tz,
                                       TsString *keywords, double hour12,
                                       double date_style, double time_style) {
  TsDateTimeFormat *f = ts_alloc((int64_t)sizeof(TsDateTimeFormat));
  memset(f, 0, sizeof *f);
  f->rc = 1;
  f->kind = TS_OBJ_DATE_TIME_FORMAT;
  int owned = 0;
  f->zone = tz;
  if (tz) ts_str_dup(tz);
  f->fmt = tsi_datetime_shared(slot, tag, skeleton, tz, keywords, hour12, date_style,
                               time_style, &f->locale, &owned);
  f->owned = owned;
  return f;
}

TsString *ts_intl_datetime_cycle(TsDateTimeFormat *f);

TsString *ts_intl_datetime_locale(TsDateTimeFormat *f, TsString *numbering,
                                  TsString *calendar, TsString *cycle) {
  char id[ULOC_FULLNAME_CAPACITY * 2];
  tsi_asked_with(&f->locale, id, sizeof id);
  tsi_option_key(id, sizeof id, "numbers", numbering ? tsi_cstr(numbering) : NULL, 0);
  tsi_option_key(id, sizeof id, "calendar", calendar ? tsi_cstr(calendar) : NULL, 0);
  // `hour12` settles a cycle without naming one, so what it settled is read
  // off the pattern and compared: `en-US-u-hc-h23` with `hour12: false` still
  // reports the tag, and with `true` reports `en-US`.
  const char *hours = cycle ? tsi_cstr(cycle) : NULL;
  TsString *resolved = NULL;
  if (hours && strcmp(hours, "*") == 0) {
    resolved = ts_intl_datetime_cycle(f);
    hours = tsi_cstr(resolved);
  }
  tsi_option_key(id, sizeof id, "hours", hours, 0);
  if (resolved) ts_str_drop(resolved);
  return tsi_resolved_tag(id, TSI_SURFACE_DATETIME);
}

/// The calendar a format resolved to, under BCP-47's name for it.
///
/// The option where the call wrote one the locale offers, then the locale's
/// own `ca` keyword, then whatever the locale prefers, which
/// `ucal_getKeywordValuesForLocale` puts first: `en-US` is `gregory` and
/// `th-TH` is `buddhist`. A value the data does not have is dropped rather
/// than reported.
TsString *ts_intl_datetime_calendar(TsDateTimeFormat *f, TsString *written) {
  char base[ULOC_FULLNAME_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  uloc_getBaseName(f->locale.id, base, sizeof base, &err);
  if (U_FAILURE(err)) snprintf(base, sizeof base, "%s", f->locale.id);
  const char *want = written && ts_str_bytes(written) > 0 ? tsi_cstr(written) : NULL;
  char keyword[ULOC_KEYWORDS_CAPACITY];
  if (!want) {
    err = U_ZERO_ERROR;
    int32_t n = uloc_getKeywordValue(f->locale.id, "calendar", keyword, sizeof keyword, &err);
    if (U_SUCCESS(err) && n > 0) want = keyword;
  }
  const char *legacy = want ? uloc_toLegacyType("calendar", want) : NULL;
  if (!legacy) legacy = want;
  if (legacy && !tsi_keyword_ok("calendar", legacy, base)) legacy = NULL;
  char preferred[48];
  if (!legacy) {
    tsi_preferred("calendar", base, "gregorian", preferred, sizeof preferred);
    legacy = preferred;
  }
  const char *tag = uloc_toUnicodeLocaleType("calendar", legacy);
  return ts_str_new_lit(tag ? tag : legacy);
}

TsString *ts_intl_datetime_numbering(TsDateTimeFormat *f, TsString *written) {
  char id[ULOC_FULLNAME_CAPACITY];
  char kv[64];
  snprintf(kv, sizeof kv, "numbers=%s", written ? tsi_cstr(written) : "");
  TsString *keywords = written && ts_str_bytes(written) > 0 ? ts_str_new_lit(kv) : NULL;
  tsi_apply_keywords(id, sizeof id, f->locale.id, keywords);
  if (keywords) ts_str_drop(keywords);
  return tsi_numbering_of(id);
}

/// The zone a format writes in, as IANA spells it.
///
/// Not the canonical id: node keeps `Asia/Calcutta` and fixes the case of
/// `america/new_york`, which is the identifier as given under the spelling the
/// database has. So the available zones are walked for a case-insensitive
/// match, and the host's is what a call that named none gets.
TsString *ts_intl_datetime_zone(TsDateTimeFormat *f) {
  if (f->zone && ts_str_bytes(f->zone) > 0) {
    if (!f->zone_cased) f->zone_cased = tsi_zone_cased(f->zone);
    ts_str_dup(f->zone_cased);
    return f->zone_cased;
  }
  UErrorCode err = U_ZERO_ERROR;
  UChar id[192];
  int32_t n = ucal_getDefaultTimeZone(id, 192, &err);
  if (U_FAILURE(err) || n <= 0) return ts_str_new_lit("UTC");
  return tsi_from_utf16(id, n);
}

/// `Date.prototype.toString` and `toTimeString`, which end in the zone's name.
///
/// The name is V8's to the letter, and V8's is ICU's English long one: asked
/// of the zone rather than of the instant, so a date in 1970 is named as the
/// zone is named today, and asked once for each of daylight and standard time
/// and kept.
///
/// Whether an instant is in daylight time is asked of the instant
/// `tsi_date_equivalent` answers, and the answer is the offset this runtime
/// writes set against ICU's standard one for the zone. Asking ICU for the
/// daylight offset outright is the same answer while its zone table and the
/// machine's agree and a contradiction when they do not: the offset written
/// is the machine's, and a table one release behind it named Casablanca
/// `GMT+0000 (GMT+01:00)` the year Morocco changed its rule. Standard offsets
/// move far more rarely than daylight rules do, and they are read here in
/// ICU's terms, where Dublin's summer is the adjusted half as it is in node.
static _Thread_local UCalendar *tsi_zone_calendar;
static _Thread_local char tsi_zone_name[2][128];
static _Thread_local int32_t tsi_zone_name_len[2];

static TsString *tsi_zone_text(TsDate *d, int which) {
  double ms = ts_date_time(d);
  if (isnan(ms)) return tsi_date_text(d, which, NULL, 0);
  UErrorCode err = U_ZERO_ERROR;
  if (!tsi_zone_calendar) {
    tsi_zone_calendar = ucal_open(NULL, -1, "en_US", UCAL_GREGORIAN, &err);
    if (U_FAILURE(err)) tsi_icu_failed(err);
  }
  double asked = tsi_date_equivalent(ms);
  ucal_setMillis(tsi_zone_calendar, asked, &err);
  int64_t standard = ucal_get(tsi_zone_calendar, UCAL_ZONE_OFFSET, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  int daylight = tsi_date_zone_offset((int64_t)(asked / 1000)) * 1000 != standard;
  if (!tsi_zone_name_len[daylight]) {
    UChar wide[128];
    int32_t n = ucal_getTimeZoneDisplayName(tsi_zone_calendar, daylight ? UCAL_DST : UCAL_STANDARD,
                                            "en_US", wide, 128, &err);
    if (U_FAILURE(err)) tsi_icu_failed(err);
    int32_t bytes = 0;
    u_strToUTF8(tsi_zone_name[daylight], 128, &bytes, wide, n, &err);
    if (U_FAILURE(err)) tsi_icu_failed(err);
    tsi_zone_name_len[daylight] = bytes;
  }
  return tsi_date_text(d, which, tsi_zone_name[daylight], tsi_zone_name_len[daylight]);
}

TsString *ts_intl_zone_date_string(TsDate *d) { return tsi_zone_text(d, TSI_DATE_BOTH); }
TsString *ts_intl_zone_time_string(TsDate *d) { return tsi_zone_text(d, TSI_DATE_CLOCK); }

/// The hour cycle a format writes, read off its own pattern.
///
/// That covers the three ways a program reaches one at once: a written
/// `hourCycle`, a written `hour12` the locale resolved, and neither, where the
/// locale's own preference decides. The four letters are the four cycles.
static UChar tsi_pattern_hour(TsDateTimeFormat *f) {
  int32_t n = 0;
  const UChar *pattern = tsi_pattern(f, &n);
  if (!pattern) return 0;
  int32_t at = 0, len = 0;
  return tsi_hour_run(pattern, n, &at, &len) ? pattern[at] : 0;
}

TsString *ts_intl_datetime_cycle(TsDateTimeFormat *f) {
  switch (tsi_pattern_hour(f)) {
    case 'h': return ts_str_new_lit("h12");
    case 'K': return ts_str_new_lit("h11");
    case 'k': return ts_str_new_lit("h24");
    default: return ts_str_new_lit("h23");
  }
}

int32_t ts_intl_datetime_hour12(TsDateTimeFormat *f) {
  UChar h = tsi_pattern_hour(f);
  return h == 'h' || h == 'K';
}

/// What a field option resolved to, which is the pattern's answer and not the
/// call's: `{ minute: "2-digit" }` is `numeric` in `en-US` and
/// `{ hour: "2-digit", minute: "numeric" }` is a 2-digit minute, because what
/// the generator answered is what the format writes.
double ts_intl_datetime_digits(TsDateTimeFormat *f, TsString *field) {
  (void)field;
  int32_t n = 0;
  const UChar *pattern = tsi_pattern(f, &n);
  if (!pattern) return 0;
  int quoted = 0;
  for (int32_t i = 0; i < n; i++) {
    if (pattern[i] == '\'') {
      quoted = !quoted;
      continue;
    }
    if (quoted || pattern[i] != 'S') continue;
    int32_t j = i;
    while (j < n && pattern[j] == 'S') j++;
    return (double)(j - i);
  }
  return 0;
}

/// Which pattern letters a field may be written with, since several of them
/// have a standalone form and the hour has four cycles.
static int tsi_field_letter(const char *field, UChar c) {
  if (strcmp(field, "weekday") == 0) return c == 'E' || c == 'e' || c == 'c';
  if (strcmp(field, "era") == 0) return c == 'G';
  if (strcmp(field, "year") == 0) return c == 'y' || c == 'Y' || c == 'u' || c == 'U';
  if (strcmp(field, "month") == 0) return c == 'M' || c == 'L';
  if (strcmp(field, "day") == 0) return c == 'd';
  if (strcmp(field, "hour") == 0) return c == 'h' || c == 'H' || c == 'K' || c == 'k';
  if (strcmp(field, "minute") == 0) return c == 'm';
  if (strcmp(field, "second") == 0) return c == 's';
  if (strcmp(field, "dayPeriod") == 0) return c == 'B' || c == 'b';
  if (strcmp(field, "timeZoneName") == 0) return c == 'z' || c == 'Z' || c == 'O'
    || c == 'v' || c == 'V' || c == 'X' || c == 'x';
  return 0;
}

TsString *ts_intl_datetime_field(TsDateTimeFormat *f, TsString *field) {
  int32_t n = 0;
  const UChar *pattern = tsi_pattern(f, &n);
  const char *want = tsi_cstr(field);
  if (!pattern) return ts_str_new_lit("numeric");
  int quoted = 0;
  for (int32_t i = 0; i < n; i++) {
    if (pattern[i] == '\'') {
      quoted = !quoted;
      continue;
    }
    if (quoted || !tsi_field_letter(want, pattern[i])) continue;
    UChar c = pattern[i];
    int32_t j = i;
    while (j < n && pattern[j] == c) j++;
    int32_t width = j - i;
    if (strcmp(want, "timeZoneName") == 0) {
      if (c == 'O') return ts_str_new_lit(width >= 4 ? "longOffset" : "shortOffset");
      if (c == 'v' || c == 'V') return ts_str_new_lit(width >= 4 ? "longGeneric" : "shortGeneric");
      return ts_str_new_lit(width >= 4 ? "long" : "short");
    }
    if (strcmp(want, "dayPeriod") == 0) {
      if (width >= 5) return ts_str_new_lit("narrow");
      return ts_str_new_lit(width >= 4 ? "long" : "short");
    }
    if (strcmp(want, "weekday") == 0 || strcmp(want, "era") == 0
        || (strcmp(want, "month") == 0 && width >= 3)) {
      if (width >= 5) return ts_str_new_lit("narrow");
      return ts_str_new_lit(width >= 4 ? "long" : "short");
    }
    return ts_str_new_lit(width >= 2 ? "2-digit" : "numeric");
  }
  return ts_str_new_lit("numeric");
}

/// `format(date)`, where the argument is the milliseconds a `Date` holds.
///
/// The narrow no-break space CLDR 42 put in front of `AM` does not reach the
/// answer, because it does not reach node's: V8 writes U+0020 there and every
/// date this surface produces has to agree with it byte for byte. It is a
/// date-time behaviour and not a general one, `Intl.NumberFormat` keeping the
/// same character in French group separators in both engines, which is why
/// this is here rather than in `tsi_from_utf16`.
static TsString *tsi_datetime_write(UDateFormat *fmt, double ms) {
  UErrorCode err = U_ZERO_ERROR;
  UChar out[512];
  int32_t n = udat_format(fmt, (UDate)ms, out, 512, NULL, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  for (int32_t i = 0; i < n; i++) {
    if (out[i] == 0x202F) out[i] = 0x0020;
  }
  return tsi_from_utf16(out, n);
}

TsString *ts_intl_datetime_format(TsDateTimeFormat *f, double ms) {
  return tsi_datetime_write(f->fmt, ms);
}

/// `date.toLocaleString(locales, options)`, which is one formatter and one
/// format and no object left over.
///
/// Behind the slot this is what the number half measured at 68 milliseconds
/// against node's 1,181 for 200,000 calls: node resolves the locale, reads the
/// options and builds the pattern on every call, and here all three were
/// settled while compiling.
TsString *ts_intl_datetime_once(TsiDateShared **slot, double ms, TsString *tag,
                                TsString *skeleton, TsString *tz, TsString *keywords,
                                double hour12, double date_style, double time_style) {
  TsiLocale loc;
  int owned = 0;
  UDateFormat *fmt = tsi_datetime_shared(slot, tag, skeleton, tz, keywords, hour12,
                                         date_style, time_style, &loc, &owned);
  TsString *out = tsi_datetime_write(fmt, ms);
  if (owned) udat_close(fmt);
  return out;
}

/// Which of node's part names an ICU date field is.
///
/// The four hours and the three day periods are one name each here because
/// they are one option there: `h`, `H`, `K` and `k` are the four cycles of the
/// same field, and `a`, `b` and `B` are am/pm, midnight/noon and the locale's
/// own flexible period. A field ECMA-402 has no option for is a `literal`,
/// which is what a pattern this surface cannot produce would land on.
static const char *tsi_date_field(int32_t field, double unused) {
  (void)unused;
  switch (field) {
    case UDAT_ERA_FIELD: return "era";
    case UDAT_YEAR_FIELD:
    case UDAT_EXTENDED_YEAR_FIELD: return "year";
    case UDAT_YEAR_NAME_FIELD: return "yearName";
    case UDAT_RELATED_YEAR_FIELD: return "relatedYear";
    case UDAT_MONTH_FIELD:
    case UDAT_STANDALONE_MONTH_FIELD: return "month";
    case UDAT_DATE_FIELD: return "day";
    case UDAT_HOUR_OF_DAY1_FIELD:
    case UDAT_HOUR_OF_DAY0_FIELD:
    case UDAT_HOUR1_FIELD:
    case UDAT_HOUR0_FIELD: return "hour";
    case UDAT_MINUTE_FIELD: return "minute";
    case UDAT_SECOND_FIELD: return "second";
    case UDAT_FRACTIONAL_SECOND_FIELD: return "fractionalSecond";
    case UDAT_DAY_OF_WEEK_FIELD:
    case UDAT_DOW_LOCAL_FIELD:
    case UDAT_STANDALONE_DAY_FIELD: return "weekday";
    case UDAT_AM_PM_FIELD:
    case UDAT_AM_PM_MIDNIGHT_NOON_FIELD:
    case UDAT_FLEXIBLE_DAY_PERIOD_FIELD: return "dayPeriod";
    case UDAT_TIMEZONE_FIELD:
    case UDAT_TIMEZONE_RFC_FIELD:
    case UDAT_TIMEZONE_GENERIC_FIELD:
    case UDAT_TIMEZONE_SPECIAL_FIELD:
    case UDAT_TIMEZONE_LOCALIZED_GMT_OFFSET_FIELD:
    case UDAT_TIMEZONE_ISO_FIELD:
    case UDAT_TIMEZONE_ISO_LOCAL_FIELD: return "timeZoneName";
    default: return "literal";
  }
}

/// `formatToParts(date)`.
///
/// `udat_formatForFields` rather than the `UFormattedValue` walk the other two
/// take: a plain date format has no such value in ICU's C surface, only the
/// interval one does, so this is the field iterator instead. The gaps between
/// the fields are the literals, and the narrow no-break space is replaced
/// before anything is cut out of the text, so a part carries what `format`
/// wrote at the same offsets.
TsArray *ts_intl_datetime_parts(TsDateTimeFormat *f, double ms, const TsElemOps *ops) {
  UErrorCode err = U_ZERO_ERROR;
  UChar text[512];
  UFieldPositionIterator *it = ufieldpositer_open(&err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  int32_t len = udat_formatForFields(f->fmt, (UDate)ms, text, 512, it, &err);
  if (U_FAILURE(err)) {
    ufieldpositer_close(it);
    tsi_icu_failed(err);
  }
  for (int32_t i = 0; i < len; i++) {
    if (text[i] == 0x202F) text[i] = 0x0020;
  }
  TsiSpans spans;
  tsi_spans_open(&spans);
  int32_t from = 0, to = 0, field;
  while ((field = ufieldpositer_next(it, &from, &to)) >= 0) {
    tsi_span(&spans, from, to, tsi_date_field(field, 0));
  }
  ufieldpositer_close(it);
  TsArray *out = tsi_flatten_parts(text, len, &spans, ops);
  tsi_spans_close(&spans);
  return out;
}

/// `formatRange(a, b)`, which is ICU's date interval format.
///
/// The skeleton it takes is read back out of the pattern this format already
/// holds, which is what makes both ways in work: a `dateStyle` has no skeleton
/// of its own, and `udatpg_getSkeleton` answers one for the length pattern it
/// resolved to. `Sep 4 – 6, 2026` is what that buys over formatting twice.
/// The interval format, opened on the first range call and kept.
///
/// The skeleton it takes is read back out of the pattern this format already
/// holds, which is what makes both ways in work: a `dateStyle` has no skeleton
/// of its own, and `udatpg_getSkeleton` answers one for the length pattern it
/// resolved to.
static void tsi_datetime_interval(TsDateTimeFormat *f) {
  if (f->interval) return;
  UErrorCode err = U_ZERO_ERROR;
  int32_t pat = 0;
  const UChar *pattern = tsi_pattern(f, &pat);
  if (!pattern) tsi_icu_failed(U_INTERNAL_PROGRAM_ERROR);
  UDateTimePatternGenerator *gen = udatpg_open(f->locale.id, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UChar skel[128];
  int32_t n = udatpg_getSkeleton(gen, pattern, pat, skel, 128, &err);
  udatpg_close(gen);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UChar zone[192];
  int32_t zone_len = udat_getCalendar(f->fmt)
    ? ucal_getTimeZoneID(udat_getCalendar(f->fmt), zone, 192, &err)
    : 0;
  if (U_FAILURE(err)) {
    err = U_ZERO_ERROR;
    zone_len = 0;
  }
  f->interval = udtitvfmt_open(f->locale.id, skel, n,
                               zone_len > 0 ? zone : NULL, zone_len, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  f->interval_result = udtitvfmt_openResult(&err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
}

/// How many halves ICU reported, which is how a collapsed range is told from a
/// real one.
///
/// A range whose two ends fall in the same interval is one date, and the
/// standard says to write it the way `format` would. ICU writes it through the
/// interval format's own fallback pattern instead, which is not the same
/// pattern for every locale: `ja-JP` at `dateStyle: "full"` is `2026年9月4日`
/// from one and `2026/9/4` from the other.
static int32_t tsi_interval_halves(const UFormattedValue *v) {
  int32_t halves = 0;
  UErrorCode look = U_ZERO_ERROR;
  UConstrainedFieldPosition *spans = ucfpos_open(&look);
  ucfpos_constrainCategory(spans, UFIELD_CATEGORY_DATE_INTERVAL_SPAN, &look);
  while (U_SUCCESS(look) && ufmtval_nextPosition(v, spans, &look)) halves++;
  if (spans) ucfpos_close(spans);
  return halves;
}

TsString *ts_intl_datetime_format_range(TsDateTimeFormat *f, double from, double to) {
  UErrorCode err = U_ZERO_ERROR;
  tsi_datetime_interval(f);
  udtitvfmt_formatToResult(f->interval, (UDate)from, (UDate)to, f->interval_result, &err);
  const UFormattedValue *v = udtitvfmt_resultAsValue(f->interval_result, &err);
  if (tsi_interval_halves(v) < 2) return tsi_datetime_write(f->fmt, from);
  int32_t len = 0;
  const UChar *text = U_SUCCESS(err) ? ufmtval_getString(v, &len, &err) : NULL;
  if (!text) tsi_icu_failed(err);
  UChar fixed[512];
  int32_t take = len < 512 ? len : 512;
  memcpy(fixed, text, sizeof(UChar) * (size_t)take);
  for (int32_t i = 0; i < take; i++) {
    if (fixed[i] == 0x202F) fixed[i] = 0x0020;
  }
  return tsi_from_utf16(fixed, take);
}

/// The same range split into the pieces node names, each carrying which half
/// of the range it came from.
///
/// Simpler than the number half, which formats each side alone and lays its
/// fields over the span ICU reports: a date interval reports its fields and
/// its two spans over the *same* text, so a piece is the field covering it and
/// the source is the span covering it, with no reconstruction in between.
///
/// A collapsed range is one date and every piece of it is `shared`, which is
/// the same fallback `formatRange` takes and for the same reason.
TsArray *ts_intl_datetime_range_parts(TsDateTimeFormat *f, double from, double to,
                                      const TsElemOps *ops) {
  UErrorCode err = U_ZERO_ERROR;
  tsi_datetime_interval(f);
  udtitvfmt_formatToResult(f->interval, (UDate)from, (UDate)to, f->interval_result, &err);
  const UFormattedValue *v = udtitvfmt_resultAsValue(f->interval_result, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  int32_t len = 0;
  const UChar *raw = ufmtval_getString(v, &len, &err);
  if (U_FAILURE(err) || !raw) tsi_icu_failed(err);
  UChar text[512];
  int32_t take = len < 512 ? len : 512;
  memcpy(text, raw, sizeof(UChar) * (size_t)take);
  for (int32_t i = 0; i < take; i++) {
    if (text[i] == 0x202F) text[i] = 0x0020;
  }
  int32_t collapsed = tsi_interval_halves(v) < 2;
  TsiSpans fields;
  tsi_spans_open(&fields);
  TsiSpans sides;
  tsi_spans_open(&sides);
  if (collapsed) {
    // The text is the plain format's rather than the interval's, so the fields
    // are read off that one and every piece is shared.
    tsi_spans_close(&fields);
    tsi_spans_close(&sides);
    UFieldPositionIterator *it = ufieldpositer_open(&err);
    if (U_FAILURE(err)) tsi_icu_failed(err);
    take = udat_formatForFields(f->fmt, (UDate)from, text, 512, it, &err);
    if (U_FAILURE(err)) {
      ufieldpositer_close(it);
      tsi_icu_failed(err);
    }
    for (int32_t i = 0; i < take; i++) {
      if (text[i] == 0x202F) text[i] = 0x0020;
    }
    tsi_spans_open(&fields);
    int32_t a = 0, b = 0, field;
    while ((field = ufieldpositer_next(it, &a, &b)) >= 0) {
      tsi_span(&fields, a, b, tsi_date_field(field, 0));
    }
    ufieldpositer_close(it);
    tsi_spans_open(&sides);
  } else {
    UConstrainedFieldPosition *pos = ucfpos_open(&err);
    ucfpos_constrainCategory(pos, UFIELD_CATEGORY_DATE, &err);
    while (U_SUCCESS(err) && ufmtval_nextPosition(v, pos, &err)) {
      int32_t a = 0, b = 0;
      ucfpos_getIndexes(pos, &a, &b, &err);
      if (U_FAILURE(err)) break;
      tsi_span(&fields, a, b, tsi_date_field(ucfpos_getField(pos, &err), 0));
    }
    if (pos) ucfpos_close(pos);
    err = U_ZERO_ERROR;
    pos = ucfpos_open(&err);
    ucfpos_constrainCategory(pos, UFIELD_CATEGORY_DATE_INTERVAL_SPAN, &err);
    while (U_SUCCESS(err) && ufmtval_nextPosition(v, pos, &err)) {
      int32_t a = 0, b = 0;
      ucfpos_getIndexes(pos, &a, &b, &err);
      if (U_FAILURE(err)) break;
      tsi_span(&sides, a, b,
               ucfpos_getField(pos, &err) == 0 ? "startRange" : "endRange");
    }
    if (pos) ucfpos_close(pos);
  }
  TsArray *out = ts_array_new(tsi_elem_width(ops), 0, ops);
  int32_t at = 0;
  while (at < take) {
    int32_t owner = tsi_owner(&fields, at);
    int32_t side = tsi_owner(&sides, at);
    int32_t stop = at + 1;
    while (stop < take && tsi_owner(&fields, stop) == owner
           && tsi_owner(&sides, stop) == side) {
      stop++;
    }
    TsRecIntlRangePart *r = ts_alloc((int64_t)sizeof(TsRecIntlRangePart));
    r->type = ts_str_new_lit(owner < 0 ? "literal" : fields.at[owner].type);
    r->value = tsi_from_utf16(text + at, stop - at);
    r->source = ts_str_new_lit(side < 0 ? "shared" : sides.at[side].type);
    void *p = r;
    ts_store_ptr(ts_array_push_slot(out), p);
    at = stop;
  }
  tsi_spans_close(&fields);
  tsi_spans_close(&sides);
  return out;
}

TsArray *ts_intl_datetime_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_PATH_DATETIME);
}

TsArray *ts_intl_datetime_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_PATH_DATETIME);
}

// ----------------------------------------------------------------- segmenter

/// `Intl.Segmenter`, which is `ubrk_*`.
///
/// The second surface a table read out of node could not have reached: the
/// boundaries are the rules and node exposes only their answers.
struct TsSegmenter {
  int32_t rc;
  int32_t kind;
  int32_t granularity;
  TsiLocale locale;
};

/// What `segment(s)` answers, which is the input and the iterator over it.
///
/// The offsets are ICU's, and ICU counts UTF-16, so they are already the
/// indices node reports: a string here is UTF-8 and the index in a segment is
/// the one a program would use with `slice`, which this runtime counts in
/// UTF-16 too. Converting once and keeping the buffer is what makes
/// `containing` a lookup rather than a second conversion.
struct TsSegments {
  int32_t rc;
  int32_t kind;
  int32_t granularity;
  TsString *input;
  UChar *text;
  int32_t text_len;
  /// What was asked of the allocator, which is not `text_len`: the buffer is
  /// sized at one unit per input byte, which is the most UTF-8 can become, and
  /// the conversion writes fewer for anything outside ASCII. Freeing the
  /// written length instead is a size the allocator never handed out, which is
  /// what `--rc-check` traps on.
  int32_t text_cap;
  TsiLocale locale;
};

void ts_intl_segmenter_dup(void *v) {
  TsSegmenter *s = v;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a Segmenter whose count is already negative", s);
  if (s->kind != TS_OBJ_SEGMENTER)
    rc_fail("dup of a Segmenter with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_intl_segmenter_drop(void *v) {
  TsSegmenter *s = v;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a Segmenter whose count is already negative", s);
  if (s->kind != TS_OBJ_SEGMENTER)
    rc_fail("drop of a Segmenter with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  ts_free(s, (int64_t)sizeof(TsSegmenter));
}

TS_ELEM_OPS(ts_elem_segmenter, void, ts_intl_segmenter_dup, ts_intl_segmenter_drop);

void ts_intl_segments_dup(void *v) {
  TsSegments *s = v;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("dup of a Segments whose count is already negative", s);
  if (s->kind != TS_OBJ_SEGMENTS)
    rc_fail("dup of a Segments with a corrupt kind, probably already freed", s);
#endif
  s->rc++;
}

void ts_intl_segments_drop(void *v) {
  TsSegments *s = v;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (s->rc < 0) rc_fail("drop of a Segments whose count is already negative", s);
  if (s->kind != TS_OBJ_SEGMENTS)
    rc_fail("drop of a Segments with a corrupt kind, probably already freed", s);
#endif
  if (--s->rc > 0) return;
  if (s->input) ts_str_drop(s->input);
  if (s->text) ts_free(s->text, (int64_t)sizeof(UChar) * s->text_cap);
  ts_free(s, (int64_t)sizeof(TsSegments));
}

TS_ELEM_OPS(ts_elem_segments, void, ts_intl_segments_dup, ts_intl_segments_drop);

TsSegmenter *ts_intl_segmenter_new(TsString *tag, double granularity) {
  TsiLocale locale;
  tsi_locale_of(tag, TSI_PATH_SEGMENTER, &locale);
  TsSegmenter *s = ts_alloc((int64_t)sizeof(TsSegmenter));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_SEGMENTER;
  s->granularity = (int32_t)granularity;
  s->locale = locale;
  return s;
}

TsString *ts_intl_segmenter_locale(TsSegmenter *s) {
  return tsi_resolved_tag(s->locale.id, TSI_SURFACE_SEGMENTER);
}

TsSegments *ts_intl_segmenter_segment(TsSegmenter *s, TsString *input) {
  TsSegments *out = ts_alloc((int64_t)sizeof(TsSegments));
  memset(out, 0, sizeof *out);
  out->rc = 1;
  out->kind = TS_OBJ_SEGMENTS;
  out->granularity = s->granularity;
  out->locale = s->locale;
  out->input = input;
  if (input) ts_str_dup(input);
  int64_t bytes = input ? ts_str_bytes(input) : 0;
  // One UTF-16 unit per byte is the most any UTF-8 sequence becomes, so this
  // is a bound rather than a guess and the buffer is sized once.
  int32_t cap = (int32_t)bytes + 1;
  out->text_cap = cap;
  out->text = ts_alloc((int64_t)sizeof(UChar) * cap);
  const int32_t wrote = input ? tsi_units_of(tsi_bytes(input), bytes, out->text, cap) : 0;
  out->text_len = wrote;
  out->text[wrote] = 0;
  return out;
}

static UBreakIterator *tsi_break_open(const TsSegments *s) {
  static const UBreakIteratorType KINDS[3] = {
    UBRK_CHARACTER, UBRK_WORD, UBRK_SENTENCE,
  };
  UErrorCode err = U_ZERO_ERROR;
  UBreakIterator *b = ubrk_open(KINDS[s->granularity], s->locale.id,
                                s->text, s->text_len, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return b;
}

/// One segment as the record the compiler laid out.
///
/// Two shapes, because node's are two: `isWordLike` is a property of a word
/// segment and is not there at all under the other two granularities, so a
/// record carrying it always would print a key node does not have.
static void *tsi_segment_record(const TsSegments *s, int32_t from, int32_t to,
                                int32_t word_like) {
  TsString *piece = tsi_from_utf16(s->text + from, to - from);
  if (s->granularity == 1) {
    TsRecWordSegment *r = ts_alloc((int64_t)sizeof(TsRecWordSegment));
    r->index = (double)from;
    r->input = s->input;
    ts_str_dup(s->input);
    r->isWordLike = word_like ? 1 : 0;
    r->segment = piece;
    return r;
  }
  TsRecSegment *r = ts_alloc((int64_t)sizeof(TsRecSegment));
  r->index = (double)from;
  r->input = s->input;
  ts_str_dup(s->input);
  r->segment = piece;
  return r;
}

/// Every segment, which is what `for...of` and a spread both walk.
TsArray *ts_intl_segments_all(TsSegments *s, const TsElemOps *ops) {
  TsArray *out = ts_array_new(tsi_elem_width(ops), 0, ops);
  UBreakIterator *b = tsi_break_open(s);
  int32_t from = ubrk_first(b);
  for (int32_t to = ubrk_next(b); to != UBRK_DONE; from = to, to = ubrk_next(b)) {
    int32_t status = ubrk_getRuleStatus(b);
    void *rec = tsi_segment_record(s, from, to, status != UBRK_WORD_NONE);
    ts_store_ptr(ts_array_push_slot(out), rec);
  }
  ubrk_close(b);
  return out;
}

/// The segment holding an index, or nothing where the index is outside it.
void *ts_intl_segments_containing(TsSegments *s, double at) {
  if (!(at >= 0) || at >= (double)s->text_len) return NULL;
  int32_t want = (int32_t)at;
  UBreakIterator *b = tsi_break_open(s);
  int32_t to = ubrk_following(b, want);
  if (to == UBRK_DONE) to = s->text_len;
  int32_t from = ubrk_previous(b);
  if (from == UBRK_DONE) from = 0;
  // The status belongs to the boundary that ends the segment, so the iterator
  // is put back on it before it is read.
  ubrk_following(b, want);
  int32_t status = ubrk_getRuleStatus(b);
  ubrk_close(b);
  return tsi_segment_record(s, from, to, status != UBRK_WORD_NONE);
}

TsArray *ts_intl_segmenter_supported_one(TsString *tag) {
  return tsi_supported_one(tag, TSI_PATH_SEGMENTER);
}

TsArray *ts_intl_segmenter_supported_many(TsArray *tags) {
  return tsi_supported_many(tags, TSI_PATH_SEGMENTER);
}

// ------------------------------------------------------------ duration format
//
// `Intl.DurationFormat`, which ICU has no single call for: a duration is a
// list of measure-unit numbers joined by the *unit* list format, and the hours,
// minutes and seconds may collapse into one `5:06:07.008` instead. So this is
// `unumf` per unit and `ulistfmt` over the results, which is what V8 does with
// the same two libraries.
//
// The options are folded while compiling, as everywhere else here: `styles` is
// ten characters, one per unit in the standard's own order, and `shown` is ten
// more. A member's whole option bag is two constant strings and a number.

// The ten units, in the order the standard lists them, under the names ICU's
// measure-unit skeleton stems use.
static const char *const TSI_DUR_UNITS[10] = {
  "year", "month", "week", "day", "hour",
  "minute", "second", "millisecond", "microsecond", "nanosecond",
};

// How many of a second each unit below it is worth, for the fraction the
// digital rendering folds them into.
static const double TSI_DUR_SUB[3] = { 1e3, 1e6, 1e9 };

struct TsDurationFormat {
  int32_t rc;
  int32_t kind;
  /// Ten codes, one per unit: `l` long, `s` short, `n` narrow, `u` numeric,
  /// `d` 2-digit. A unit whose code is one of the last two is written in the
  /// digital run rather than as a list item.
  TsString *styles;
  /// Ten more: `a` for a unit shown only where it has a value, `w` for one
  /// shown whatever it holds.
  TsString *shown;
  /// What the call wrote for `fractionalDigits`, or -1 for the trimmed
  /// default, which writes as many as the sub-second units need and no
  /// trailing zero.
  double frac;
  /// Which of the four the call wrote, which is what the list is joined at:
  /// the per-unit widths do not move it.
  int32_t style;
  UListFormatter *list;
  UFormattedList *list_result;
  TsiLocale locale;
};

void ts_intl_duration_dup(void *v) {
  TsDurationFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("dup of a DurationFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_DURATION_FORMAT)
    rc_fail("dup of a DurationFormat with a corrupt kind, probably already freed", f);
#endif
  f->rc++;
}

void ts_intl_duration_drop(void *v) {
  TsDurationFormat *f = v;
  if (!f || f->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (f->rc < 0) rc_fail("drop of a DurationFormat whose count is already negative", f);
  if (f->kind != TS_OBJ_DURATION_FORMAT)
    rc_fail("drop of a DurationFormat with a corrupt kind, probably already freed", f);
#endif
  if (--f->rc > 0) return;
  if (f->list_result) ulistfmt_closeResult(f->list_result);
  if (f->list) ulistfmt_close(f->list);
  if (f->styles) ts_str_drop(f->styles);
  if (f->shown) ts_str_drop(f->shown);
  ts_free(f, (int64_t)sizeof(TsDurationFormat));
}

TS_ELEM_OPS(ts_elem_duration_format, void, ts_intl_duration_dup, ts_intl_duration_drop);

TsDurationFormat *ts_intl_duration_new(TsString *tag, TsString *styles, TsString *shown,
                                       double frac, double style) {
  TsDurationFormat *f = ts_alloc((int64_t)sizeof(TsDurationFormat));
  memset(f, 0, sizeof *f);
  f->rc = 1;
  f->kind = TS_OBJ_DURATION_FORMAT;
  tsi_locale_of(tag, TSI_PATH_DURATION, &f->locale);
  f->styles = styles;
  if (styles) ts_str_dup(styles);
  f->shown = shown;
  if (shown) ts_str_dup(shown);
  f->frac = frac;
  f->style = (int32_t)style;
  return f;
}

TsString *ts_intl_duration_locale(TsDurationFormat *f) {
  return tsi_resolved_tag(f->locale.id, TSI_SURFACE_DURATION);
}

TsString *ts_intl_duration_numbering(TsDurationFormat *f) {
  return tsi_numbering_of(f->locale.id);
}

/// The list format the items are joined with, which is the unit list at the
/// width the style asks for. `digital` joins as `short` does, its own run
/// already being one item.
static UListFormatter *tsi_duration_list(TsDurationFormat *f) {
  if (f->list) return f->list;
  // The `style` option and not the per-unit widths: `{ years: "narrow" }`
  // still joins with the short list, and `digital` joins as short does.
  static const UListFormatterWidth WIDTHS[4] = {
    ULISTFMT_WIDTH_WIDE, ULISTFMT_WIDTH_SHORT, ULISTFMT_WIDTH_NARROW,
    ULISTFMT_WIDTH_SHORT,
  };
  UListFormatterWidth width = WIDTHS[f->style & 3];
  UErrorCode err = U_ZERO_ERROR;
  f->list = ulistfmt_openForType(f->locale.id, ULISTFMT_TYPE_UNITS, width, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  f->list_result = ulistfmt_openResult(&err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return f->list;
}

/// One piece of a formatted duration: where it sits, what node calls it, and
/// which unit it belongs to.
typedef struct {
  int32_t from;
  int32_t to;
  const char *type;
  /// The unit this piece is part of, or -1 for the text the list put between
  /// two of them. The list separators are the only pieces node leaves the key
  /// off entirely.
  int32_t unit;
} TsiDurPiece;

/// What one unit's own number contributed, in the positions it occupies inside
/// its own text rather than inside the joined result.
typedef struct {
  int32_t count;
  TsiDurPiece at[24];
} TsiDurSpans;

/// The fields of one measure-unit number, read off the result ICU already has.
static void tsi_duration_fields(const UFormattedValue *v, int unit, double value,
                                TsiDurSpans *out) {
  out->count = 0;
  UErrorCode err = U_ZERO_ERROR;
  UConstrainedFieldPosition *pos = ucfpos_open(&err);
  ucfpos_constrainCategory(pos, UFIELD_CATEGORY_NUMBER, &err);
  while (U_SUCCESS(err) && ufmtval_nextPosition(v, pos, &err) && out->count < 24) {
    int32_t from = 0, to = 0;
    ucfpos_getIndexes(pos, &from, &to, &err);
    if (U_FAILURE(err)) break;
    TsiDurPiece *p = &out->at[out->count++];
    p->from = from;
    p->to = to;
    p->type = tsi_number_field(ucfpos_getField(pos, &err), value);
    p->unit = unit;
  }
  if (pos) ucfpos_close(pos);
}

/// One unit written as its own measure, which is the skeleton this project
/// already builds for `{ style: "unit" }` with the width the code names.
static int32_t tsi_duration_unit(TsDurationFormat *f, int at, double value, int width_code,
                                 TsiDurSpans *spans, UChar *out, int32_t cap) {
  char skeleton[96];
  const char *width = width_code == 'l' ? "unit-width-full-name"
                    : width_code == 'n' ? "unit-width-narrow"
                                        : "unit-width-short";
  snprintf(skeleton, sizeof skeleton, "unit/%s %s", TSI_DUR_UNITS[at], width);
  UChar skel[96];
  UErrorCode err = U_ZERO_ERROR;
  int32_t skel_len = 0;
  u_strFromUTF8(skel, 96, &skel_len, skeleton, -1, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UNumberFormatter *nf =
    unumf_openForSkeletonAndLocale(skel, skel_len, f->locale.id, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UFormattedNumber *r = unumf_openResult(&err);
  if (U_FAILURE(err)) {
    unumf_close(nf);
    tsi_icu_failed(err);
  }
  unumf_formatDouble(nf, value, r, &err);
  if (spans) {
    UErrorCode look = U_ZERO_ERROR;
    const UFormattedValue *v = unumf_resultAsValue(r, &look);
    if (U_SUCCESS(look)) tsi_duration_fields(v, at, value, spans);
  }
  int32_t n = unumf_resultToString(r, out, cap, &err);
  unumf_closeResult(r);
  unumf_close(nf);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return n;
}

/// One integer of the digital run, written in the locale's own digits with the
/// minimum width the style asks for and no grouping.
static int32_t tsi_duration_digits(TsDurationFormat *f, double value, int least,
                                   int unit, TsiDurSpans *spans, UChar *out,
                                   int32_t cap) {
  char skeleton[64];
  snprintf(skeleton, sizeof skeleton, "integer-width/%s group-off",
           least >= 2 ? "*00" : "*0");
  UChar skel[64];
  UErrorCode err = U_ZERO_ERROR;
  int32_t skel_len = 0;
  u_strFromUTF8(skel, 64, &skel_len, skeleton, -1, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UNumberFormatter *nf =
    unumf_openForSkeletonAndLocale(skel, skel_len, f->locale.id, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UFormattedNumber *r = unumf_openResult(&err);
  if (U_FAILURE(err)) {
    unumf_close(nf);
    tsi_icu_failed(err);
  }
  unumf_formatDouble(nf, value, r, &err);
  if (spans) {
    UErrorCode look = U_ZERO_ERROR;
    const UFormattedValue *v = unumf_resultAsValue(r, &look);
    if (U_SUCCESS(look)) tsi_duration_fields(v, unit, value, spans);
  }
  int32_t n = unumf_resultToString(r, out, cap, &err);
  unumf_closeResult(r);
  unumf_close(nf);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return n;
}

/// The seconds of the digital run, which carry whatever the three units below
/// them are worth as a fraction.
static int32_t tsi_duration_seconds(TsDurationFormat *f, const double *v, int least,
                                    TsiDurSpans *spans, UChar *out, int32_t cap) {
  double whole = v[6];
  double fraction = 0;
  for (int i = 0; i < 3; i++) fraction += v[7 + i] / TSI_DUR_SUB[i];
  int32_t digits = (int32_t)f->frac;
  char skeleton[96];
  if (f->frac < 0) {
    // The default writes what the sub-second units need and no trailing zero,
    // which is nine places trimmed rather than a count the call chose.
    snprintf(skeleton, sizeof skeleton, "integer-width/%s group-off rounding-mode-down .#########",
             least >= 2 ? "*00" : "*0");
  } else if (digits <= 0) {
    // `.` with no places after it is not a stem ICU reads, and nought places
    // is what `precision-integer` says.
    snprintf(skeleton, sizeof skeleton, "integer-width/%s group-off rounding-mode-down precision-integer",
             least >= 2 ? "*00" : "*0");
  } else {
    char places[16];
    for (int32_t i = 0; i < digits && i < 9; i++) places[i] = '0';
    places[digits < 9 ? digits : 9] = 0;
    snprintf(skeleton, sizeof skeleton, "integer-width/%s group-off rounding-mode-down .%s",
             least >= 2 ? "*00" : "*0", places);
  }
  UChar skel[96];
  UErrorCode err = U_ZERO_ERROR;
  int32_t skel_len = 0;
  u_strFromUTF8(skel, 96, &skel_len, skeleton, -1, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UNumberFormatter *nf =
    unumf_openForSkeletonAndLocale(skel, skel_len, f->locale.id, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  UFormattedNumber *r = unumf_openResult(&err);
  if (U_FAILURE(err)) {
    unumf_close(nf);
    tsi_icu_failed(err);
  }
  unumf_formatDouble(nf, whole + fraction, r, &err);
  if (spans) {
    UErrorCode look = U_ZERO_ERROR;
    const UFormattedValue *value = unumf_resultAsValue(r, &look);
    if (U_SUCCESS(look)) tsi_duration_fields(value, 6, whole + fraction, spans);
  }
  int32_t n = unumf_resultToString(r, out, cap, &err);
  unumf_closeResult(r);
  unumf_close(nf);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return n;
}

/// Which units the digital run covers, and whether there is one at all.
///
/// The run starts at the first unit written `numeric` or `2-digit` and reaches
/// the seconds, the three below those folding into the fraction. A unit before
/// it is an ordinary list item.
static int tsi_duration_run(const char *codes, int *from) {
  for (int i = 0; i < 10; i++) {
    if (codes[i] == 'u' || codes[i] == 'd') {
      *from = i;
      return 1;
    }
  }
  *from = 10;
  return 0;
}

/// The digital run as one piece of text.
///
/// Once a unit is written `numeric` or `2-digit` the run exists, and then it
/// reaches the seconds whatever the duration holds: `{ hours: "2-digit" }` of
/// five days is `5 days, 00:00:00`, three numbers for a duration that named
/// none of them. So there is no question here of whether a unit shows, only of
/// how many digits it takes.
static int32_t tsi_duration_clock(TsDurationFormat *f, const double *v, int from,
                                  int negative, int *dropped, TsiDurSpans *spans,
                                  UChar *out, int32_t cap) {
  const char *codes = tsi_cstr(f->styles);
  const char *shown = tsi_cstr(f->shown);
  *dropped = 0;
  if (spans) spans->count = 0;
  int32_t used = 0;
  int wrote = 0;
  for (int i = from; i <= 6; i++) {
    // A leading unit with nothing in it and nothing asking for it is dropped,
    // which is what `hoursDisplay: "auto"` of five minutes leaves out. Only a
    // leading one: once something is written every later unit is written too,
    // `0:05:03` having a zero hour that `05:03` does not.
    if (!wrote && i < 6 && v[i] == 0 && shown[i] != 'w') {
      *dropped = 1;
      continue;
    }
    if (wrote && used < cap) {
      if (spans && spans->count < 24) {
        TsiDurPiece *p = &spans->at[spans->count++];
        p->from = used;
        p->to = used + 1;
        p->type = "literal";
        // The colon between two numbers of the run carries no unit, as the
        // list separator between two items does not.
        p->unit = -1;
      }
      out[used++] = ':';
    }
    // The first number of the run is written as it stands, so a negative
    // duration takes the locale's own minus sign there rather than a hyphen
    // this could have put in front of the text. Every later one is a
    // magnitude, the sign being the duration's and not each unit's.
    double value = v[i] < 0 ? -v[i] : v[i];
    if (!wrote && negative) value = -value;
    int least = codes[i] == 'd' ? 2 : (wrote ? 2 : 1);
    TsiDurSpans own;
    int32_t at_start = used;
    if (i == 6) {
      double seconds[10];
      for (int j = 0; j < 10; j++) seconds[j] = v[j] < 0 ? -v[j] : v[j];
      if (!wrote && negative) seconds[6] = -seconds[6];
      used += tsi_duration_seconds(f, seconds, least, spans ? &own : NULL, out + used,
                                   cap - used);
    } else {
      used += tsi_duration_digits(f, value, least, i, spans ? &own : NULL, out + used,
                                  cap - used);
    }
    if (spans) {
      for (int32_t k = 0; k < own.count && spans->count < 24; k++) {
        TsiDurPiece *p = &spans->at[spans->count++];
        *p = own.at[k];
        p->from += at_start;
        p->to += at_start;
      }
    }
    wrote = 1;
  }
  return used;
}

/// `format(duration)`, which is the list of what each unit says.
///
/// The ten values arrive as ten doubles and `written` says which of them the
/// call wrote, because a duration that wrote nothing at all is a `TypeError`
/// where one that wrote a zero is the empty string.
TsString *ts_intl_duration_format(TsDurationFormat *f, double v0, double v1, double v2,
                                  double v3, double v4, double v5, double v6,
                                  double v7, double v8, double v9) {
  double v[10] = { v0, v1, v2, v3, v4, v5, v6, v7, v8, v9 };
  // A field the duration does not name arrives as the reserved NaN an
  // optional number is, which is how a layout that has the slot and never
  // wrote it says so. A record naming none of the ten at all is a
  // `TypeError`, where one naming a zero is the empty string.
  int written = 0;
  for (int i = 0; i < 10; i++) {
    if (isnan(v[i])) {
      v[i] = 0;
    } else {
      written = 1;
    }
  }
  if (!written) {
    tsi_throw_named("TypeError", "Invalid duration format options");
  }
  // Every field of a duration shares one sign, which is the standard's rule
  // rather than a limit here: `{ hours: -1, minutes: 30 }` is a `RangeError`
  // in node too.
  int negative = 0;
  int positive = 0;
  for (int i = 0; i < 10; i++) {
    if (v[i] < 0) negative = 1;
    if (v[i] > 0) positive = 1;
  }
  if (negative && positive) {
    tsi_throw_named("RangeError", "Invalid duration field value");
  }
  const char *codes = tsi_cstr(f->styles);
  const char *shown = tsi_cstr(f->shown);
  int from = 10;
  int digital = tsi_duration_run(codes, &from);
  UChar text[1024];
  const UChar *items[11];
  int32_t lens[11];
  int32_t n = 0;
  int32_t used = 0;
  for (int i = 0; i < (digital ? from : 10); i++) {
    double value = v[i] < 0 ? -v[i] : v[i];
    if (value == 0 && shown[i] != 'w') continue;
    // The sign rides on the first thing written, so it is the locale's own
    // minus in the locale's own place rather than a hyphen in front.
    if (n == 0 && negative) value = -value;
    items[n] = text + used;
    lens[n] = tsi_duration_unit(f, i, value, codes[i], NULL, text + used,
                                (int32_t)(sizeof text / sizeof(UChar)) - used);
    used += lens[n];
    n++;
  }
  if (digital) {
    UChar clock[128];
    int dropped = 0;
    int32_t clock_len =
      tsi_duration_clock(f, v, from, negative && n == 0, &dropped, NULL, clock, 128);
    if (clock_len > 0) {
      // A run that dropped its leading unit joins the item before it with a
      // colon rather than through the list: `{ hoursDisplay: "auto" }` of five
      // days is `5 days:00:00` in node, where an hour that is shown gives
      // `5 days, 2:07:00`. The colon is the separator the dropped unit would
      // have carried.
      if (dropped && n > 0) {
        text[used++] = ':';
        memcpy(text + used, clock, sizeof(UChar) * (size_t)clock_len);
        used += clock_len;
        lens[n - 1] = (int32_t)(text + used - items[n - 1]);
      } else {
        memcpy(text + used, clock, sizeof(UChar) * (size_t)clock_len);
        items[n] = text + used;
        lens[n] = clock_len;
        used += clock_len;
        n++;
      }
    }
  }
  if (n == 0) return ts_str_new_lit("");
  if (n == 1) return tsi_from_utf16(items[0], lens[0]);
  UErrorCode err = U_ZERO_ERROR;
  UListFormatter *list = tsi_duration_list(f);
  UChar out[1152];
  int32_t out_len = ulistfmt_format(list, items, lens, n, out, 1152, &err);
  if (U_FAILURE(err)) tsi_icu_failed(err);
  return tsi_from_utf16(out, out_len);
}

/// `formatToParts(duration)`, which is the same walk with the pieces named.
///
/// Each item is formatted on its own and keeps the fields ICU reported inside
/// it; the list is then formatted over the same items and its `element` spans
/// say where each one landed. Laying the first over the second is what the
/// number range does, and for the same reason: a list separator is text no
/// item owns, and node leaves the `unit` key off exactly there.
TsArray *ts_intl_duration_parts(TsDurationFormat *f, double v0, double v1, double v2,
                                double v3, double v4, double v5, double v6, double v7,
                                double v8, double v9, const TsElemOps *ops) {
  double v[10] = { v0, v1, v2, v3, v4, v5, v6, v7, v8, v9 };
  int written = 0;
  for (int i = 0; i < 10; i++) {
    if (isnan(v[i])) {
      v[i] = 0;
    } else {
      written = 1;
    }
  }
  if (!written) {
    tsi_throw_named("TypeError", "Invalid duration format options");
  }
  int negative = 0;
  int positive = 0;
  for (int i = 0; i < 10; i++) {
    if (v[i] < 0) negative = 1;
    if (v[i] > 0) positive = 1;
  }
  if (negative && positive) {
    tsi_throw_named("RangeError", "Invalid duration field value");
  }
  const char *codes = tsi_cstr(f->styles);
  const char *shown = tsi_cstr(f->shown);
  int from = 10;
  int digital = tsi_duration_run(codes, &from);
  UChar text[1024];
  const UChar *items[11];
  int32_t lens[11];
  TsiDurSpans owned[11];
  int32_t n = 0;
  int32_t used = 0;
  for (int i = 0; i < (digital ? from : 10); i++) {
    double value = v[i] < 0 ? -v[i] : v[i];
    if (value == 0 && shown[i] != 'w') continue;
    if (n == 0 && negative) value = -value;
    items[n] = text + used;
    lens[n] = tsi_duration_unit(f, i, value, codes[i], &owned[n], text + used,
                                (int32_t)(sizeof text / sizeof(UChar)) - used);
    used += lens[n];
    n++;
  }
  int joined = 0;
  if (digital) {
    UChar clock[128];
    TsiDurSpans own;
    int dropped = 0;
    int32_t clock_len =
      tsi_duration_clock(f, v, from, negative && n == 0, &dropped, &own, clock, 128);
    if (clock_len > 0 && dropped && n > 0) {
      // The colon-joined shape, where the run is part of the item before it.
      TsiDurSpans *last = &owned[n - 1];
      int32_t base = lens[n - 1];
      if (last->count < 24) {
        TsiDurPiece *p = &last->at[last->count++];
        p->from = base;
        p->to = base + 1;
        p->type = "literal";
        p->unit = -1;
      }
      text[used++] = ':';
      memcpy(text + used, clock, sizeof(UChar) * (size_t)clock_len);
      used += clock_len;
      for (int32_t k = 0; k < own.count && last->count < 24; k++) {
        TsiDurPiece *p = &last->at[last->count++];
        *p = own.at[k];
        p->from += base + 1;
        p->to += base + 1;
      }
      lens[n - 1] = (int32_t)(text + used - items[n - 1]);
      joined = 1;
    } else if (clock_len > 0) {
      memcpy(text + used, clock, sizeof(UChar) * (size_t)clock_len);
      items[n] = text + used;
      lens[n] = clock_len;
      owned[n] = own;
      used += clock_len;
      n++;
    }
  }
  (void)joined;
  TsArray *out = ts_array_new(tsi_elem_width(ops), 0, ops);
  if (n == 0) return out;
  // One item is its own text, the list having nothing to put between.
  UChar result[1152];
  int32_t result_len = 0;
  int32_t starts[11];
  if (n == 1) {
    memcpy(result, items[0], sizeof(UChar) * (size_t)lens[0]);
    result_len = lens[0];
    starts[0] = 0;
  } else {
    UErrorCode err = U_ZERO_ERROR;
    UListFormatter *list = tsi_duration_list(f);
    ulistfmt_formatStringsToResult(list, items, lens, n, f->list_result, &err);
    const UFormattedValue *lv = ulistfmt_resultAsValue(f->list_result, &err);
    if (U_FAILURE(err)) tsi_icu_failed(err);
    const UChar *joined_text = ufmtval_getString(lv, &result_len, &err);
    if (U_FAILURE(err) || !joined_text) tsi_icu_failed(err);
    if (result_len > 1152) result_len = 1152;
    memcpy(result, joined_text, sizeof(UChar) * (size_t)result_len);
    for (int32_t i = 0; i < n; i++) starts[i] = -1;
    UConstrainedFieldPosition *pos = ucfpos_open(&err);
    ucfpos_constrainCategory(pos, UFIELD_CATEGORY_LIST, &err);
    int32_t seen = 0;
    while (U_SUCCESS(err) && ufmtval_nextPosition(lv, pos, &err) && seen < n) {
      if (ucfpos_getField(pos, &err) != ULISTFMT_ELEMENT_FIELD) continue;
      int32_t a = 0, b = 0;
      ucfpos_getIndexes(pos, &a, &b, &err);
      if (U_FAILURE(err)) break;
      starts[seen++] = a;
    }
    if (pos) ucfpos_close(pos);
  }
  // The pieces, laid over the joined text. ICU reports a number's integer
  // field as the whole of `1,500` and the group separator as a field inside
  // it, so the innermost owner of a position is the part, which is what
  // `tsi_span` and `tsi_owner` already answer.
  TsiSpans spans;
  tsi_spans_open(&spans);
  for (int32_t i = 0; i < n; i++) {
    if (starts[i] < 0) continue;
    for (int32_t k = 0; k < owned[i].count; k++) {
      tsi_span(&spans, owned[i].at[k].from + starts[i], owned[i].at[k].to + starts[i],
               owned[i].at[k].type);
    }
  }
  // Which unit each character belongs to, so the text between two fields of
  // one item keeps that item's unit and the text between two items does not.
  int32_t belongs[1152];
  for (int32_t i = 0; i < result_len && i < 1152; i++) belongs[i] = -1;
  for (int32_t i = 0; i < n; i++) {
    if (starts[i] < 0) continue;
    int32_t unit = -1;
    for (int32_t k = 0; k < owned[i].count; k++) {
      if (owned[i].at[k].unit >= 0) {
        unit = owned[i].at[k].unit;
        break;
      }
    }
    for (int32_t c = starts[i]; c < starts[i] + lens[i] && c < result_len; c++) {
      belongs[c] = unit;
    }
  }
  // A run joined into the item before it keeps each half's own unit, so the
  // per-piece answer wins over the item's wherever there is one.
  for (int32_t i = 0; i < n; i++) {
    if (starts[i] < 0) continue;
    for (int32_t k = 0; k < owned[i].count; k++) {
      // A piece that belongs to no unit takes the key off rather than
      // inheriting the item's: the colon between two numbers of the digital
      // run has none, as the list separator between two items has none.
      for (int32_t c = owned[i].at[k].from + starts[i];
           c < owned[i].at[k].to + starts[i] && c < result_len; c++) {
        belongs[c] = owned[i].at[k].unit;
      }
    }
  }
  int32_t at = 0;
  while (at < result_len) {
    int32_t owner = tsi_owner(&spans, at);
    // A run stops where its owner changes and, for the text no field covers,
    // where the unit does: that is what separates the `, ` between two items
    // from the space inside one.
    int32_t stop = at + 1;
    while (stop < result_len && tsi_owner(&spans, stop) == owner
           && belongs[stop] == belongs[at]) {
      stop++;
    }
    TsRecIntlRelativePart *r = ts_alloc((int64_t)sizeof(TsRecIntlRelativePart));
    r->type = ts_str_new_lit(owner < 0 ? "literal" : spans.at[owner].type);
    r->value = tsi_from_utf16(result + at, stop - at);
    r->present = TSI_REL_HAS_TYPE | TSI_REL_HAS_VALUE;
    if (belongs[at] >= 0) {
      r->unit = ts_str_new_lit(TSI_DUR_UNITS[belongs[at]]);
      r->present |= TSI_REL_HAS_UNIT;
    } else {
      r->unit = NULL;
    }
    void *p = r;
    ts_store_ptr(ts_array_push_slot(out), p);
    at = stop;
  }
  tsi_spans_close(&spans);
  return out;
}

// -------------------------------------------------------------------- locale
//
// `Intl.Locale`, which is a tag rather than a formatter: every member of it is
// a question `uloc_*` answers about the identifier, and the only state is the
// identifier itself. It is the one surface here that opens nothing.

struct TsLocale {
  int32_t rc;
  int32_t kind;
  /// ICU's own spelling, which is what every `uloc_` call takes.
  char id[ULOC_FULLNAME_CAPACITY * 2];
};

void ts_intl_locale_dup(void *v) {
  TsLocale *l = v;
  if (!l || l->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (l->rc < 0) rc_fail("dup of a Locale whose count is already negative", l);
  if (l->kind != TS_OBJ_LOCALE)
    rc_fail("dup of a Locale with a corrupt kind, probably already freed", l);
#endif
  l->rc++;
}

void ts_intl_locale_drop(void *v) {
  TsLocale *l = v;
  if (!l || l->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (l->rc < 0) rc_fail("drop of a Locale whose count is already negative", l);
  if (l->kind != TS_OBJ_LOCALE)
    rc_fail("drop of a Locale with a corrupt kind, probably already freed", l);
#endif
  if (--l->rc > 0) return;
  ts_free(l, (int64_t)sizeof(TsLocale));
}

TS_ELEM_OPS(ts_elem_locale, void, ts_intl_locale_dup, ts_intl_locale_drop);

static TsLocale *tsi_locale_hold(const char *id) {
  TsLocale *l = ts_alloc((int64_t)sizeof(TsLocale));
  memset(l, 0, sizeof *l);
  l->rc = 1;
  l->kind = TS_OBJ_LOCALE;
  snprintf(l->id, sizeof l->id, "%s", id);
  return l;
}

/// `new Intl.Locale(tag, options)`, where the options set a keyword each.
///
/// The tag is held as ICU spells it and every member reads it back, so the
/// options are folded into the identifier here rather than kept beside it:
/// `new Intl.Locale("de", { calendar: "buddhist" })` is `de@calendar=buddhist`
/// and answers `buddhist` from the same call every other tag does.
TsLocale *ts_intl_locale_new(TsString *tag, TsString *keywords) {
  if (!tsi_structural(tsi_cstr(tag), (size_t)ts_str_bytes(tag))) {
    tsi_throw_named("RangeError", "Incorrect locale information provided");
  }
  char id[ULOC_FULLNAME_CAPACITY * 2];
  UErrorCode err = U_ZERO_ERROR;
  // An empty identifier is not a failure: `und` is the root locale and ICU
  // spells it with nothing at all, which every `uloc_` call takes.
  uloc_forLanguageTag(tsi_cstr(tag), id, sizeof id, NULL, &err);
  if (U_FAILURE(err)) {
    tsi_throw_named("RangeError", "Incorrect locale information provided");
  }
  // Set here rather than through `tsi_apply_keywords`, which is the
  // formatters' own and drops two of these on purpose: the hour cycle is
  // applied after a styled pattern has been read without it, and a collation
  // reaches a collator through `ucol_open` rather than through the tag. A
  // locale carries every keyword it was given, those two included.
  if (keywords && ts_str_bytes(keywords) > 0) {
    char text[256];
    snprintf(text, sizeof text, "%s", tsi_cstr(keywords));
    char *at = text;
    while (at && *at) {
      char *end = strchr(at, ';');
      if (end) *end = 0;
      char *eq = strchr(at, '=');
      if (eq) {
        *eq = 0;
        UErrorCode one = U_ZERO_ERROR;
        uloc_setKeywordValue(at, eq + 1, id, sizeof id, &one);
      }
      at = end ? end + 1 : NULL;
    }
  }
  return tsi_locale_hold(id);
}

/// The identifier as BCP-47 spells it, which is what `toString` answers.
///
/// Named apart from `tsi_locale_tag`, which is the same question about a
/// `TsiLocale` a formatter resolved rather than about a raw identifier.
static TsString *tsi_bcp47_of(const char *id) {
  char tag[ULOC_FULLNAME_CAPACITY * 2];
  UErrorCode err = U_ZERO_ERROR;
  uloc_toLanguageTag(id, tag, sizeof tag, true, &err);
  if (U_FAILURE(err)) return ts_str_new_lit("und");
  return ts_str_new_lit(tag);
}

TsString *ts_intl_locale_string(TsLocale *l) {
  return tsi_bcp47_of(l->id);
}

/// The tag with its extensions taken off, which is what `baseName` is.
TsString *ts_intl_locale_base(TsLocale *l) {
  char base[ULOC_FULLNAME_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  uloc_getBaseName(l->id, base, sizeof base, &err);
  if (U_FAILURE(err)) return ts_str_new_lit("und");
  return tsi_bcp47_of(base);
}

/// One of the three subtags a name is made of, or nothing where the tag has
/// none: `new Intl.Locale("en").region` is `undefined` and not the empty
/// string, which is what the absent pointer says here.
TsString *ts_intl_locale_part(TsLocale *l, double which) {
  char out[ULOC_FULLNAME_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  int32_t n = 0;
  switch ((int)which) {
    case 0: n = uloc_getLanguage(l->id, out, sizeof out, &err); break;
    case 1: n = uloc_getScript(l->id, out, sizeof out, &err); break;
    case 2: n = uloc_getCountry(l->id, out, sizeof out, &err); break;
    default: {
      n = uloc_getVariant(l->id, out, sizeof out, &err);
      if (U_FAILURE(err) || n <= 0) return NULL;
      for (int32_t i = 0; i < n; i++) {
        if (out[i] == '_') out[i] = '-';
        else if (out[i] >= 'A' && out[i] <= 'Z') out[i] = (char)(out[i] - 'A' + 'a');
      }
      return ts_str_new_lit(out);
    }
  }
  if (U_FAILURE(err)) return NULL;
  // The root locale is the empty identifier and its language is `und`, which
  // is the name BCP-47 gives it. A script or a region the tag does not carry
  // is absent rather than empty, which is `undefined` there.
  if (n <= 0) return (int)which == 0 ? ts_str_new_lit("und") : NULL;
  return ts_str_new_lit(out);
}

/// A keyword the tag carries, under the BCP-47 name for its value rather than
/// ICU's: `calendar=gregorian` is `gregory` and `collation=phonebook` is
/// `phonebk`, which is the same pair `timezoneTypes.res` holds either way of.
TsString *ts_intl_locale_keyword(TsLocale *l, TsString *key) {
  char value[ULOC_KEYWORDS_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  int32_t n = uloc_getKeywordValue(l->id, tsi_cstr(key), value, sizeof value, &err);
  if (U_FAILURE(err) || n <= 0) return NULL;
  const char *bcp = uloc_toUnicodeLocaleType(tsi_cstr(key), value);
  return ts_str_new_lit(bcp ? bcp : value);
}

/// `numeric`, which is the one keyword ECMA-402 reports as a boolean.
int32_t ts_intl_locale_numeric(TsLocale *l) {
  // An absent keyword and one written with no value both answer nothing from
  // `uloc_getKeywordValue`, and they are not the same: `-u-kn` is true and no
  // `kn` at all is false. So the keywords are enumerated to tell them apart.
  UErrorCode err = U_ZERO_ERROR;
  UEnumeration *keys = uloc_openKeywords(l->id, &err);
  int found = 0;
  const char *key;
  while (keys && (key = uenum_next(keys, NULL, &err)) != NULL && U_SUCCESS(err)) {
    if (strcmp(key, "colnumeric") == 0) found = 1;
  }
  if (keys) uenum_close(keys);
  if (!found) return 0;
  char value[ULOC_KEYWORDS_CAPACITY];
  err = U_ZERO_ERROR;
  int32_t n = uloc_getKeywordValue(l->id, "colnumeric", value, sizeof value, &err);
  if (U_FAILURE(err)) return 0;
  return n == 0 || strcmp(value, "yes") == 0 || strcmp(value, "true") == 0;
}

/// The tag with every subtag CLDR can infer filled in, and the reverse.
TsLocale *ts_intl_locale_grow(TsLocale *l, double smaller) {
  char out[ULOC_FULLNAME_CAPACITY * 2];
  UErrorCode err = U_ZERO_ERROR;
  if ((int)smaller) {
    uloc_minimizeSubtags(l->id, out, sizeof out, &err);
  } else {
    uloc_addLikelySubtags(l->id, out, sizeof out, &err);
  }
  if (U_FAILURE(err)) return tsi_locale_hold(l->id);
  return tsi_locale_hold(out);
}

static int tsi_str_array_contains(TsArray *a, const char *s) {
  TsString **at = (TsString **)(void *)a->data;
  for (int64_t i = 0; i < a->len; i++) {
    if (strcmp(tsi_cstr(at[i]), s) == 0) return 1;
  }
  return 0;
}

static void tsi_push_unique_name(TsArray *out, const char *s) {
  if (!s || !*s || tsi_str_array_contains(out, s)) return;
  tsi_push_name(out, s);
}

TsArray *ts_intl_locale_calendars(TsLocale *l) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  char val[ULOC_KEYWORDS_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  int32_t n = uloc_getKeywordValue(l->id, "calendar", val, sizeof val, &err);
  if (U_SUCCESS(err) && n > 0) {
    const char *bcp = uloc_toUnicodeLocaleType("calendar", val);
    tsi_push_name(out, bcp ? bcp : val);
    return out;
  }
  err = U_ZERO_ERROR;
  UEnumeration *en = ucal_getKeywordValuesForLocale("calendar", l->id, true, &err);
  if (U_SUCCESS(err) && en) {
    const char *one;
    while ((one = uenum_next(en, NULL, &err)) != NULL && U_SUCCESS(err)) {
      const char *bcp = uloc_toUnicodeLocaleType("calendar", one);
      tsi_push_unique_name(out, bcp ? bcp : one);
    }
    uenum_close(en);
  }
  if (out->len == 0) tsi_push_name(out, "gregory");
  return out;
}

TsArray *ts_intl_locale_collations(TsLocale *l) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  char val[ULOC_KEYWORDS_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  int32_t n = uloc_getKeywordValue(l->id, "collation", val, sizeof val, &err);
  if (U_SUCCESS(err) && n > 0) {
    const char *bcp = uloc_toUnicodeLocaleType("collation", val);
    tsi_push_name(out, bcp ? bcp : val);
    return out;
  }
  err = U_ZERO_ERROR;
  UEnumeration *en = ucol_getKeywordValuesForLocale("collation", l->id, true, &err);
  if (U_SUCCESS(err) && en) {
    const char *one;
    while ((one = uenum_next(en, NULL, &err)) != NULL && U_SUCCESS(err)) {
      if (strcmp(one, "standard") == 0 || strcmp(one, "search") == 0) continue;
      const char *bcp = uloc_toUnicodeLocaleType("collation", one);
      tsi_push_unique_name(out, bcp ? bcp : one);
    }
    uenum_close(en);
  }
  if (out->len > 1) {
    qsort(out->data, (size_t)out->len, sizeof(void *), tsi_str_before);
  }
  return out;
}

TsArray *ts_intl_locale_hour_cycles(TsLocale *l) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  char val[ULOC_KEYWORDS_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  int32_t n = uloc_getKeywordValue(l->id, "hours", val, sizeof val, &err);
  if (U_SUCCESS(err) && n > 0) {
    const char *bcp = uloc_toUnicodeLocaleType("hours", val);
    tsi_push_name(out, bcp ? bcp : val);
    return out;
  }
  err = U_ZERO_ERROR;
  UDateTimePatternGenerator *dtpg = udatpg_open(l->id, &err);
  const char *hc = "h23";
  if (U_SUCCESS(err) && dtpg) {
    UDateFormatHourCycle cycle = udatpg_getDefaultHourCycle(dtpg, &err);
    if (U_SUCCESS(err)) {
      switch (cycle) {
        case UDAT_HOUR_CYCLE_11: hc = "h11"; break;
        case UDAT_HOUR_CYCLE_12: hc = "h12"; break;
        case UDAT_HOUR_CYCLE_23: hc = "h23"; break;
        case UDAT_HOUR_CYCLE_24: hc = "h24"; break;
        default: hc = "h23"; break;
      }
    }
    udatpg_close(dtpg);
  }
  tsi_push_name(out, hc);
  return out;
}

TsArray *ts_intl_locale_numbering_systems(TsLocale *l) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  char val[ULOC_KEYWORDS_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  int32_t n = uloc_getKeywordValue(l->id, "numbers", val, sizeof val, &err);
  if (U_SUCCESS(err) && n > 0) {
    const char *bcp = uloc_toUnicodeLocaleType("numbers", val);
    tsi_push_name(out, bcp ? bcp : val);
    return out;
  }
  err = U_ZERO_ERROR;
  UNumberingSystem *ns = unumsys_open(l->id, &err);
  const char *name = "latn";
  if (U_SUCCESS(err) && ns) {
    const char *got = unumsys_getName(ns);
    if (got && *got) name = got;
  }
  tsi_push_name(out, name);
  if (ns) unumsys_close(ns);
  return out;
}

TsArray *ts_intl_locale_time_zones(TsLocale *l) {
  char region[ULOC_COUNTRY_CAPACITY];
  UErrorCode err = U_ZERO_ERROR;
  int32_t rn = uloc_getCountry(l->id, region, sizeof region, &err);
  if (U_FAILURE(err) || rn <= 0) return NULL;
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  err = U_ZERO_ERROR;
  UEnumeration *en = ucal_openTimeZoneIDEnumeration(UCAL_ZONE_TYPE_CANONICAL, region, NULL, &err);
  if (U_SUCCESS(err) && en) {
    const char *one;
    while ((one = uenum_next(en, NULL, &err)) != NULL && U_SUCCESS(err)) {
      tsi_push_name(out, one);
    }
    uenum_close(en);
  }
  if (out->len > 1) {
    qsort(out->data, (size_t)out->len, sizeof(void *), tsi_str_before);
  }
  int64_t kept = 0;
  TsString **at = (TsString **)(void *)out->data;
  for (int64_t i = 0; i < out->len; i++) {
    if (kept > 0 && strcmp(tsi_cstr(at[kept - 1]), tsi_cstr(at[i])) == 0) {
      ts_str_drop(at[i]);
      continue;
    }
    at[kept++] = at[i];
  }
  out->len = kept;
  return out;
}

TsRecLocaleTextInfo *ts_intl_locale_text_info(TsLocale *l, const TsElemOps *ops) {
  (void)ops;
  UBool rtl = uloc_isRightToLeft(l->id);
  TsRecLocaleTextInfo *r = ts_alloc((int64_t)sizeof *r);
  r->direction = ts_str_new_lit(rtl ? "rtl" : "ltr");
  return r;
}

TsRecLocaleWeekInfo *ts_intl_locale_week_info(TsLocale *l, const TsElemOps *ops) {
  (void)ops;
  UErrorCode err = U_ZERO_ERROR;
  UCalendar *cal = ucal_open(NULL, 0, l->id, UCAL_DEFAULT, &err);
  int first_day = 1;
  TsArray *wk = ts_array_new(8, 0, NULL);
  if (U_SUCCESS(err) && cal) {
    int32_t fd = ucal_getAttribute(cal, UCAL_FIRST_DAY_OF_WEEK);
    first_day = (fd == UCAL_SUNDAY) ? 7 : (fd >= UCAL_MONDAY && fd <= UCAL_SATURDAY ? fd - 1 : 1);
    for (int iso = 1; iso <= 7; iso++) {
      UCalendarDaysOfWeek d = (iso == 7) ? UCAL_SUNDAY : (UCalendarDaysOfWeek)(iso + 1);
      UErrorCode derr = U_ZERO_ERROR;
      UCalendarWeekdayType wt = ucal_getDayOfWeekType(cal, d, &derr);
      if (U_FAILURE(derr)) continue;
      int is_wk = (wt == UCAL_WEEKEND || wt == UCAL_WEEKEND_ONSET);
      if (!is_wk && wt == UCAL_WEEKEND_CEASE) {
        UErrorCode terr = U_ZERO_ERROR;
        if (ucal_getWeekendTransition(cal, d, &terr) > 0 && U_SUCCESS(terr)) is_wk = 1;
      }
      if (is_wk) {
        double v = (double)iso;
        memcpy(ts_array_push_slot(wk), &v, sizeof v);
      }
    }
    ucal_close(cal);
  }
  char fw[ULOC_KEYWORDS_CAPACITY];
  err = U_ZERO_ERROR;
  int32_t fwn = uloc_getKeywordValue(l->id, "fw", fw, sizeof fw, &err);
  if (U_SUCCESS(err) && fwn > 0) {
    if (strcmp(fw, "mon") == 0) first_day = 1;
    else if (strcmp(fw, "tue") == 0) first_day = 2;
    else if (strcmp(fw, "wed") == 0) first_day = 3;
    else if (strcmp(fw, "thu") == 0) first_day = 4;
    else if (strcmp(fw, "fri") == 0) first_day = 5;
    else if (strcmp(fw, "sat") == 0) first_day = 6;
    else if (strcmp(fw, "sun") == 0) first_day = 7;
  }
  TsRecLocaleWeekInfo *r = ts_alloc((int64_t)sizeof *r);
  r->firstDay = (double)first_day;
  r->weekend = wk;
  return r;
}
