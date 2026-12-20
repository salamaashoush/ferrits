// `TextDecoder` and `TextEncoder`, from the WHATWG Encoding Standard.
//
// Both are on WinterTC's Minimum Common API, and they are the only way a
// program here has to get between the bytes a socket carries and the string it
// wants. So the whole of the non-streaming and streaming behaviour is here:
// the label table, the byte-order marks, `fatal`, `ignoreBOM`, and the state a
// `{ stream: true }` decode carries from one chunk to the next.
//
// Four encodings are decoded: UTF-8, UTF-16LE, UTF-16BE and windows-1252. A
// label the standard has and this does not decode is refused by name rather
// than answered wrongly, which is the contract; node reaches the rest through
// ICU, and shipping a copy of that to answer `shift_jis` is not a trade this
// project makes quietly.
//
// The performance shape, in one sentence each:
//
//   the ordinary UTF-8 decode is a word-at-a-time validation and one `memcpy`,
//     because a string here is already UTF-8 and valid input needs no decoding
//     at all;
//   a streaming decode finds its incomplete tail from the end in constant
//     time, so feeding it 64 KB chunks does not put every chunk on the slow
//     path;
//   UTF-16 and windows-1252 count and then build, so the result is allocated
//     at exactly its size, and both fast-path a run of ASCII eight bytes at a
//     time rather than one code point at a time.
#include "collections.h"
#include "encoding.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <string.h>

enum { ENC_UTF8 = 0, ENC_UTF16LE = 1, ENC_UTF16BE = 2, ENC_WIN1252 = 3 };

// The encodings node's `StringDecoder` has and the Encoding Standard does not,
// numbered past the four above so one field says which decoder a coder is.
//
// `latin1` is the one that is not a rename. The Encoding Standard sends that
// label to windows-1252, whose 0x80 to 0x9F are typographic characters; node's
// is ISO-8859-1, where a byte is the code point it numbers. A `StringDecoder`
// answering the standard's reading of those thirty-two bytes would be wrong
// about a program that asked for node's.
enum {
  ENC_LATIN1 = 4,
  ENC_ASCII = 5,
  ENC_HEX = 6,
  ENC_BASE64 = 7,
  ENC_BASE64URL = 8
};

typedef struct TsCoder {
  int32_t rc;
  int32_t kind;
  int32_t encoding;
  int32_t fatal;
  int32_t ignore_bom;
  // Whether the byte-order mark has already been looked for. A streaming
  // decode only gets one chance at it, on the first chunk that has the bytes.
  int32_t bom_done;
  int32_t carry_len;
  // Whether this is node's `StringDecoder` rather than the standard's
  // `TextDecoder`. The two share the decoders and differ in three places: the
  // label set, the name `encoding` answers, and what the end of a stream does
  // with what is held back.
  int32_t node_style;
  // What a streaming decode held back: at most three bytes of an incomplete
  // UTF-8 sequence, one byte of a UTF-16 code unit, or two of a lead surrogate
  // whose trail has not arrived. Four covers all of them and the byte-order
  // mark that has not been decided yet.
  unsigned char carry[4];
} TsCoder;

// ------------------------------------------------------------ the labels
//
// The Encoding Standard's own table, lower-cased and with the surrounding
// whitespace already stripped by the caller. Every label of every encoding
// decoded here is present, because a program that writes "latin1" and one that
// writes "ISO_8859-1:1987" mean the same thing and the standard says so.

typedef struct {
  const char *label;
  int32_t encoding;
} Label;

static const Label labels[] = {
    {"unicode-1-1-utf-8", ENC_UTF8},
    {"unicode11utf8", ENC_UTF8},
    {"unicode20utf8", ENC_UTF8},
    {"utf-8", ENC_UTF8},
    {"utf8", ENC_UTF8},
    {"x-unicode20utf8", ENC_UTF8},

    {"csunicode", ENC_UTF16LE},
    {"iso-10646-ucs-2", ENC_UTF16LE},
    {"ucs-2", ENC_UTF16LE},
    {"unicode", ENC_UTF16LE},
    {"unicodefeff", ENC_UTF16LE},
    {"utf-16", ENC_UTF16LE},
    {"utf-16le", ENC_UTF16LE},

    {"unicodefffe", ENC_UTF16BE},
    {"utf-16be", ENC_UTF16BE},

    // windows-1252 is where the standard sends `ascii`, `iso-8859-1` and
    // `latin1` as well, which surprises people and is deliberate: the bytes
    // 0x80 to 0x9F are printable there and a decoder that answered C1 control
    // characters would disagree with every browser.
    {"ansi_x3.4-1968", ENC_WIN1252},
    {"ascii", ENC_WIN1252},
    {"cp1252", ENC_WIN1252},
    {"cp819", ENC_WIN1252},
    {"csisolatin1", ENC_WIN1252},
    {"ibm819", ENC_WIN1252},
    {"iso-8859-1", ENC_WIN1252},
    {"iso-ir-100", ENC_WIN1252},
    {"iso8859-1", ENC_WIN1252},
    {"iso88591", ENC_WIN1252},
    {"iso_8859-1", ENC_WIN1252},
    {"iso_8859-1:1987", ENC_WIN1252},
    {"l1", ENC_WIN1252},
    {"latin1", ENC_WIN1252},
    {"us-ascii", ENC_WIN1252},
    {"windows-1252", ENC_WIN1252},
    {"x-cp1252", ENC_WIN1252},
};

// The encodings the standard has and this does not decode. They are named so
// that a program asking for one is told it exists and is not built, rather than
// told its label is invalid: node answers these through ICU, so getting the
// distinction wrong would be a divergence wearing a `RangeError`.
static const char *unbuilt[] = {
    "ibm866",       "iso-8859-2",   "iso-8859-3",   "iso-8859-4",
    "iso-8859-5",   "iso-8859-6",   "iso-8859-7",   "iso-8859-8",
    "iso-8859-8-i", "iso-8859-10",  "iso-8859-13",  "iso-8859-14",
    "iso-8859-15",  "iso-8859-16",  "koi8-r",       "koi8-u",
    "macintosh",    "windows-874",  "windows-1250", "windows-1251",
    "windows-1253", "windows-1254", "windows-1255", "windows-1256",
    "windows-1257", "windows-1258", "x-mac-cyrillic", "gbk",
    "gb18030",      "big5",         "euc-jp",       "iso-2022-jp",
    "shift_jis",    "shift-jis",    "sjis",         "ms932",
    "euc-kr",       "x-user-defined", "replacement", "csbig5",
    "cseuckr",      "cseucpkdfmtjapanese", "csiso2022jp", "csshiftjis",
    "latin2",       "latin3",       "latin4",       "latin5",
    "latin6",       "cyrillic",     "arabic",       "greek",
    "hebrew",       "logical",      "visual",       "korean",
    "chinese",      "csgb2312",     "gb2312",       "gb_2312",
};

