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

// A raw deflate or inflate stream at `bits` window bits, which RFC 7692 lets
// the two ends negotiate between 8 and 15. Null where the library refused.
TsZRaw *tsi_zraw_new(int deflating, int bits);
void tsi_zraw_free(TsZRaw *z);
// Back to the state it started in, which is what "no context takeover" asks
// for at the end of every message.
void tsi_zraw_reset(TsZRaw *z);

// Everything in `in`, flushed, answered as a pointer into the stream's own
// buffer and valid until the next call. `cap` bounds what may come out, which
// is what stops a compression bomb: zero is no bound. Answers zero having
// filled `err`.
int tsi_zraw_run(TsZRaw *z, const unsigned char *in, size_t n, size_t cap,
                 const unsigned char **out, size_t *out_len, char *err,
                 size_t err_cap);

#endif
