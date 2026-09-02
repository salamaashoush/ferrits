// `node:zlib`, over zlib-ng.
//
// Two shapes, and node has both. The one-shot (`gzipSync`, `inflateSync` and
// the rest) is a buffer in and a buffer out with no object in between, and it
// is what most code writes; the streaming one is an object fed a chunk at a
// time, which is the same `Hash` shape `runtime/crypto.c` already has.
//
// zlib-ng rather than zlib, measured on 4 MB of HTTP-shaped text on this
// machine and recorded in `runtime/vendor/NOTICE`:
//
//     level 6            deflate     inflate    ratio
//     zlib              64.2 MB/s   1155 MB/s   0.109
//     zlib-ng, this      84.4 MB/s   2537 MB/s   0.108
//
// The portable half of zlib-ng, without its runtime dispatch and its per-file
// vector flags, which is what made it vendorable the way BoringSSL was. Its
// vector build reaches 4645 MB/s inflating and is what would be gained by
// carrying twenty more units and a CPU feature table.
#include "rt.h"
#include "async.h"
#include "collections.h"
#include "except.h"
#include "pool.h"
#include "stream.h"
#include "text.h"

#include "zlib-ng.h"
#include "zlib.h"

#include <stdlib.h>
#include <string.h>

// Which framing the stream carries, which is the whole difference between
// node's three names for one algorithm.
enum { WRAP_ZLIB = 0, WRAP_GZIP = 1, WRAP_RAW = 2, WRAP_ANY = 3 };

// `zlib.h` spells the three flushes a persistent stream may be run under, so
// that a caller on every WebSocket program's path does not have to include
// the library's own header. These are what say the two spellings agree.
static_assert(TSI_ZFLUSH_NONE == Z_NO_FLUSH, "the flush spellings must agree");
static_assert(TSI_ZFLUSH_SYNC == Z_SYNC_FLUSH, "the flush spellings must agree");
static_assert(TSI_ZFLUSH_FINISH == Z_FINISH, "the flush spellings must agree");

// The window bits each framing asks for. Raw deflate is the negative form and
// gzip is the base plus sixteen, which is zlib's own encoding.
static int window_of(int wrap) {
  switch (wrap) {
    case WRAP_GZIP: return 15 + 16;
    case WRAP_RAW: return -15;
    // `unzip`, which reads either framing by looking at the first bytes. The
    // library does the looking: 32 added to the window asks it to, and it is
    // the same encoding gzip's 16 is. It is an inflate-only form, which is why
    // nothing deflates with it.
    case WRAP_ANY: return 15 + 32;
    default: return 15;
  }
}

// What zlib-ng said, as the message node prints.
//
// Node reports the library's own `msg` where there is one and its own words
// otherwise, and a program that prints the error sees the difference, so this
// takes the same two steps.
static const char *zerror(int rc, const char *msg) {
  if (msg) return msg;
  switch (rc) {
    case Z_MEM_ERROR: return "out of memory";
    case Z_BUF_ERROR: return "incomplete or truncated data";
    case Z_DATA_ERROR: return "incorrect data check";
    case Z_STREAM_ERROR: return "invalid parameters";
    case Z_VERSION_ERROR: return "version mismatch";
    default: return "operation failed";
  }
}

// ------------------------------------------------------------- the one-shot

// One transform, whole. The output grows rather than being sized in advance:
// a compression ratio is not knowable, and `deflateBound` is an upper bound
// large enough to be worse than growing for anything that compresses at all.
//
// `run` executes on a pool thread, so nothing here touches a counted value:
// the input was copied before submission and the answer is plain bytes the
// completion turns into an array.
typedef struct ZWork {
  TsWork w;
  TsPromise *promise;
  int deflating;
  int wrap;
  int level;
  uint8_t *in; size_t in_len;
  uint8_t *out; size_t out_len;
  char err[160];
} ZWork;

// The buffer a transform grows into where nothing can say how big it will be.
enum { Z_CHUNK = 16384 };