// Lower-cased with ASCII whitespace stripped from either end, which is the
// standard's "get an encoding" preamble.
static void normalise_label(const char *in, char *out, size_t cap) {
  size_t n = strlen(in);
  size_t a = 0;
  while (a < n && (in[a] == ' ' || in[a] == '\t' || in[a] == '\n'
                   || in[a] == '\r' || in[a] == '\f')) {
    a++;
  }
  size_t b = n;
  while (b > a && (in[b - 1] == ' ' || in[b - 1] == '\t' || in[b - 1] == '\n'
                   || in[b - 1] == '\r' || in[b - 1] == '\f')) {
    b--;
  }
  size_t k = 0;
  for (size_t i = a; i < b && k + 1 < cap; i++) {
    char c = in[i];
    out[k++] = (c >= 'A' && c <= 'Z') ? (char)(c + 32) : c;
  }
  out[k] = '\0';
}

static const char *encoding_name(int32_t enc) {
  switch (enc) {
    case ENC_UTF16LE: return "utf-16le";
    case ENC_UTF16BE: return "utf-16be";
    case ENC_WIN1252: return "windows-1252";
    default: return "utf-8";
  }
}

// ------------------------------------------------------------- the object

void ts_coder_dup(void *p) {
  TsCoder *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("dup of a coder whose count is already negative", c);
  if (c->kind != TS_OBJ_CODER)
    rc_fail("dup of a coder with a corrupt kind, probably already freed", c);
#endif
  c->rc++;
}

void ts_coder_drop(void *p) {
  TsCoder *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("drop of a coder whose count is already negative", c);
  if (c->kind != TS_OBJ_CODER)
    rc_fail("drop of a coder with a corrupt kind, probably already freed", c);
#endif
  if (--c->rc > 0) return;
  ts_free(c, (int64_t)sizeof(TsCoder));
}

TS_ELEM_OPS(ts_elem_coder, void, ts_coder_dup, ts_coder_drop);

// `new TextDecoder(label, { fatal, ignoreBOM })`. The options are read off the
// literal at the call site by the compiler, so they arrive as the two flags
// they are rather than as an object the runtime would have to be given a
// layout for.
void *ts_decoder_new(TsString *label, int32_t fatal, int32_t ignore_bom) {
  char norm[64];
  normalise_label(label ? tsi_cstr(label) : "utf-8", norm, sizeof norm);
  if (!norm[0]) normalise_label("utf-8", norm, sizeof norm);
  int32_t enc = -1;
  for (size_t i = 0; i < sizeof labels / sizeof *labels; i++) {
    if (strcmp(labels[i].label, norm) == 0) {
      enc = labels[i].encoding;
      break;
    }
  }
  if (enc < 0) {
    char msg[160];
    for (size_t i = 0; i < sizeof unbuilt / sizeof *unbuilt; i++) {
      if (strcmp(unbuilt[i], norm) != 0) continue;
      snprintf(msg, sizeof msg,
               "the '%s' encoding is in the Encoding Standard and is not built "
               "here; UTF-8, UTF-16LE, UTF-16BE and windows-1252 are",
               norm);
      tsi_throw_message(msg);
    }
    // Node's own wording for a label that is not an encoding at all.
    snprintf(msg, sizeof msg,
             "The \"%s\" encoding is not supported", norm);
    tsi_throw_message(msg);
  }
  TsCoder *c = ts_alloc((int64_t)sizeof(TsCoder));
  memset(c, 0, sizeof *c);
  c->rc = 1;
  c->kind = TS_OBJ_CODER;
  c->encoding = enc;
  c->fatal = fatal ? 1 : 0;
  c->ignore_bom = ignore_bom ? 1 : 0;
  return c;
}

void *ts_encoder_new(void) {
  TsCoder *c = ts_alloc((int64_t)sizeof(TsCoder));
  memset(c, 0, sizeof *c);
  c->rc = 1;
  c->kind = TS_OBJ_CODER;
  c->encoding = ENC_UTF8;
  return c;
}

TsString *ts_coder_encoding(TsCoder *c) {
  return ts_str_new_lit(encoding_name(c->encoding));
}

int32_t ts_coder_fatal(TsCoder *c) { return c->fatal; }
int32_t ts_coder_ignore_bom(TsCoder *c) { return c->ignore_bom; }

// --------------------------------------------------------------- encoding

// A string here is already UTF-8, so encoding it is the copy and nothing else.
// What `TextEncoder.encodeInto` answers. Alphabetical, which is the layout
// order; `crates/ferrits/src/api/record.rs` carries the same two and `abi-check` compares
// them.
typedef struct {
  double read;
  double written;
} TsRecEncodeInto;

// `encodeInto(source, destination)`: how much of the source was consumed and
// how many bytes went out.
//
// `read` counts UTF-16 code units, which is what a JavaScript string is
// indexed by, so an astral code point counts two where it writes four bytes.
// A code point that does not fit whole is not written at all, which is what
// stops the destination ever holding half a character; that is the standard's
// rule and node's, and it is why this walks code points rather than bytes.
TsRecEncodeInto *ts_encode_into(TsString *src, TsArray *dest) {
  TsRecEncodeInto *r = ts_alloc((int64_t)sizeof *r);
  r->read = 0;
  r->written = 0;
  if (!src || !dest || !dest->data) return r;
  const char *p = tsi_utf8(src);
  int64_t n = src->len;
  int64_t cap = dest->len;
  int64_t at = 0;
  int64_t i = 0;
  while (i < n) {
    unsigned char c = (unsigned char)p[i];
    int len = c < 0x80          ? 1
              : (c & 0xE0) == 0xC0 ? 2
              : (c & 0xF0) == 0xE0 ? 3
                                   : 4;
    if (i + len > n || at + len > cap) break;
    memcpy(dest->data + at, p + i, (size_t)len);
    at += len;
    i += len;
    r->read += len == 4 ? 2 : 1;
  }
  r->written = (double)at;
  return r;
}

TsArray *ts_encode_utf8(TsString *s) {
  int64_t n = s ? s->len : 0;
  TsArray *a = ts_array_new(1, n, NULL);
  if (n) memcpy(a->data, tsi_utf8(s), (size_t)n);
  return a;
}

