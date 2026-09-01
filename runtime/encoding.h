// What the rest of the runtime needs from the Encoding Standard's half.
//
// Most of `encoding.c` is reached from compiled code through the table in
// `src/rt.rs` rather than from C. What is here is what the encoding streams
// need: a `TextDecoderStream` is the decoder already in that file with the
// chunked path it already carries turned on, so `runtime/stream.c` builds one
// and drives it rather than repeating the state a split sequence needs.
#ifndef TS_ENCODING_H
#define TS_ENCODING_H

#include "rt.h"

typedef struct TsCoder TsCoder;

// A string is UTF-8 already, so encoding one is the copy and nothing else.
TsArray *ts_encode_utf8(TsString *s);

void *ts_decoder_new(TsString *label, int32_t fatal, int32_t ignore_bom);
void *ts_encoder_new(void);
void ts_coder_drop(void *p);

// `stream` is what holds an incomplete sequence back for the next chunk. A
// final call with nothing left turns whatever is held into the replacement
// character, which is what the standard says the end of a stream does.
TsString *ts_decoder_decode(TsCoder *c, TsArray *bytes, int32_t stream);

// The lenient UTF-8 decode, for bytes that arrived from outside the program
// with no decoder object attached: each maximal invalid subpart becomes one
// U+FFFD, which is what the Encoding Standard says and what node answers for a
// query string carrying a lone surrogate written as escapes.
TsString *tsi_utf8_lenient(const unsigned char *d, size_t n);

// Whether `encodeURIComponent` (1) or `encodeURI` (0) writes this byte as it
// stands. `node:querystring`'s escape is the first of those exactly, so it
// reads this table rather than keeping one of its own.
int tsi_uri_keeps(unsigned char c, int32_t component);

// What a `TextDecoderStream` answers for the three the standard gives it,
// which are the decoder's own and not the stream's.
TsString *ts_coder_encoding(TsCoder *c);
int32_t ts_coder_fatal(TsCoder *c);
int32_t ts_coder_ignore_bom(TsCoder *c);

#endif