// How big to make it before starting, which is worth getting close to: every
// growth is a `realloc` that copies what is already there, so a 4 MB result
// reached by doubling from 16 KB copies about 8 MB on its way.
//
// Deflating has an exact answer, `deflateBound`, which is the input and a
// fraction. Inflating has one only for gzip, whose last four bytes are the
// uncompressed length; RFC 1952 puts it there for exactly this. For the other
// two framings there is nothing to read, so this guesses at four times the
// input, which covers the ordinary text case in one allocation and grows from
// there when it does not.
static size_t first_size(int deflating, int wrap, const uint8_t *in,
                         size_t in_len) {
  if (deflating) return in_len + in_len / 8 + 1024;
  // The trailer is gzip's, so a stream being sniffed only has one if it turned
  // out to be gzip. Reading it is safe either way: it is a hint that the loop
  // grows past when it is wrong.
  if ((wrap == WRAP_GZIP || wrap == WRAP_ANY) && in_len >= 4
      && in_len >= 2 && (uint8_t)in[0] == 0x1f && (uint8_t)in[1] == 0x8b) {
    uint32_t isize = (uint32_t)in[in_len - 4] | ((uint32_t)in[in_len - 3] << 8)
                     | ((uint32_t)in[in_len - 2] << 16)
                     | ((uint32_t)in[in_len - 1] << 24);
    // The field is modulo 2^32, so it is a hint rather than a promise: a
    // member larger than 4 GB reports the remainder and the loop grows past
    // it. One byte more than nothing, because `Z_FINISH` into a zero-length
    // buffer is `Z_BUF_ERROR` rather than the end.
    if (isize) return (size_t)isize + 1;
  }
  size_t want = in_len * 4;
  return want < Z_CHUNK ? Z_CHUNK : want;
}

static int z_grow(uint8_t **buf, size_t *cap, size_t want) {
  if (*cap >= want) return 1;
  size_t next = *cap ? *cap * 2 : want;
  while (next < want) next *= 2;
  uint8_t *p = realloc(*buf, next);
  if (!p) return 0;
  *buf = p;
  *cap = next;
  return 1;
}

// The whole transform, on whatever thread the caller is. Answers zero having
// filled `err`.
static int z_run(int deflating, int wrap, int level, const uint8_t *in,
                 size_t in_len, uint8_t **out, size_t *out_len, char *err,
                 size_t err_cap) {
  zng_stream s;
  memset(&s, 0, sizeof s);
  int rc = deflating
      ? zng_deflateInit2(&s, level, Z_DEFLATED, window_of(wrap), 8,
                         Z_DEFAULT_STRATEGY)
      : zng_inflateInit2(&s, window_of(wrap));
  if (rc != Z_OK) {
    snprintf(err, err_cap, "%s", zerror(rc, s.msg));
    return 0;
  }
  size_t cap = 0;
  uint8_t *buf = NULL;
  if (!z_grow(&buf, &cap, first_size(deflating, wrap, in, in_len))) {
    snprintf(err, err_cap, "out of memory");
    goto fail;
  }
  s.next_in = (const uint8_t *)in;
  s.avail_in = (uint32_t)in_len;
  s.next_out = buf;
  s.avail_out = (uint32_t)cap;
  for (;;) {
    rc = deflating ? zng_deflate(&s, Z_FINISH) : zng_inflate(&s, Z_FINISH);
    if (rc == Z_STREAM_END) break;
    // More room, and nothing else: `Z_OK` from a `Z_FINISH` means the output
    // did not fit, and `Z_BUF_ERROR` with no progress means the same thing on
    // the inflate side.
    if (rc == Z_OK || (rc == Z_BUF_ERROR && s.avail_out == 0)) {
      size_t used = cap - s.avail_out;
      if (!z_grow(&buf, &cap, cap * 2)) {
        snprintf(err, err_cap, "out of memory");
        goto fail;
      }
      s.next_out = buf + used;
      s.avail_out = (uint32_t)(cap - used);
      continue;
    }
    snprintf(err, err_cap, "%s", zerror(rc, s.msg));
    goto fail;
  }
  *out_len = cap - s.avail_out;
  *out = buf;
  if (deflating) {
    zng_deflateEnd(&s);
  } else {
    zng_inflateEnd(&s);
  }
  return 1;
fail:
  free(buf);
  if (deflating) {
    zng_deflateEnd(&s);
  } else {
    zng_inflateEnd(&s);
  }
  return 0;
}

// The one-shot an HTTP client needs, over a body it already has whole.
//
// It is here rather than in the client because `z_run` is here, and it is
// one-shot rather than streaming because a response body is complete before
// anything decodes it: the framing said how long it was, or the connection
// ended. `gzip` picks the framing, which is the whole of what
// `content-encoding` decides between.
int32_t tsi_inflate(const void *in, size_t in_len, int32_t gzip, void **out,
                    size_t *out_len, char *err, size_t err_cap) {
  uint8_t *buf = NULL;
  if (!z_run(0, gzip ? WRAP_GZIP : WRAP_ZLIB, 0, (const uint8_t *)in, in_len,
             &buf, out_len, err, err_cap)) {
    return 0;
  }
  *out = buf;
  return 1;
}