// --------------------------------------------------------------- decoding

// One code point as UTF-8, answering how many bytes it took. Only reached for
// the encodings that are not already UTF-8.
static size_t put_utf8(unsigned char *out, uint32_t cp) {
  if (cp < 0x80) {
    out[0] = (unsigned char)cp;
    return 1;
  }
  if (cp < 0x800) {
    out[0] = (unsigned char)(0xC0 | (cp >> 6));
    out[1] = (unsigned char)(0x80 | (cp & 0x3F));
    return 2;
  }
  if (cp < 0x10000) {
    out[0] = (unsigned char)(0xE0 | (cp >> 12));
    out[1] = (unsigned char)(0x80 | ((cp >> 6) & 0x3F));
    out[2] = (unsigned char)(0x80 | (cp & 0x3F));
    return 3;
  }
  out[0] = (unsigned char)(0xF0 | (cp >> 18));
  out[1] = (unsigned char)(0x80 | ((cp >> 12) & 0x3F));
  out[2] = (unsigned char)(0x80 | ((cp >> 6) & 0x3F));
  out[3] = (unsigned char)(0x80 | (cp & 0x3F));
  return 4;
}

static size_t utf8_width(uint32_t cp) {
  return cp < 0x80 ? 1 : (cp < 0x800 ? 2 : (cp < 0x10000 ? 3 : 4));
}

// The bytes 0x80 to 0x9F, which are the whole of what windows-1252 does that
// Latin-1 does not. Zero stands for the one hole the standard leaves, 0x81,
// 0x8D, 0x8F, 0x90 and 0x9D, which map to the code point of the same value.
static const uint16_t win1252_high[32] = {
    0x20AC, 0x0081, 0x201A, 0x0192, 0x201E, 0x2026, 0x2020, 0x2021,
    0x02C6, 0x2030, 0x0160, 0x2039, 0x0152, 0x008D, 0x017D, 0x008F,
    0x0090, 0x2018, 0x2019, 0x201C, 0x201D, 0x2022, 0x2013, 0x2014,
    0x02DC, 0x2122, 0x0161, 0x203A, 0x0153, 0x009D, 0x017E, 0x0178,
};

[[noreturn]] static void fatal_error(void) {
  tsi_throw_message("The encoded data was not valid for encoding utf-8");
}

// How many bytes at the end of `p` are an incomplete UTF-8 sequence rather
// than a broken one. Answered from the end in constant time, which is what
// keeps a streaming decode of ordinary text on the fast path: without it every
// chunk whose last code point straddles the boundary would take the slow walk.
static size_t utf8_incomplete_tail(const unsigned char *p, size_t n) {
  size_t back = n < 4 ? n : 4;
  for (size_t d = 1; d <= back; d++) {
    unsigned char c = p[n - d];
    if (c < 0x80) return 0;
    if (c < 0xC0) continue;  // a continuation byte; keep looking for its lead
    int ok;
    int units;
    int incomplete = 0;
    tsi_utf8_step(p + n - d, d, &ok, &units, &incomplete);
    return incomplete ? d : 0;
  }
  return 0;
}

// The slow half of a UTF-8 decode: the input has something wrong with it, so
// each maximal invalid subpart becomes one U+FFFD. Counted first and built
// second, so the result is allocated at exactly its size; only bytes already
// known to be broken get here.
static TsString *utf8_repair_span(const unsigned char *d, size_t n, int fatal) {
  size_t need = 0;
  int64_t u16 = 0;
  size_t i = 0;
  while (i < n) {
    int ok;
    int units;
    size_t adv = tsi_utf8_step(d + i, n - i, &ok, &units, NULL);
    if (ok) {
      need += adv;
      u16 += units;
    } else {
      if (fatal) fatal_error();
      need += 3;
      u16 += 1;
    }
    i += adv;
  }
  char *out = tsi_bump_k(need + 1, TS_K_STR_DATA);
  size_t at = 0;
  i = 0;
  while (i < n) {
    int ok;
    int units;
    size_t adv = tsi_utf8_step(d + i, n - i, &ok, &units, NULL);
    if (ok) {
      memcpy(out + at, d + i, adv);
      at += adv;
    } else {
      out[at++] = (char)0xEF;
      out[at++] = (char)0xBF;
      out[at++] = (char)0xBD;
    }
    i += adv;
  }
  out[at] = '\0';
  TsString *s = tsi_str_alloc(out, (int64_t)at);
  s->u16len = u16;
  return s;
}

static TsString *decode_utf8(const unsigned char *d, size_t n, int fatal) {
  // The ordinary case: already valid, so the answer is the bytes. The scan is
  // the word-at-a-time one, which runs at memory bandwidth on ASCII.
  int64_t u16 = tsi_utf8_measure((const char *)d, n);
  if (u16 >= 0) {
    char *out = tsi_bump_k(n + 1, TS_K_STR_DATA);
    memcpy(out, d, n);
    out[n] = '\0';
    TsString *s = tsi_str_alloc(out, (int64_t)n);
    s->u16len = u16;
    return s;
  }
  return utf8_repair_span(d, n, fatal);
}

// The same decode a `TextDecoder` without `fatal` does, for the callers that
// have bytes from outside the program and no decoder object: `node:querystring`
// answers three replacement characters for `%ED%A0%80`, which is this rule and
// not a second one.
TsString *tsi_utf8_lenient(const unsigned char *d, size_t n) {
  return decode_utf8(d, n, 0);
}

