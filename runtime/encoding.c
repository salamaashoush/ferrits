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
TsArray *ts_encode_utf8(TsString *s) {
  int64_t n = s ? s->len : 0;
  TsArray *a = ts_array_new(1, n, NULL);
  if (n) memcpy(a->data, ts_str_flatten(s), (size_t)n);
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