// The synchronous half, which is what node's `*Sync` names are. It is on the
// calling thread because that is what synchronous means, and a program that
// wants the pool writes the promise-returning name.
TsArray *ts_zlib_sync(TsArray *data, double wrap, double level, int32_t deflating) {
  uint8_t *out = NULL;
  size_t n = 0;
  char err[160];
  if (!z_run(deflating, (int)wrap, (int)level, (const uint8_t *)data->data,
             (size_t)data->len, &out, &n, err, sizeof err)) {
    tsi_throw_named("Error", err);
  }
  TsArray *a = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(a->data, out, n);
  free(out);
  return a;
}

static void z_work_run(TsWork *w) {
  ZWork *z = (ZWork *)w;
  z_run(z->deflating, z->wrap, z->level, z->in, z->in_len, &z->out, &z->out_len,
        z->err, sizeof z->err);
}

static void z_work_done(TsWork *w) {
  ZWork *z = (ZWork *)w;
  if (z->err[0]) {
    tsi_promise_settle_error(z->promise, z->err);
  } else {
    TsArray *a = ts_array_new(1, (int64_t)z->out_len, NULL);
    if (z->out_len) memcpy(a->data, z->out, z->out_len);
    tsi_promise_settle_array(z->promise, a);
  }
  ts_promise_drop(z->promise);
  free(z->in);
  free(z->out);
  free(z);
}

// The promise-returning half, which is node's callback API without the
// callback. A megabyte at level 6 is about twelve milliseconds of processor
// time, so this is a pool job rather than a stall on the loop thread.
TsPromise *ts_zlib_async(TsArray *data, double wrap, double level,
                         int32_t deflating) {
  ZWork *z = calloc(1, sizeof *z);
  if (!z) trap("out of memory starting a compression");
  z->deflating = deflating;
  z->wrap = (int)wrap;
  z->level = (int)level;
  if (data->len > 0) {
    z->in = malloc((size_t)data->len);
    if (!z->in) trap("out of memory starting a compression");
    memcpy(z->in, data->data, (size_t)data->len);
    z->in_len = (size_t)data->len;
  }
  TsPromise *p = tsi_promise_for_array();
  z->promise = p;
  ts_promise_dup(p);
  z->w.run = z_work_run;
  z->w.done = z_work_done;
  if (!tsi_loop_submit(&z->w)) {
    tsi_promise_settle_error(p, "could not start a compression");
    ts_promise_drop(p);
    free(z->in);
    free(z);
  }
  return p;
}

// ------------------------------------------------------------- the streaming

// A stream fed a chunk at a time, which is what an HTTP body wants: the
// answer is produced as the input arrives rather than after all of it has.
typedef struct TsZlib {
  int32_t rc;
  int32_t kind;
  int32_t deflating;
  int32_t ended;
  zng_stream s;
  // What `write` produced and `read` has not taken yet.
  uint8_t *out;
  size_t out_len;
  size_t out_cap;
} TsZlib;