static TsString *decode_utf16(const unsigned char *d, size_t n, int big,
                              int fatal) {
  size_t units = n / 2;
  // Counted first, so the result is exactly its size. The count is also where
  // a `fatal` decoder finds out, before anything has been built.
  size_t need = 0;
  int64_t u16 = 0;
  for (size_t i = 0; i < units; i++) {
    uint32_t w = big ? (uint32_t)((d[i * 2] << 8) | d[i * 2 + 1])
                     : (uint32_t)((d[i * 2 + 1] << 8) | d[i * 2]);
    if (w >= 0xD800 && w <= 0xDBFF) {
      uint32_t lo = 0;
      if (i + 1 < units) {
        lo = big ? (uint32_t)((d[i * 2 + 2] << 8) | d[i * 2 + 3])
                 : (uint32_t)((d[i * 2 + 3] << 8) | d[i * 2 + 2]);
      }
      if (lo >= 0xDC00 && lo <= 0xDFFF) {
        need += 4;
        u16 += 2;
        i++;
        continue;
      }
      if (fatal) fatal_error();
      need += 3;
      u16 += 1;
      continue;
    }
    if (w >= 0xDC00 && w <= 0xDFFF) {
      if (fatal) fatal_error();
      need += 3;
      u16 += 1;
      continue;
    }
    need += utf8_width(w);
    u16 += 1;
  }
  // An odd trailing byte is half a code unit and has nowhere to go.
  if (n & 1) {
    if (fatal) fatal_error();
    need += 3;
    u16 += 1;
  }
  unsigned char *out = tsi_bump_k(need + 1, TS_K_STR_DATA);
  size_t at = 0;
  for (size_t i = 0; i < units; i++) {
    uint32_t w = big ? (uint32_t)((d[i * 2] << 8) | d[i * 2 + 1])
                     : (uint32_t)((d[i * 2 + 1] << 8) | d[i * 2]);
    if (w >= 0xD800 && w <= 0xDBFF) {
      uint32_t lo = 0;
      if (i + 1 < units) {
        lo = big ? (uint32_t)((d[i * 2 + 2] << 8) | d[i * 2 + 3])
                 : (uint32_t)((d[i * 2 + 3] << 8) | d[i * 2 + 2]);
      }
      if (lo >= 0xDC00 && lo <= 0xDFFF) {
        uint32_t cp = 0x10000 + ((w - 0xD800) << 10) + (lo - 0xDC00);
        at += put_utf8(out + at, cp);
        i++;
        continue;
      }
      at += put_utf8(out + at, 0xFFFD);
      continue;
    }
    if (w >= 0xDC00 && w <= 0xDFFF) {
      at += put_utf8(out + at, 0xFFFD);
      continue;
    }
    at += put_utf8(out + at, w);
  }
  if (n & 1) at += put_utf8(out + at, 0xFFFD);
  out[at] = '\0';
  TsString *s = tsi_str_alloc((char *)out, (int64_t)at);
  s->u16len = u16;
  return s;
}

static TsString *decode_win1252(const unsigned char *d, size_t n) {
  // Everything below 0x80 is itself and everything at or above it is two or
  // three bytes, so the size is one pass and the build is another. A run of
  // ASCII is found eight bytes at a time rather than one.
  size_t need = 0;
  int64_t u16 = 0;
  size_t i = 0;
  while (i < n) {
    while (n - i >= 8) {
      uint64_t w;
      memcpy(&w, d + i, 8);
      if (w & 0x8080808080808080ULL) break;
      i += 8;
      need += 8;
      u16 += 8;
    }
    if (i >= n) break;
    unsigned char c = d[i++];
    uint32_t cp = c < 0x80 ? c : (c < 0xA0 ? win1252_high[c - 0x80] : c);
    need += utf8_width(cp);
    u16 += 1;
  }
  unsigned char *out = tsi_bump_k(need + 1, TS_K_STR_DATA);
  size_t at = 0;
  i = 0;
  while (i < n) {
    while (n - i >= 8) {
      uint64_t w;
      memcpy(&w, d + i, 8);
      if (w & 0x8080808080808080ULL) break;
      memcpy(out + at, d + i, 8);
      i += 8;
      at += 8;
    }
    if (i >= n) break;
    unsigned char c = d[i++];
    uint32_t cp = c < 0x80 ? c : (c < 0xA0 ? win1252_high[c - 0x80] : c);
    at += put_utf8(out + at, cp);
  }
  out[at] = '\0';
  TsString *s = tsi_str_alloc((char *)out, (int64_t)at);
  s->u16len = u16;
  return s;
}

// How many bytes of a byte-order mark this encoding starts with, given what is
// there. Answers -1 when there are not enough bytes to know yet, which only a
// streaming decode can do anything about.
static int bom_length(int32_t enc, const unsigned char *d, size_t n) {
  switch (enc) {
    case ENC_UTF8:
      if (n >= 3) return (d[0] == 0xEF && d[1] == 0xBB && d[2] == 0xBF) ? 3 : 0;
      if (n >= 1 && d[0] != 0xEF) return 0;
      if (n >= 2 && d[1] != 0xBB) return 0;
      return -1;
    case ENC_UTF16LE:
      if (n >= 2) return (d[0] == 0xFF && d[1] == 0xFE) ? 2 : 0;
      if (n >= 1 && d[0] != 0xFF) return 0;
      return -1;
    case ENC_UTF16BE:
      if (n >= 2) return (d[0] == 0xFE && d[1] == 0xFF) ? 2 : 0;
      if (n >= 1 && d[0] != 0xFE) return 0;
      return -1;
    default:
      return 0;
  }
}

// `decoder.decode(bytes, { stream })`. The compiler reads the option off the
// literal at the call site, so it arrives as the flag it is.
TsString *ts_decoder_decode(TsCoder *c, TsArray *bytes, int32_t stream) {
  const unsigned char *in =
      bytes ? (const unsigned char *)bytes->data : (const unsigned char *)"";
  size_t n = bytes ? (size_t)bytes->len : 0;

  // Whatever the last chunk held back goes in front. A join is only ever a few
  // bytes and only ever happens mid-stream.
  unsigned char *joined = NULL;
  if (c->carry_len) {
    joined = malloc((size_t)c->carry_len + n);
    if (!joined) trap("out of memory decoding text");
    memcpy(joined, c->carry, (size_t)c->carry_len);
    if (n) memcpy(joined + c->carry_len, in, n);
    in = joined;
    n += (size_t)c->carry_len;
    c->carry_len = 0;
  }

  if (!c->bom_done && !c->ignore_bom) {
    int skip = bom_length(c->encoding, in, n);
    if (skip < 0) {
      // Not enough bytes to tell yet. A streaming decode waits; a final one
      // has whatever it has.
      if (stream) {
        memcpy(c->carry, in, n);
        c->carry_len = (int32_t)n;
        free(joined);
        return ts_str_new_lit("");
      }
      skip = 0;
    }
    in += skip;
    n -= (size_t)skip;
    c->bom_done = 1;
  } else {
    c->bom_done = 1;
  }

  // What a streaming decode has to hold back: an incomplete UTF-8 sequence, an
  // odd byte of a UTF-16 code unit, or a lead surrogate whose trail has not
  // arrived.
  size_t hold = 0;
  if (stream) {
    if (c->encoding == ENC_UTF8) {
      hold = utf8_incomplete_tail(in, n);
    } else if (c->encoding == ENC_UTF16LE || c->encoding == ENC_UTF16BE) {
      hold = n & 1;
      if (n - hold >= 2) {
        const unsigned char *p = in + n - hold - 2;
        uint32_t w = c->encoding == ENC_UTF16BE
                         ? (uint32_t)((p[0] << 8) | p[1])
                         : (uint32_t)((p[1] << 8) | p[0]);
        if (w >= 0xD800 && w <= 0xDBFF) hold += 2;
      }
    }
    if (hold > sizeof c->carry) hold = 0;
  }
  size_t body = n - hold;

  TsString *out;
  switch (c->encoding) {
    case ENC_UTF16LE: out = decode_utf16(in, body, 0, c->fatal); break;
    case ENC_UTF16BE: out = decode_utf16(in, body, 1, c->fatal); break;
    case ENC_WIN1252: out = decode_win1252(in, body); break;
    default: out = decode_utf8(in, body, c->fatal); break;
  }
  if (hold) {
    memcpy(c->carry, in + body, hold);
    c->carry_len = (int32_t)hold;
  }
  // A decode that is not streaming forgets everything, so the next one starts
  // over: that is what the standard says an `{ stream: false }` call does.
  if (!stream) {
    c->carry_len = 0;
    c->bom_done = 0;
  }
  free(joined);
  return out;
}

