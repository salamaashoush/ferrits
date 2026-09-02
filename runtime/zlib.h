// The half of zlib `runtime/ws.c` needs, which is not the half a program does.
//
// `permessage-deflate` (RFC 7692) is a raw deflate stream per direction that
// stays open across messages, flushed with `Z_SYNC_FLUSH` at the end of each
// one and reset between them where the handshake asked for that. What it wants
// back is a pointer into the stream's own buffer, so a message can be framed
// out of it without a counted array in between: `node:zlib`'s surface answers
// a `TsArray` per step, which is right for a program and is an allocation per
// message here.
#ifndef TS_ZLIB_H
#define TS_ZLIB_H

#include "rt.h"

typedef struct TsZRaw TsZRaw;

// Which framing a persistent stream carries. Written out here as well as in
// `zlib.c` because both callers name one: `permessage-deflate` is always raw
// and a `CompressionStream` is whichever of the three its format named.
enum { TSI_ZWRAP_ZLIB = 0, TSI_ZWRAP_GZIP = 1, TSI_ZWRAP_RAW = 2 };

// The flush to run under, in the library's own numbering, so a caller says
// which without naming `zlib-ng.h`: `runtime/ws.c` is on every WebSocket
// program's path and that header brings the whole library's surface with it.
// `zlib.c` asserts these against `Z_NO_FLUSH` and the rest, so the two
// spellings cannot drift.
enum { TSI_ZFLUSH_NONE = 0, TSI_ZFLUSH_SYNC = 2, TSI_ZFLUSH_FINISH = 4 };

// A deflate or inflate stream under `wrap`, at `bits` window bits, which
// RFC 7692 lets the two ends negotiate between 8 and 15. Null where the
// library refused.
TsZRaw *tsi_zraw_new(int deflating, int wrap, int bits);
void tsi_zraw_free(TsZRaw *z);
// Back to the state it started in, which is what "no context takeover" asks
// for at the end of every message.
void tsi_zraw_reset(TsZRaw *z);

// Everything in `in`, answered as a pointer into the stream's own buffer and
// valid until the next call. `cap` bounds what may come out, which is what
// stops a compression bomb: zero is no bound. Answers zero having filled
// `err`.
//
// `flush` is the caller's and the two callers want different ones, which the
// bytes on the wire show. `permessage-deflate` ends every message with
// `Z_SYNC_FLUSH`, because a message is a unit a peer has to be able to read on
// its own; a `CompressionStream` writes `Z_NO_FLUSH` per chunk and `Z_FINISH`
// once, because the whole stream is the unit and flushing between chunks costs
// five bytes each and a worse ratio.
int tsi_zraw_run(TsZRaw *z, const unsigned char *in, size_t n, size_t cap,
                 int flush, const unsigned char **out, size_t *out_len,
                 char *err, size_t err_cap);

// Whether an inflating stream reached the trailer.
int tsi_zraw_ended(const TsZRaw *z);

#endif
