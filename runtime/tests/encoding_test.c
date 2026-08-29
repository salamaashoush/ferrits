// The decoder's streaming half, which no TypeScript program can reach yet.
//
// `decode(bytes, { stream: true })` wants an options object in argument
// position and the API table has no way to spell one, so the surface stops at
// the non-streaming form. The behaviour underneath it is what a chunked
// request body will need, and it is the part where a decoder is easiest to get
// wrong: a code point split across two chunks has to come out once, whole, and
// in the right place.
//
// The answers here are node's, taken from feeding the same bytes to
// `new TextDecoder()` a chunk at a time.
#include "../collections.h"
#include "../rt.h"
#include "../text.h"

#include <stdio.h>
#include <string.h>

void *ts_decoder_new(TsString *label, int32_t fatal, int32_t ignore_bom);
TsString *ts_decoder_decode(void *c, TsArray *bytes, int32_t stream);
void ts_coder_drop(void *c);
TsArray *ts_encode_utf8(TsString *s);

static int failed = 0;

static void check(const char *what, int ok, const char *detail) {
  printf("%-4s  %s%s%s\n", ok ? "ok" : "FAIL", what, detail[0] ? " " : "", detail);
  if (!ok) failed = 1;
}

static TsArray *bytes_of(const unsigned char *p, size_t n) {
  TsArray *a = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(a->data, p, n);
  return a;
}

// Everything the decoder answers is a fresh string, so each one is released
// here and the test is also a reference-counting case.
static void feed(void *dec, const unsigned char *p, size_t n, int stream,
                 char *out, size_t *at) {
  TsArray *a = bytes_of(p, n);
  TsString *s = ts_decoder_decode(dec, a, stream);
  memcpy(out + *at, ts_str_flatten(s), (size_t)s->len);
  *at += (size_t)s->len;
  out[*at] = '\0';
  ts_str_drop(s);
  ts_array_drop(a);
}

// A three-byte code point arriving one byte at a time. Nothing may come out
// until the last byte, and then exactly one character.
static void split_code_point(void) {
  TsString *label = ts_str_new_lit("utf-8");
  void *dec = ts_decoder_new(label, 0, 0);
  // U+20AC, the euro sign: e2 82 ac.
  static const unsigned char a[] = {0xE2};
  static const unsigned char b[] = {0x82};
  static const unsigned char c[] = {0xAC};
  char out[64];
  size_t at = 0;
  out[0] = '\0';
  feed(dec, a, 1, 1, out, &at);
  int empty_after_one = at == 0;
  feed(dec, b, 1, 1, out, &at);
  int empty_after_two = at == 0;
  feed(dec, c, 1, 1, out, &at);
  char detail[96];
  snprintf(detail, sizeof detail, "(%zu bytes, [%s], held %d then %d)", at, out,
           empty_after_one, empty_after_two);
  check("a code point split across three chunks",
        empty_after_one && empty_after_two && at == 3
            && memcmp(out, "\xE2\x82\xAC", 3) == 0,
        detail);
  ts_coder_drop(dec);
  ts_str_drop(label);
}

// The same, with a surrogate pair in UTF-16 split down the middle. The lead
// surrogate on its own is not a character and must not become a replacement.
static void split_surrogate(void) {
  TsString *label = ts_str_new_lit("utf-16le");
  void *dec = ts_decoder_new(label, 0, 0);
  // U+1F60D, as d83d de0d little-endian.
  static const unsigned char lead[] = {0x3D, 0xD8};
  static const unsigned char trail[] = {0x0D, 0xDE};
  char out[64];
  size_t at = 0;
  out[0] = '\0';
  feed(dec, lead, 2, 1, out, &at);
  int held = at == 0;
  feed(dec, trail, 2, 1, out, &at);
  char detail[96];
  snprintf(detail, sizeof detail, "(%zu bytes, held %d)", at, held);
  check("a surrogate pair split across two chunks",
        held && at == 4 && memcmp(out, "\xF0\x9F\x98\x8D", 4) == 0, detail);
  ts_coder_drop(dec);
  ts_str_drop(label);
}

// A stream that ends mid-sequence. The last call is not a streaming one, so
// what was held back has nowhere to go and becomes a replacement.
static void unfinished_stream(void) {
  TsString *label = ts_str_new_lit("utf-8");
  void *dec = ts_decoder_new(label, 0, 0);
  static const unsigned char part[] = {0x61, 0xE2, 0x82};
  static const unsigned char none[] = {0};
  char out[64];
  size_t at = 0;
  out[0] = '\0';
  feed(dec, part, 3, 1, out, &at);
  int just_the_a = at == 1 && out[0] == 'a';
  feed(dec, none, 0, 0, out, &at);
  char detail[96];
  snprintf(detail, sizeof detail, "(%zu bytes, [%s], a alone first %d)", at, out,
           just_the_a);
  check("a stream that ends mid-sequence replaces the tail",
        just_the_a && at == 4 && memcmp(out, "a\xEF\xBF\xBD", 4) == 0, detail);
  ts_coder_drop(dec);
  ts_str_drop(label);
}

// A byte-order mark split across two chunks is still one mark, and still goes.
static void split_bom(void) {
  TsString *label = ts_str_new_lit("utf-8");
  void *dec = ts_decoder_new(label, 0, 0);
  static const unsigned char a[] = {0xEF, 0xBB};
  static const unsigned char b[] = {0xBF, 0x68, 0x69};
  char out[64];
  size_t at = 0;
  out[0] = '\0';
  feed(dec, a, 2, 1, out, &at);
  int held = at == 0;
  feed(dec, b, 3, 1, out, &at);
  char detail[96];
  snprintf(detail, sizeof detail, "(%zu bytes, [%s], held %d)", at, out, held);
  check("a byte-order mark split across two chunks",
        held && at == 2 && memcmp(out, "hi", 2) == 0, detail);
  ts_coder_drop(dec);
  ts_str_drop(label);
}

// Chunk boundaries must not change the answer, so the same bytes fed whole and
// fed one at a time have to agree.
static void boundaries_do_not_matter(void) {
  TsString *text = ts_str_new_lit("héllo → 🌍 and some plain ASCII after it");
  TsArray *all = ts_encode_utf8(text);
  TsString *label = ts_str_new_lit("utf-8");

  void *whole = ts_decoder_new(label, 0, 0);
  TsString *once = ts_decoder_decode(whole, all, 0);

  void *piece = ts_decoder_new(label, 0, 0);
  char out[256];
  size_t at = 0;
  out[0] = '\0';
  for (int64_t i = 0; i < all->len; i++) {
    feed(piece, (const unsigned char *)all->data + i, 1, 1, out, &at);
  }
  char detail[128];
  snprintf(detail, sizeof detail, "(%lld whole, %zu in pieces)",
           (long long)once->len, at);
  check("chunk boundaries do not change the answer",
        (size_t)once->len == at && memcmp(ts_str_flatten(once), out, at) == 0,
        detail);
  ts_str_drop(once);
  ts_coder_drop(whole);
  ts_coder_drop(piece);
  ts_array_drop(all);
  ts_str_drop(text);
  ts_str_drop(label);
}

int main(void) {
  split_code_point();
  split_surrogate();
  unfinished_stream();
  split_bom();
  boundaries_do_not_matter();
  if (!failed) puts("encoding tests pass");
  return failed;
}