// The six free functions that get between text and a wire format: the four
// URI escapes ECMAScript has had since its third edition, and the two base64
// ones it inherited from the web.
//
// They are here rather than in `text.c` because they are encodings and not
// string operations: both halves of each pair have to agree about a table, and
// putting the two encoders next to the two decoders is what stops them
// drifting. `url.c` is a different question, being a parser rather than an
// escape.
//
// All four count and then build, so every one of them allocates its answer at
// exactly its size and none of them needs a scratch buffer. That matters more
// here than it reads: a buffer taken from the bump allocator and then dropped
// is never freed, because nothing counts it, so a megabyte through `atob`
// would have cost a megabyte of arena nothing could reuse.

// What the URI encoders leave alone, as one table read two ways.
//
// `encodeURIComponent` keeps the unescaped set and nothing else; `encodeURI`
// also keeps the reserved characters, because escaping a `/` would change
// which path a URI names rather than spell the same one differently. Read the
// other way the second half is exactly what `decodeURI` refuses to decode, so
// the two cannot disagree about which characters are structural, and that
// agreement is the whole reason the pair round-trips.
enum { URI_UNESCAPED = 1, URI_RESERVED = 2 };

static int uri_class(unsigned char c) {
  if ((c >= 'A' && c <= 'Z') || (c >= 'a' && c <= 'z') || (c >= '0' && c <= '9'))
    return URI_UNESCAPED;
  switch (c) {
    case '-': case '_': case '.': case '!': case '~': case '*': case '\'':
    case '(': case ')':
      return URI_UNESCAPED;
    case ';': case '/': case '?': case ':': case '@': case '&': case '=':
    case '+': case '$': case ',': case '#':
      return URI_RESERVED;
    default:
      return 0;
  }
}

// Whether an encoder with this flag writes the byte as it stands.
//
// `node:querystring`'s own escape is `encodeURIComponent`'s table byte for
// byte, which was read off node rather than assumed, so it reaches this rather
// than carrying a second copy of the set.
int tsi_uri_keeps(unsigned char c, int32_t component) {
  int cls = uri_class(c);
  return cls == URI_UNESCAPED || (!component && cls == URI_RESERVED);
}

static int uri_hex(unsigned char c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  return -1;
}

// A lone surrogate is what the specification throws on here: a string holds
// one in the three bytes WTF-8 gives it, and there is no UTF-8 to escape. The
// decoder refuses the same thing arriving as `%ED%A0%80`.
TsString *ts_uri_encode(TsString *s, int32_t component) {
  if (!ts_str_is_well_formed(s)) tsi_throw_named("URIError", "URI malformed");
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  int64_t len = 0;
  for (int64_t i = 0; i < n; i++) {
    len += tsi_uri_keeps((unsigned char)d[i], component) ? 1 : 3;
    if (len < 0) trap("encoded URI is too long");
  }
  static const char HEX[] = "0123456789ABCDEF";
  char *out = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
  char *o = out;
  for (int64_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    if (tsi_uri_keeps(c, component)) {
      *o++ = (char)c;
      continue;
    }
    *o++ = '%';
    *o++ = HEX[c >> 4];
    *o++ = HEX[c & 15];
  }
  *o = 0;
  // Every byte written above is ASCII, escaped or not, so the two lengths are
  // the same one.
  return tsi_str_known(out, len, len);
}

// One escape, validated. Answers how many characters of the input it spans and
// writes the bytes it stands for to `out` when there is one, so the counting
// pass and the building pass cannot disagree about either.
//
// `keep` comes back true where `decodeURI` has to leave the escape alone; the
// caller copies the source characters then, because node answers `%2f` for
// `%2f` rather than normalising the case it never decoded.
static int64_t uri_escape(const char *d, int64_t n, int64_t i, int32_t component,
                          unsigned char *out, int *keep) {
  *keep = 0;
  if (i + 2 >= n) tsi_throw_named("URIError", "URI malformed");
  int hi = uri_hex((unsigned char)d[i + 1]);
  int lo = uri_hex((unsigned char)d[i + 2]);
  if (hi < 0 || lo < 0) tsi_throw_named("URIError", "URI malformed");
  unsigned char b = (unsigned char)(hi << 4 | lo);
  if (b < 0x80) {
    *keep = !component && uri_class(b) == URI_RESERVED;
    if (out && !*keep) out[0] = b;
    return 3;
  }
  // A byte with the high bit set opens a UTF-8 sequence, and every byte of it
  // has to be written as an escape too: a raw continuation byte cannot finish
  // one, which is what makes `%C3` followed by a literal character an error
  // rather than a decode.
  int need = 0;
  for (unsigned char m = 0x80; b & m; m >>= 1) need++;
  if (need < 2 || need > 4) tsi_throw_named("URIError", "URI malformed");
  unsigned char seq[4];
  seq[0] = b;
  for (int k = 1; k < need; k++) {
    int64_t at = i + 3 * k;
    if (at + 2 >= n || d[at] != '%') tsi_throw_named("URIError", "URI malformed");
    int h2 = uri_hex((unsigned char)d[at + 1]);
    int l2 = uri_hex((unsigned char)d[at + 2]);
    if (h2 < 0 || l2 < 0) tsi_throw_named("URIError", "URI malformed");
    seq[k] = (unsigned char)(h2 << 4 | l2);
  }
  // The strict validation, which is the one the decoder above this uses: an
  // overlong form, a surrogate and anything above U+10FFFF are all refused
  // rather than replaced, because `decodeURIComponent` throws where a
  // `TextDecoder` substitutes.
  int ok = 0, units = 0;
  size_t used = tsi_utf8_step(seq, (size_t)need, &ok, &units, NULL);
  if (!ok || used != (size_t)need) tsi_throw_named("URIError", "URI malformed");
  if (out) memcpy(out, seq, (size_t)need);
  return 3 * need;
}