void ts_zlib_dup(void *p) {
  TsZlib *z = p;
  if (!z || z->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (z->rc < 0) rc_fail("dup of a stream whose count is already negative", z);
  if (z->kind != TS_OBJ_ZLIB)
    rc_fail("dup of a stream with a corrupt kind, probably already freed", z);
#endif
  z->rc++;
}

void ts_zlib_drop(void *p) {
  TsZlib *z = p;
  if (!z || z->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (z->rc < 0) rc_fail("drop of a stream whose count is already negative", z);
  if (z->kind != TS_OBJ_ZLIB)
    rc_fail("drop of a stream with a corrupt kind, probably already freed", z);
#endif
  if (--z->rc > 0) return;
  if (z->deflating) {
    zng_deflateEnd(&z->s);
  } else {
    zng_inflateEnd(&z->s);
  }
  free(z->out);
  ts_free(z, (int64_t)sizeof(TsZlib));
}

TS_ELEM_OPS(ts_elem_zlib, void, ts_zlib_dup, ts_zlib_drop);

void *ts_zlib_new(double wrap, double level, int32_t deflating) {
  TsZlib *z = ts_alloc((int64_t)sizeof(TsZlib));
  memset(z, 0, sizeof *z);
  z->rc = 1;
  z->kind = TS_OBJ_ZLIB;
  z->deflating = deflating;
  int rc = deflating
      ? zng_deflateInit2(&z->s, (int)level, Z_DEFLATED, window_of((int)wrap), 8,
                         Z_DEFAULT_STRATEGY)
      : zng_inflateInit2(&z->s, window_of((int)wrap));
  if (rc != Z_OK) {
    const char *msg = zerror(rc, z->s.msg);
    // The counting pair would call `deflateEnd` on a stream that was never
    // initialised, so the object goes back by hand.
    ts_free(z, (int64_t)sizeof(TsZlib));
    tsi_throw_named("Error", msg);
  }
  return z;
}

// One step of the transform, appending whatever came out to what is held.
static int zlib_step(TsZlib *z, int flush, char *err, size_t err_cap) {
  for (;;) {
    if (!z_grow(&z->out, &z->out_cap, z->out_len + Z_CHUNK)) {
      snprintf(err, err_cap, "out of memory");
      return 0;
    }
    z->s.next_out = z->out + z->out_len;
    z->s.avail_out = (uint32_t)(z->out_cap - z->out_len);
    int rc = z->deflating ? zng_deflate(&z->s, flush) : zng_inflate(&z->s, flush);
    z->out_len = z->out_cap - z->s.avail_out;
    if (rc == Z_STREAM_END) {
      z->ended = 1;
      return 1;
    }
    if (rc == Z_BUF_ERROR && z->s.avail_out > 0) return 1;
    if (rc != Z_OK) {
      snprintf(err, err_cap, "%s", zerror(rc, z->s.msg));
      return 0;
    }
    // Room left means the step took everything it could.
    if (z->s.avail_out > 0 && z->s.avail_in == 0) return 1;
  }
}

// `write(chunk)`, which answers what came out of it. Node's stream emits the
// bytes; this hands them back, because a program that has them is what a
// promise-shaped API gives instead of an event.
TsArray *ts_zlib_write(TsZlib *z, TsArray *chunk) {
  if (z->ended) tsi_throw_named("Error", "write after end");
  char err[160];
  z->out_len = 0;
  z->s.next_in = (const uint8_t *)chunk->data;
  z->s.avail_in = (uint32_t)chunk->len;
  // `Z_NO_FLUSH` lets the compressor hold a partial block, which is what makes
  // the ratio the same as a one-shot. A caller that needs the bytes now writes
  // `flush()`.
  if (!zlib_step(z, Z_NO_FLUSH, err, sizeof err)) tsi_throw_named("Error", err);
  TsArray *a = ts_array_new(1, (int64_t)z->out_len, NULL);
  if (z->out_len) memcpy(a->data, z->out, z->out_len);
  return a;
}

// `flush()` and `end()`: everything held back, and everything held back plus
// the trailer. They are one step with a different argument, which is what
// zlib's own `flush` parameter is.
static TsArray *zlib_finish(TsZlib *z, int flush) {
  char err[160];
  z->out_len = 0;
  z->s.next_in = NULL;
  z->s.avail_in = 0;
  if (!zlib_step(z, flush, err, sizeof err)) tsi_throw_named("Error", err);
  TsArray *a = ts_array_new(1, (int64_t)z->out_len, NULL);
  if (z->out_len) memcpy(a->data, z->out, z->out_len);
  return a;
}

TsArray *ts_zlib_flush(TsZlib *z) {
  if (z->ended) return ts_array_new(1, 0, NULL);
  return zlib_finish(z, Z_SYNC_FLUSH);
}

TsArray *ts_zlib_end(TsZlib *z) {
  if (z->ended) return ts_array_new(1, 0, NULL);
  return zlib_finish(z, Z_FINISH);
}

int32_t ts_zlib_ended(TsZlib *z) { return z->ended; }

// How many bytes have gone in and come out, which is what a program measuring
// a ratio asks for. Node keeps the same two on its stream.
double ts_zlib_bytes_written(TsZlib *z) { return (double)z->s.total_in; }
double ts_zlib_bytes_read(TsZlib *z) { return (double)z->s.total_out; }

// --------------------------------------------------- the raw streams for ws
//
// `runtime/ws.c`'s permessage-deflate. See `zlib.h` for why this is not the
// object above: what a message needs is the bytes where it can frame them,
// and the object answers a counted array per step.

struct TsZRaw {
  zng_stream s;
  int deflating;
  // Whether inflating reached the trailer, for the caller that has to refuse
  // an input that stopped short of one.
  int ended;
  unsigned char *out;
  size_t out_cap;
};

TsZRaw *tsi_zraw_new(int deflating, int wrap, int bits) {
  if (bits < 8 || bits > 15) bits = 15;
  // Eight is not a window a raw deflate stream can be opened at: zlib maps it
  // onto nine and then writes a stream a peer reading at eight cannot follow,
  // which is why RFC 7692 implementations use nine as the floor.
  if (bits == 8) bits = 9;
  // The same three offsets `window_of` applies to a one-shot, over a window
  // the caller chose rather than the fixed fifteen: a negotiated
  // `permessage-deflate` window is the reason this takes one at all.
  int window = bits;
  if (wrap == TSI_ZWRAP_RAW) window = -bits;
  else if (wrap == TSI_ZWRAP_GZIP) window = bits + 16;
  TsZRaw *z = calloc(1, sizeof *z);
  if (!z) return NULL;
  z->deflating = deflating;
  int rc = deflating ? zng_deflateInit2(&z->s, Z_DEFAULT_COMPRESSION, Z_DEFLATED,
                                        window, 8, Z_DEFAULT_STRATEGY)
                     : zng_inflateInit2(&z->s, window);
  if (rc != Z_OK) {
    free(z);
    return NULL;
  }
  return z;
}

void tsi_zraw_free(TsZRaw *z) {
  if (!z) return;
  if (z->deflating) zng_deflateEnd(&z->s);
  else zng_inflateEnd(&z->s);
  free(z->out);
  free(z);
}

void tsi_zraw_reset(TsZRaw *z) {
  if (!z) return;
  if (z->deflating) zng_deflateReset(&z->s);
  else zng_inflateReset(&z->s);
}

int tsi_zraw_run(TsZRaw *z, const unsigned char *in, size_t n, size_t cap,
                 int flush, const unsigned char **out, size_t *out_len,
                 char *err, size_t err_cap) {
  size_t len = 0;
  z->s.next_in = (const uint8_t *)in;
  z->s.avail_in = (uint32_t)n;
  // Inflating never takes `Z_FINISH`: the trailer is what ends the stream and
  // the loop below is what notices it. Passing it would ask the library to
  // finish into whatever room the last grow happened to leave.
  int mode = z->deflating ? flush : Z_NO_FLUSH;
  for (;;) {
    if (!z_grow((uint8_t **)&z->out, &z->out_cap, len + Z_CHUNK)) {
      snprintf(err, err_cap, "out of memory");
      return 0;
    }
    z->s.next_out = z->out + len;
    z->s.avail_out = (uint32_t)(z->out_cap - len);
    int rc = z->deflating ? zng_deflate(&z->s, mode) : zng_inflate(&z->s, mode);
    len = z->out_cap - z->s.avail_out;
    // What a peer can make this process allocate, which is the whole reason a
    // bound is passed in: a kilobyte of zeroes deflates to a few dozen bytes
    // and a message nobody bounded inflates to whatever the sender chose.
    if (cap && len > cap) {
      snprintf(err, err_cap, "the message inflated past what this socket will assemble");
      return 0;
    }
    if (rc == Z_STREAM_END) {
      z->ended = 1;
      break;
    }
    if (rc == Z_BUF_ERROR && z->s.avail_out > 0) break;
    if (rc != Z_OK) {
      snprintf(err, err_cap, "%s", zerror(rc, z->s.msg));
      return 0;
    }
    if (z->s.avail_out > 0 && z->s.avail_in == 0 && mode != Z_FINISH) break;
  }
  *out = z->out;
  *out_len = len;
  return 1;
}

// Whether an inflating stream has seen the end of what it was reading.
//
// A `DecompressionStream` whose input stopped short is an error rather than a
// short answer, which is what node does: the bytes it gave back are a prefix
// of something and saying nothing about that is the divergence.
int tsi_zraw_ended(const TsZRaw *z) {
  return z && !z->deflating && z->ended;
}

// ------------------------------------------------------------- the checksums

// `crc32` and `adler32`, which node exposes and which a program checking a
// gzip member by hand needs. The seed is the caller's, so a checksum over
// several chunks is the same call again.
// The `_z` forms, which take a `size_t` length: the ones taking a 32-bit one
// are deprecated upstream and the warning set here refuses a deprecated call.
double ts_zlib_crc32(double seed, TsArray *data) {
  return (double)zng_crc32_z((uint32_t)seed, (const uint8_t *)data->data,
                             (size_t)data->len);
}

double ts_zlib_adler32(double seed, TsArray *data) {
  return (double)zng_adler32_z((uint32_t)seed, (const uint8_t *)data->data,
                               (size_t)data->len);
}

// --------------------------------------- `CompressionStream` and its inverse

// The Compression Streams standard, which is this file's persistent stream
// behind the transform `runtime/stream.c` already has. The three format names
// are the same three framings a one-shot takes, so nothing new is decided
// here: `gzip` is the member with its header and trailer, `deflate` is the
// zlib wrapper node's own name for it hides, and `deflate-raw` is neither.
//
// It is built through `tsi_transform_new_codec` rather than by naming the
// transform's insides, which is what keeps `stream.c` from naming this file:
// zlib-ng is 150 KB and every program that touches a stream would link it.
typedef struct {
  TsZRaw *z;
  int deflating;
} ZStream;

// The bytes a step produced, copied out of the stream's own buffer, which the
// next call overwrites.
static TsArray *zstream_take(const unsigned char *out, size_t len) {
  TsArray *a = ts_array_new(1, (int64_t)len, NULL);
  if (len) memcpy(a->data, out, len);
  return a;
}

// The three a stream can fail with, as literals: a failed stream keeps the
// pointer it was given and a reader may hold the readable half after the sink
// has gone, so what zlib wrote into a buffer cannot travel.
static const char *const Z_STREAM_BROKEN =
    "the compression stream failed";
static const char *const Z_INPUT_BROKEN =
    "the compressed input could not be read";
static const char *const Z_INPUT_SHORT =
    "the compressed input ended before the stream did";

static TsArray *zstream_step(void *ctx, const TsArray *in, const char **why) {
  ZStream *z = ctx;
  const unsigned char *out = NULL;
  size_t out_len = 0;
  char err[160] = {0};
  const unsigned char *bytes = in ? (const unsigned char *)in->data : NULL;
  size_t n = in ? (size_t)in->len : 0;
  // No flush between chunks: the whole stream is the unit here, and a sync
  // flush per chunk costs five bytes each and a worse ratio. That is the one
  // thing this wants differently from `permessage-deflate`, where a message
  // has to be readable on its own.
  if (!tsi_zraw_run(z->z, bytes, n, 0, TSI_ZFLUSH_NONE, &out, &out_len, err,
                    sizeof err)) {
    *why = z->deflating ? Z_STREAM_BROKEN : Z_INPUT_BROKEN;
    return NULL;
  }
  return zstream_take(out, out_len);
}

static TsArray *zstream_finish(void *ctx, const char **why) {
  ZStream *z = ctx;
  const unsigned char *out = NULL;
  size_t out_len = 0;
  char err[160] = {0};
  if (!tsi_zraw_run(z->z, NULL, 0, 0,
                    z->deflating ? TSI_ZFLUSH_FINISH : TSI_ZFLUSH_NONE, &out,
                    &out_len, err, sizeof err)) {
    *why = z->deflating ? Z_STREAM_BROKEN : Z_INPUT_BROKEN;
    return NULL;
  }
  // Input that stopped short of the trailer is an error rather than a short
  // answer: what came back is a prefix of something, and node refuses it too.
  if (!z->deflating && !tsi_zraw_ended(z->z)) {
    *why = Z_INPUT_SHORT;
    return NULL;
  }
  return zstream_take(out, out_len);
}

static void zstream_drop(void *ctx) {
  ZStream *z = ctx;
  tsi_zraw_free(z->z);
  free(z);
}

static const TsCodecOps zstream_ops = {zstream_step, zstream_finish,
                                       zstream_drop};

// `deflating` is which of the two classes this is, and `wrap` which of the
// three formats. Both are settled at the call: the format is a string literal
// there, so a name neither class has is a compile error rather than a throw.
TsTransform *ts_compression_stream_new(int32_t deflating, int32_t wrap) {
  ZStream *z = calloc(1, sizeof *z);
  if (!z) trap("out of memory building a CompressionStream");
  z->deflating = deflating ? 1 : 0;
  z->z = tsi_zraw_new(z->deflating, (int)wrap, 15);
  if (!z->z) trap("zlib refused a compression stream");
  return tsi_transform_new_codec(&zstream_ops, z);
}