TsString *ts_uri_decode(TsString *s, int32_t component) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  // Both passes reject the same inputs, so everything below throws on the
  // first of the two and the second only writes.
  int64_t len = 0;
  for (int64_t i = 0; i < n;) {
    if (d[i] != '%') {
      i++;
      len++;
      continue;
    }
    int keep = 0;
    int64_t span = uri_escape(d, n, i, component, NULL, &keep);
    i += span;
    len += keep ? span : span / 3;
  }
  char *out = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
  char *o = out;
  for (int64_t i = 0; i < n;) {
    if (d[i] != '%') {
      *o++ = d[i++];
      continue;
    }
    int keep = 0;
    unsigned char bytes[4];
    int64_t span = uri_escape(d, n, i, component, bytes, &keep);
    if (keep) {
      memcpy(o, d + i, (size_t)span);
      o += span;
    } else {
      memcpy(o, bytes, (size_t)span / 3);
      o += span / 3;
    }
    i += span;
  }
  *o = 0;
  int64_t u16 = tsi_utf8_measure(out, (size_t)len);
  // The escaped bytes were validated above and the rest came out of a string
  // that was already valid, so there is no third case.
  if (u16 < 0) trap("decoded URI is not valid UTF-8");
  return tsi_str_known(out, len, u16);
}

// `btoa` and `atob`, whose strings are octets wearing a string's clothes: each
// code unit of `btoa`'s input is one octet, so anything above U+00FF is not a
// byte and is refused. The messages are node's, which are the two Web IDL
// gives `InvalidCharacterError`.
static const char B64[] =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// The octet a code point stands for, and how many bytes of UTF-8 it took.
// U+0080 to U+00FF are two bytes and one octet; only 0xC2 and 0xC3 lead a
// sequence that stays under U+0100, so anything else is a code point that is
// not a byte.
static int64_t b64_octet(const char *d, int64_t n, int64_t i, unsigned *out) {
  unsigned char c = (unsigned char)d[i];
  if (c < 0x80) {
    if (out) *out = c;
    return 1;
  }
  if ((c != 0xC2 && c != 0xC3) || i + 1 >= n) {
    tsi_throw_message("Invalid character");
  }
  if (out) *out = (unsigned)((c & 0x1F) << 6 | ((unsigned char)d[i + 1] & 0x3F));
  return 2;
}

TsString *ts_base64_encode(TsString *s) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  // Counting the octets is also where an input that is not octets is refused,
  // so the loop that encodes them has nothing left to check.
  int64_t m = 0;
  for (int64_t i = 0; i < n; m++) i += b64_octet(d, n, i, NULL);
  if (m > (INT64_MAX - 4) / 4 * 3) trap("encoded string is too long");
  int64_t len = (m + 2) / 3 * 4;
  char *out = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
  char *o = out;
  int64_t i = 0;
  while (i < n) {
    uint32_t v = 0;
    int have = 0;
    for (; have < 3 && i < n; have++) {
      unsigned oct = 0;
      i += b64_octet(d, n, i, &oct);
      v |= (uint32_t)oct << (16 - 8 * have);
    }
    *o++ = B64[v >> 18 & 63];
    *o++ = B64[v >> 12 & 63];
    *o++ = have > 1 ? B64[v >> 6 & 63] : '=';
    *o++ = have > 2 ? B64[v & 63] : '=';
  }
  *o = 0;
  return tsi_str_known(out, len, len);
}

static int b64_val(unsigned char c) {
  if (c >= 'A' && c <= 'Z') return c - 'A';
  if (c >= 'a' && c <= 'z') return c - 'a' + 26;
  if (c >= '0' && c <= '9') return c - '0' + 52;
  if (c == '+') return 62;
  if (c == '/') return 63;
  return -1;
}

// ASCII whitespace as the Infra standard defines it, which is not the set
// `String.prototype.trim` uses: a vertical tab is whitespace to `trim` and an
// invalid character here.
static int b64_space(unsigned char c) {
  return c == 0x09 || c == 0x0A || c == 0x0C || c == 0x0D || c == 0x20;
}

// The forgiving-base64 decode. Whitespace is ignored rather than removed, so
// every pass below skips it and nothing is copied to make that true.
TsString *ts_base64_decode(TsString *s) {
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  int64_t m = 0;
  for (int64_t i = 0; i < n; i++) {
    if (!b64_space((unsigned char)d[i])) m++;
  }
  int64_t pad = 0;
  for (int64_t i = n - 1; i >= 0; i--) {
    unsigned char c = (unsigned char)d[i];
    if (b64_space(c)) continue;
    if (c != '=') break;
    pad++;
  }
  int64_t body = m - pad;
  // The order of the four checks below is the whole of the difference between
  // node's two messages, and it is not the order the standard's prose
  // suggests. It was settled by enumerating every short string over
  // {alphabet, `=`, invalid, space} against the engine, and
  // `tests/conformance/base64_uri.ts` is what holds it there.
  //
  // A character outside the alphabet is reported before a length that cannot
  // work, so `atob("Uno!F")` and `atob("abcde")` are five characters with
  // different answers. `=` is outside the alphabet, which is what makes one in
  // the middle an invalid character rather than misplaced padding.
  int64_t seen = 0;
  for (int64_t i = 0; i < n && seen < body; i++) {
    unsigned char c = (unsigned char)d[i];
    if (b64_space(c)) continue;
    if (b64_val(c) < 0) tsi_throw_message("Invalid character");
    seen++;
  }
  if (pad > 2) tsi_throw_message("Invalid character");
  // A quad short of one character cannot have been produced by an encoder, and
  // that is the failure node names separately. It outranks the padding check
  // below: `a=` is "not correctly encoded" and `ab=` is "Invalid character".
  if (body % 4 == 1) {
    tsi_throw_message("The string to be decoded is not correctly encoded.");
  }
  // Padding may be absent; where it is present it has to finish the quad it
  // starts, so `abcd=` is wrong and `aGVsbG9` is not.
  if (pad && (body + pad) % 4 != 0) tsi_throw_message("Invalid character");
  int64_t nbytes = body / 4 * 3 + (body % 4 ? body % 4 - 1 : 0);
  // Every octet is one code point, and one above U+007F is two bytes of UTF-8,
  // so the answer is counted rather than bounded.
  int64_t len = 0;
  seen = 0;
  uint32_t acc = 0;
  int held = 0;
  for (int64_t i = 0; i < n && seen < body; i++) {
    unsigned char c = (unsigned char)d[i];
    if (b64_space(c)) continue;
    acc = acc << 6 | (uint32_t)b64_val(c);
    seen++;
    held += 6;
    if (held >= 8) {
      held -= 8;
      len += (acc >> held & 0xFF) < 0x80 ? 1 : 2;
    }
  }
  char *out = tsi_bump_k((size_t)len + 1, TS_K_STR_DATA);
  char *o = out;
  seen = 0;
  acc = 0;
  held = 0;
  for (int64_t i = 0; i < n && seen < body; i++) {
    unsigned char c = (unsigned char)d[i];
    if (b64_space(c)) continue;
    acc = acc << 6 | (uint32_t)b64_val(c);
    seen++;
    held += 6;
    if (held >= 8) {
      held -= 8;
      o += tsi_utf8_encode(acc >> held & 0xFF, o);
    }
  }
  *o = 0;
  // One UTF-16 code unit per octet, whatever it took to spell.
  return tsi_str_known(out, len, nbytes);
}

// ------------------------------------------------- node's `StringDecoder`
//
// The same decoders as above, driven from the other end. A `TextDecoder`
// answers what the Encoding Standard says; node's `StringDecoder` is older
// than that standard, has a label set of its own, and holds back a partial
// sequence with rules of its own at the end of a stream. Sharing the decoders
// rather than writing a second set is what keeps `%ED%A0%80` answering the
// same three replacement characters through either surface.
//
// What is genuinely node's and not the standard's: `latin1` is ISO-8859-1
// rather than windows-1252, `ascii` masks the high bit off rather than
// refusing the byte, `hex` and `base64` are encodings here where the standard
// has no such thing, and `end` drops a trailing half code unit where the
// standard replaces it.

typedef struct {
  const char *label;
  int32_t encoding;
} NodeLabel;

// Node's `normalizeEncoding`, which is case-insensitive and has no other
// normalisation: `utf_8` is not a name there.
static const NodeLabel node_labels[] = {
    {"utf8", ENC_UTF8},        {"utf-8", ENC_UTF8},
    {"utf16le", ENC_UTF16LE},  {"utf-16le", ENC_UTF16LE},
    {"ucs2", ENC_UTF16LE},     {"ucs-2", ENC_UTF16LE},
    {"latin1", ENC_LATIN1},    {"binary", ENC_LATIN1},
    {"ascii", ENC_ASCII},      {"hex", ENC_HEX},
    {"base64", ENC_BASE64},    {"base64url", ENC_BASE64URL},
};

// The name node answers, which is one per encoding rather than the label that
// was written: `new StringDecoder("UCS2").encoding` is `utf16le`.
static const char *node_encoding_name(int32_t enc) {
  switch (enc) {
    case ENC_UTF16LE: return "utf16le";
    case ENC_LATIN1: return "latin1";
    case ENC_ASCII: return "ascii";
    case ENC_HEX: return "hex";
    case ENC_BASE64: return "base64";
    case ENC_BASE64URL: return "base64url";
    default: return "utf8";
  }
}

void *ts_strdec_new(TsString *encoding) {
  char name[64];
  const char *in = encoding ? tsi_cstr(encoding) : "utf8";
  size_t n = strlen(in);
  if (n >= sizeof name) n = sizeof name - 1;
  for (size_t i = 0; i < n; i++) {
    char c = in[i];
    name[i] = (c >= 'A' && c <= 'Z') ? (char)(c - 'A' + 'a') : c;
  }
  name[n] = '\0';
  if (!name[0]) memcpy(name, "utf8", 5);
  int32_t enc = -1;
  for (size_t i = 0; i < sizeof node_labels / sizeof *node_labels; i++) {
    if (strcmp(node_labels[i].label, name) == 0) {
      enc = node_labels[i].encoding;
      break;
    }
  }
  if (enc < 0) {
    char msg[128];
    // Node's own wording, and it names what was written rather than the
    // lower-cased form, which is what node reports too.
    snprintf(msg, sizeof msg, "Unknown encoding: %s",
             encoding ? tsi_cstr(encoding) : "");
    tsi_throw_message(msg);
  }
  TsCoder *c = ts_alloc((int64_t)sizeof(TsCoder));
  memset(c, 0, sizeof *c);
  c->rc = 1;
  c->kind = TS_OBJ_CODER;
  c->encoding = enc;
  c->node_style = 1;
  return c;
}

TsString *ts_strdec_encoding(TsCoder *c) {
  return ts_str_new_lit(node_encoding_name(c->encoding));
}

// ISO-8859-1, where a byte is the code point it numbers. Everything at or
// above 0x80 is two bytes of UTF-8 and nothing is invalid, so the size is
// arithmetic over one pass.
static TsString *decode_latin1(const unsigned char *d, size_t n, int mask) {
  size_t high = 0;
  if (!mask) {
    for (size_t i = 0; i < n; i++) high += d[i] >> 7;
  }
  char *out = tsi_bump_k(n + high + 1, TS_K_STR_DATA);
  size_t at = 0;
  for (size_t i = 0; i < n; i++) {
    unsigned char b = mask ? (unsigned char)(d[i] & 0x7F) : d[i];
    at += put_utf8((unsigned char *)out + at, b);
  }
  out[at] = '\0';
  // Every code point here is below U+0100, so one each.
  return tsi_str_known(out, (int64_t)at, (int64_t)n);
}

static TsString *decode_hex(const unsigned char *d, size_t n) {
  static const char HEX[] = "0123456789abcdef";
  char *out = tsi_bump_k(n * 2 + 1, TS_K_STR_DATA);
  for (size_t i = 0; i < n; i++) {
    out[i * 2] = HEX[d[i] >> 4];
    out[i * 2 + 1] = HEX[d[i] & 15];
  }
  out[n * 2] = '\0';
  return tsi_str_known(out, (int64_t)n * 2, (int64_t)n * 2);
}

// `pad` is what tells the two base64 alphabets apart at the end of a stream:
// node pads `base64` and does not pad `base64url`.
static TsString *encode_base64(const unsigned char *d, size_t n, int url,
                               int pad) {
  static const char URL[] =
      "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
  const char *alpha = url ? URL : B64;
  size_t whole = n / 3, rest = n % 3;
  size_t len = whole * 4 + (rest ? (pad ? 4 : rest + 1) : 0);
  char *out = tsi_bump_k(len + 1, TS_K_STR_DATA);
  char *o = out;
  size_t i = 0;
  for (; i + 3 <= n; i += 3) {
    uint32_t v = (uint32_t)d[i] << 16 | (uint32_t)d[i + 1] << 8 | d[i + 2];
    *o++ = alpha[v >> 18 & 63];
    *o++ = alpha[v >> 12 & 63];
    *o++ = alpha[v >> 6 & 63];
    *o++ = alpha[v & 63];
  }
  if (rest) {
    uint32_t v = (uint32_t)d[i] << 16;
    if (rest == 2) v |= (uint32_t)d[i + 1] << 8;
    *o++ = alpha[v >> 18 & 63];
    *o++ = alpha[v >> 12 & 63];
    if (rest == 2) *o++ = alpha[v >> 6 & 63];
    else if (pad) *o++ = '=';
    if (pad) *o++ = '=';
  }
  *o = '\0';
  return tsi_str_known(out, (int64_t)len, (int64_t)len);
}

// How many bytes at the end of a chunk cannot be decoded yet.
//
// UTF-8 holds an incomplete sequence; UTF-16 holds a half code unit and also a
// lead surrogate whose trail has not arrived, because decoding that one now
// would answer a replacement character where the next chunk completes a whole
// code point; base64 holds what is left of a group of three. Everything else
// is one byte at a time and holds nothing.
static size_t node_held(int32_t enc, const unsigned char *d, size_t n) {
  switch (enc) {
    case ENC_UTF8:
      return utf8_incomplete_tail(d, n);
    case ENC_UTF16LE: {
      size_t odd = n & 1;
      size_t units = (n - odd) / 2;
      if (units) {
        uint32_t w = (uint32_t)((d[(units - 1) * 2 + 1] << 8) | d[(units - 1) * 2]);
        if (w >= 0xD800 && w <= 0xDBFF) return odd + 2;
      }
      return odd;
    }
    case ENC_BASE64:
    case ENC_BASE64URL:
      return n % 3;
    default:
      return 0;
  }
}

static TsString *node_decode(int32_t enc, const unsigned char *d, size_t n,
                             int final) {
  switch (enc) {
    case ENC_UTF16LE: return decode_utf16(d, n, 0, 0);
    case ENC_LATIN1: return decode_latin1(d, n, 0);
    case ENC_ASCII: return decode_latin1(d, n, 1);
    case ENC_HEX: return decode_hex(d, n);
    case ENC_BASE64: return encode_base64(d, n, 0, final);
    case ENC_BASE64URL: return encode_base64(d, n, 1, 0);
    default: return decode_utf8(d, n, 0);
  }
}

// One chunk, with whatever the last one held back in front of it.
//
// `final` is `end`, which differs from `write` in what it does with the bytes
// that are still held: UTF-8 turns them into the replacement characters the
// maximal-subpart rule gives them, base64 pads, and UTF-16 drops a half code
// unit and hands back a lead surrogate that never got its trail. That last one
// is the one place this cannot answer what node answers: a string here is
// UTF-8 and has no spelling for half a pair, so it is the replacement
// character instead. `tests/divergent/surrogates.ts` is the same trade seen
// from the other side.
static TsString *strdec_feed(TsCoder *c, TsArray *bytes, int final) {
  const unsigned char *in =
      bytes ? (const unsigned char *)bytes->data : (const unsigned char *)"";
  size_t n = bytes ? (size_t)bytes->len : 0;
  unsigned char *joined = NULL;
  if (c->carry_len) {
    joined = malloc((size_t)c->carry_len + n);
    if (!joined) trap("out of memory decoding text");
    memcpy(joined, c->carry, (size_t)c->carry_len);
    if (n) memcpy(joined + c->carry_len, in, n);
    in = joined;
    n += (size_t)c->carry_len;
    c->carry_len = 0;
  }
  size_t held = final ? 0 : node_held(c->encoding, in, n);
  // A half code unit at the end of a UTF-16 stream is dropped rather than
  // replaced, which is what node's `end` does and what the standard's
  // `TextDecoder` does not.
  if (final && c->encoding == ENC_UTF16LE) n -= n & 1;
  TsString *out = node_decode(c->encoding, in, n - held, final);
  if (held) {
    memcpy(c->carry, in + (n - held), held);
    c->carry_len = (int32_t)held;
  }
  free(joined);
  return out;
}

TsString *ts_strdec_write(TsCoder *c, TsArray *bytes) {
  return strdec_feed(c, bytes, 0);
}

TsString *ts_strdec_end(TsCoder *c, TsArray *bytes) {
  return strdec_feed(c, bytes, 1);
}

static int32_t strdec_total_bytes(const TsCoder *c) {
  if (!c || c->carry_len <= 0) return 0;
  if (c->encoding == ENC_UTF8) {
    unsigned char b = c->carry[0];
    if ((b & 0xE0u) == 0xC0u) return 2;
    if ((b & 0xF0u) == 0xE0u) return 3;
    if ((b & 0xF8u) == 0xF0u) return 4;
    return 0;
  }
  if (c->encoding == ENC_UTF16LE) return c->carry_len == 1 ? 2 : 4;
  if (c->encoding == ENC_BASE64 || c->encoding == ENC_BASE64URL) return 3;
  return 0;
}

double ts_strdec_last_total(TsCoder *c) {
  return (double)strdec_total_bytes(c);
}

double ts_strdec_last_need(TsCoder *c) {
  int32_t total = strdec_total_bytes(c);
  int32_t need = c && total > c->carry_len ? total - c->carry_len : 0;
  return (double)need;
}

TsArray *ts_strdec_last_char(TsCoder *c) {
  TsArray *out = ts_array_new(1, 4, NULL);
  if (c && c->carry_len > 0) {
    int32_t n = c->carry_len < 4 ? c->carry_len : 4;
    memcpy(out->data, c->carry, (size_t)n);
  }
  return out;
}

TsString *ts_strdec_text(TsCoder *c, TsArray *bytes, double offset) {
  if (!bytes || bytes->len <= 0) return ts_str_new_lit("");
  int64_t off = (int64_t)offset;
  if (off <= 0) return strdec_feed(c, bytes, 0);
  if (off >= bytes->len) return ts_str_new_lit("");
  int64_t rem = bytes->len - off;
  TsArray *sub = ts_array_new(1, rem, NULL);
  memcpy(sub->data, bytes->data + off, (size_t)rem);
  TsString *res = strdec_feed(c, sub, 0);
  ts_array_drop(sub);
  return res;
}
