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
#include "fs.h"
#include "pool.h"
#include "stream.h"
#include "text.h"

#include "zlib-ng.h"
#include "zlib.h"

#include <math.h>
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

// The bound on a whole answer where the program names none, which is node's:
// the longest a `Buffer` may be, `buffer.kMaxLength`.
#define Z_MAX_LENGTH 9007199254740991.0

// The room node's one-shot gives the library at each step, its
// `Z_DEFAULT_CHUNK`. Nothing here is sized by it; it is what decides which of
// two failures a stream that has both is reported as.
enum { Z_NODE_CHUNK = 16384 };

// The most zlib is offered at once, either side: it counts both in 32 bits.
#define Z_OFFER ((size_t)UINT32_MAX)

// node's numbering of what a stream does, `node_zlib_mode`, which is the
// framing and the direction in one number: what `lib/node/zlib.ts` hands
// over and what each name it exports stands for.
enum {
  ZM_DEFLATE = 1,
  ZM_INFLATE = 2,
  ZM_GZIP = 3,
  ZM_GUNZIP = 4,
  ZM_DEFLATERAW = 5,
  ZM_INFLATERAW = 6,
  ZM_UNZIP = 7,
};

static int mode_deflates(int mode) {
  return mode == ZM_DEFLATE || mode == ZM_GZIP || mode == ZM_DEFLATERAW;
}

static int mode_wrap(int mode) {
  switch (mode) {
    case ZM_GZIP:
    case ZM_GUNZIP: return WRAP_GZIP;
    case ZM_DEFLATERAW:
    case ZM_INFLATERAW: return WRAP_RAW;
    case ZM_UNZIP: return WRAP_ANY;
    default: return WRAP_ZLIB;
  }
}

// The window bits as the library takes them, from the ones a program wrote:
// node's `ZlibContext::Init`, which is zlib's own encoding of the framing.
static int mode_bits(int mode, int bits) {
  if (mode == ZM_GZIP || mode == ZM_GUNZIP) return bits + 16;
  if (mode == ZM_UNZIP) return bits + 32;
  if (mode == ZM_DEFLATERAW || mode == ZM_INFLATERAW) return -bits;
  return bits;
}

// What one transform is asked for, the options already held to node's ranges
// by `lib/node/zlib.ts`.
typedef struct ZJob {
  int deflating;
  int wrap;
  int level;
  int bits;
  int mem_level;
  int strategy;
  // Whether a gzip stream is read as every member it holds, one after
  // another, which node's is and a `content-encoding` body here is not.
  int members;
  // The room node's stream gives the library at each step, which decides
  // which of two failures one that has both is reported as.
  size_t chunk;
  // The most bytes the answer may be, as the program wrote it: node compares
  // against the number itself and prints it unrounded, so 1.5 is a bound.
  // `max_text` is how JavaScript writes it, from the caller, and null for the
  // default.
  double max;
  TsString *max_text;
} ZJob;

static void z_defaults(ZJob *j, int deflating, int wrap) {
  memset(j, 0, sizeof *j);
  j->deflating = deflating;
  j->wrap = wrap;
  j->level = Z_DEFAULT_COMPRESSION;
  j->bits = window_of(wrap);
  j->mem_level = 8;
  j->strategy = Z_DEFAULT_STRATEGY;
  j->members = 1;
  j->chunk = Z_NODE_CHUNK;
  j->max = Z_MAX_LENGTH;
}

static void z_job(ZJob *j, double mode, double bits, double level, double mem_level,
                  double strategy, double chunk, double max, TsString *max_text) {
  int m = (int)mode;
  z_defaults(j, mode_deflates(m), mode_wrap(m));
  j->bits = mode_bits(m, (int)bits);
  j->level = (int)level;
  j->mem_level = (int)mem_level;
  j->strategy = (int)strategy;
  j->chunk = (size_t)chunk;
  j->max = max;
  j->max_text = max_text;
}

// Why a transform did not answer: zlib's status and its own words where it
// gave any, or that the answer outgrew its bound.
typedef struct ZFail {
  int past;
  int rc;
  char text[64];
} ZFail;

static void z_refused(ZFail *f, int rc, const char *msg) {
  f->past = 0;
  f->rc = rc;
  snprintf(f->text, sizeof f->text, "%s", msg ? msg : "");
}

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
static size_t first_size(const ZJob *j, const uint8_t *in, size_t in_len) {
  if (j->deflating) return in_len + in_len / 8 + 1024;
  // The trailer is gzip's, so a stream being sniffed only has one if it turned
  // out to be gzip. Reading it is safe either way: it is a hint that the loop
  // grows past when it is wrong.
  if ((j->wrap == WRAP_GZIP || j->wrap == WRAP_ANY) && in_len >= 4 && in[0] == 0x1f
      && in[1] == 0x8b) {
    uint32_t isize = (uint32_t)in[in_len - 4] | ((uint32_t)in[in_len - 3] << 8)
                     | ((uint32_t)in[in_len - 2] << 16)
                     | ((uint32_t)in[in_len - 1] << 24);
    // The field is modulo 2^32, so it is a hint rather than a promise: a
    // member larger than 4 GB reports the remainder and the loop grows past
    // it. It is also whatever the sender wrote, so one claiming more than
    // deflate can expand to, which is 1032 to 1, is not believed: twenty bytes
    // saying four gigabytes would otherwise be four gigabytes asked for. One
    // byte more than nothing, because `Z_FINISH` into a zero-length buffer is
    // `Z_BUF_ERROR` rather than the end.
    if (isize && isize / 1032 <= in_len) {
      return (size_t)isize < SIZE_MAX ? (size_t)isize + 1 : SIZE_MAX;
    }
  }
  size_t want = in_len > SIZE_MAX / 4 ? SIZE_MAX : in_len * 4;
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

// A transform under way: the library's stream and how far through the input
// it is.
typedef struct ZRun {
  zng_stream s;
  int deflating;
  // Decided once, from the framing asked for or from the first two bytes.
  int members;
  // Whether the last step was offered the whole of what input was left, and
  // whether it was told to finish as well. zlib counts in 32 bits, so the
  // first is only ever false for an input longer than that.
  int last;
  int finishing;
  const uint8_t *in;
  size_t in_len;
  size_t in_at;
} ZRun;

// Answers zlib's status, the stream being open only where that is `Z_OK`.
static int z_begin(ZRun *r, const ZJob *j, const uint8_t *in, size_t in_len) {
  // An empty array may have no storage at all, and stepping a null pointer
  // is undefined even by nothing.
  static const uint8_t none[1] = {0};
  memset(r, 0, sizeof *r);
  r->deflating = j->deflating;
  r->in = in ? in : none;
  r->in_len = in_len;
  // node's binding decides `unzip` by the two bytes a gzip member starts
  // with, and from then on the stream is a gzip one for this purpose too.
  r->members = !j->deflating && j->members
               && (j->wrap == WRAP_GZIP
                   || (j->wrap == WRAP_ANY && in_len >= 2 && in[0] == 0x1f
                       && in[1] == 0x8b));
  return j->deflating
      ? zng_deflateInit2(&r->s, j->level, Z_DEFLATED, j->bits, j->mem_level, j->strategy)
      : zng_inflateInit2(&r->s, j->bits);
}

static void z_finish(ZRun *r) {
  if (r->deflating) {
    zng_deflateEnd(&r->s);
  } else {
    zng_inflateEnd(&r->s);
  }
}

// One call into the library with `room` bytes at `out` to answer into, the
// way node's binding makes one. Answers zlib's status and how much it wrote.
//
// A gzip stream that ends with input left over is followed by another member
// unless the next byte is a zero, which is padding; node resets and reads on
// inside the same call, so two members joined end to end are one answer and
// anything else after a member is a header that does not check.
static int z_step(ZRun *r, int finish, uint8_t *out, size_t room, size_t *made) {
  size_t space = room < Z_OFFER ? room : Z_OFFER;
  r->s.next_out = out;
  r->s.avail_out = (uint32_t)space;
  int rc;
  for (;;) {
    size_t left = r->in_len - r->in_at;
    size_t give = left < Z_OFFER ? left : Z_OFFER;
    // Only on the last piece of an input longer than zlib can count: asked to
    // finish with more to come, it would report the stream as cut short.
    r->last = give == left;
    r->finishing = finish && r->last;
    int flush = r->finishing ? Z_FINISH : Z_NO_FLUSH;
    r->s.next_in = r->in + r->in_at;
    r->s.avail_in = (uint32_t)give;
    rc = r->deflating ? zng_deflate(&r->s, flush) : zng_inflate(&r->s, flush);
    r->in_at += give - r->s.avail_in;
    if (rc != Z_STREAM_END || !r->members || r->in_at == r->in_len
        || r->in[r->in_at] == 0) {
      break;
    }
    if (zng_inflateReset(&r->s) != Z_OK) {
      rc = Z_STREAM_ERROR;
      break;
    }
  }
  *made = space - r->s.avail_out;
  return rc;
}

// The whole transform, on whatever thread the caller is, in as few calls as
// the room allows: one, where the first size was right. That is the case
// worth keeping, because a step that ends short of the stream has to copy
// what it wrote into the library's window for the next one to refer back to.
//
// Answers zero having said why in `f`, with zlib's own words or none.
static int z_whole(const ZJob *j, const uint8_t *in, size_t in_len, uint8_t **out,
                   size_t *out_len, ZFail *f) {
  ZRun r;
  int rc = z_begin(&r, j, in, in_len);
  if (rc != Z_OK) {
    z_refused(f, rc, r.s.msg);
    return 0;
  }
  // One byte past the bound is all it takes to know the bound was passed, so
  // that is the most this ever holds: what a `maxOutputLength` is for is a
  // few kilobytes that inflate to gigabytes.
  uint64_t bound = (uint64_t)j->max;
  size_t limit = bound >= (uint64_t)SIZE_MAX ? SIZE_MAX : (size_t)bound + 1;
  size_t cap = first_size(j, in, in_len);
  if (cap > limit) cap = limit;
  size_t at = 0;
  uint8_t *buf = malloc(cap);
  if (!buf) {
    z_refused(f, Z_MEM_ERROR, NULL);
    goto fail;
  }
  for (;;) {
    size_t before = r.in_at;
    size_t made;
    rc = z_step(&r, 1, buf + at, cap - at, &made);
    at += made;
    if ((uint64_t)at > bound) {
      z_refused(f, Z_OK, NULL);
      f->past = 1;
      goto fail;
    }
    if (rc == Z_STREAM_END) break;
    // Room to spare and nowhere to go: told to finish, or having neither read
    // nor written, the library is saying the input ended before the stream.
    int stuck = r.s.avail_out != 0 && (r.finishing || (!made && r.in_at == before));
    if ((rc != Z_OK && rc != Z_BUF_ERROR) || stuck) {
      z_refused(f, rc, r.s.msg);
      goto fail;
    }
    // More of a long input to offer, or more of a long buffer to fill.
    if (at < cap) continue;
    size_t next = cap > limit / 2 ? limit : cap * 2;
    uint8_t *p = next > cap ? realloc(buf, next) : NULL;
    if (!p) {
      z_refused(f, Z_MEM_ERROR, NULL);
      goto fail;
    }
    buf = p;
    cap = next;
  }
  *out_len = at;
  *out = buf;
  z_finish(&r);
  return 1;
fail:
  free(buf);
  z_finish(&r);
  return 0;
}

// node's words for a status the library gave none of its own for.
static const char *z_node_words(int rc) {
  switch (rc) {
    case Z_OK:
    case Z_BUF_ERROR: return "unexpected end of file";
    case Z_NEED_DICT: return "Missing dictionary";
    default: return "Zlib error";
  }
}

// Which failure node reports, for a stream `z_whole` could not answer.
//
// node's one-shot gives the library sixteen kilobytes of room at a time and
// asks two things after each step, in this order: whether the library
// refused, and whether the answer has outgrown its bound. A stream that is
// both too long and broken is therefore whichever of the two a step reaches
// first, and `z_whole`, which hands over all its room at once, cannot say
// which. So the stream is read again the way node reads it, into room that is
// thrown away: only the order of two events is wanted, and it is only wanted
// for a call that is about to fail.
//
// `stream` is node's callback form, which goes through its `Transform`: the
// data is written without being told to finish, and the finish is a second
// write of nothing into what room the first left. The synchronous form is one
// write told to finish. They differ for input that ends early: the stream
// counts what the last step wrote before it learns the input is short.
//
// `f` keeps what it was given where this finds nothing to say.
static void z_verdict(const ZJob *j, int stream, const uint8_t *in, size_t in_len,
                      ZFail *f) {
  ZRun r;
  if (z_begin(&r, j, in, in_len) != Z_OK) return;
  size_t chunk = j->chunk;
  uint8_t *room = malloc(chunk);
  uint64_t bound = (uint64_t)j->max;
  uint64_t held = 0;
  size_t at = 0;
  for (int finish = stream ? 0 : 1; room && finish < 2; finish++) {
    // The second write carries no bytes: whatever the first left unread is
    // what followed the end of the stream.
    if (stream && finish) r.in_len = r.in_at;
    for (;;) {
      size_t made;
      int rc = z_step(&r, finish, room + at, chunk - at, &made);
      int stuck = r.s.avail_out != 0 && r.finishing;
      if ((rc != Z_OK && rc != Z_BUF_ERROR && rc != Z_STREAM_END)
          || (rc != Z_STREAM_END && stuck)) {
        z_refused(f, rc, r.s.msg);
        goto done;
      }
      held += made;
      if (held > bound) {
        z_refused(f, Z_OK, NULL);
        f->past = 1;
        goto done;
      }
      // Room left over is the library having taken all it wants of this
      // write, which is where node stops making it.
      if (r.s.avail_out != 0) {
        at += made;
        if (r.last || rc == Z_STREAM_END) break;
      } else {
        at = 0;
      }
    }
  }
done:
  free(room);
  z_finish(&r);
}

// A whole transform as node's one-shot answers it, the failure included.
static int z_run(const ZJob *j, int stream, const uint8_t *in, size_t in_len,
                 uint8_t **out, size_t *out_len, ZFail *f) {
  if (z_whole(j, in, in_len, out, out_len, f)) return 1;
  // Deflating cannot be refused by the library, so the bound is the only
  // thing that can have stopped it and there is no order to settle.
  if (!j->deflating) z_verdict(j, stream, in, in_len, f);
  if (!f->past && !f->text[0]) {
    snprintf(f->text, sizeof f->text, "%s", z_node_words(f->rc));
  }
  return 0;
}

// zlib's name for a status, which is what node puts in an error's `code`.
static const char *z_code(int rc) {
  switch (rc) {
    case Z_OK: return "Z_OK";
    case Z_STREAM_END: return "Z_STREAM_END";
    case Z_NEED_DICT: return "Z_NEED_DICT";
    case Z_ERRNO: return "Z_ERRNO";
    case Z_STREAM_ERROR: return "Z_STREAM_ERROR";
    case Z_DATA_ERROR: return "Z_DATA_ERROR";
    case Z_MEM_ERROR: return "Z_MEM_ERROR";
    case Z_BUF_ERROR: return "Z_BUF_ERROR";
    case Z_VERSION_ERROR: return "Z_VERSION_ERROR";
    default: return "Z_UNKNOWN_ERROR";
  }
}

// The error node reports a failure as, its message left in `msg` for a
// program with no `Error` to make one of. The library's refusal is a plain
// `Error` carrying zlib's status as `errno` and its name as `code`; an answer
// past its bound is node's own `ERR_BUFFER_TOO_LARGE`, a `RangeError`.
static void *z_error(const ZFail *f, const ZJob *j, char *msg, size_t cap) {
  if (!f->past) {
    snprintf(msg, cap, "%s", f->text);
    return tsi_status_error(msg, f->rc, z_code(f->rc));
  }
  if (j->max_text) {
    snprintf(msg, cap, "Cannot create a Buffer larger than %s bytes", tsi_cstr(j->max_text));
  } else {
    // The default, which is a whole number.
    snprintf(msg, cap, "Cannot create a Buffer larger than %.0f bytes", j->max);
  }
  return tsi_coded_error("RangeError", "ERR_BUFFER_TOO_LARGE", msg);
}

// The one-shot an HTTP client needs, over a body it already has whole.
//
// It is here rather than in the client because `z_whole` is here, and it is
// one-shot rather than streaming because a response body is complete before
// anything decodes it: the framing said how long it was, or the connection
// ended. `gzip` picks the framing, which is the whole of what
// `content-encoding` decides between.
int32_t tsi_inflate(const void *in, size_t in_len, int32_t gzip, void **out,
                    size_t *out_len, char *err, size_t err_cap) {
  ZJob j;
  z_defaults(&j, 0, gzip ? WRAP_GZIP : WRAP_ZLIB);
  // A `content-encoding` body is one member.
  j.members = 0;
  uint8_t *buf = NULL;
  ZFail f;
  if (!z_whole(&j, (const uint8_t *)in, in_len, &buf, out_len, &f)) {
    snprintf(err, err_cap, "%s", f.text[0] ? f.text : zerror(f.rc, NULL));
    return 0;
  }
  *out = buf;
  return 1;
}

// The synchronous half, which is what node's `*Sync` names are when nothing
// asks for what only its stream can do: one call over the whole input rather
// than node's sixteen kilobytes at a time, answering what node's would. It is
// on the calling thread because that is what synchronous means.
TsArray *ts_zlib_sync(TsArray *data, double mode, double bits, double level,
                      double mem_level, double strategy, double chunk, double max,
                      TsString *max_text) {
  ZJob j;
  z_job(&j, mode, bits, level, mem_level, strategy, chunk, max, max_text);
  uint8_t *out = NULL;
  size_t n = 0;
  ZFail f;
  if (!z_run(&j, 0, (const uint8_t *)data->data, (size_t)data->len, &out, &n, &f)) {
    char msg[96];
    void *e = z_error(&f, &j, msg, sizeof msg);
    if (!e) tsi_throw_message(msg);
    ts_throw(e, tsi_error_ops);
  }
  TsArray *a = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(a->data, out, n);
  free(out);
  return a;
}

// `run` executes on a pool thread, so nothing in it touches a counted value:
// the input was copied before submission, the answer is plain bytes the
// completion turns into an array, and a failure is a status and some words
// the completion turns into an error.
typedef struct ZWork {
  TsWork w;
  TsPromise *promise;
  // The job's `max_text`, held until the completion has made its error.
  ZJob job;
  uint8_t *in; size_t in_len;
  uint8_t *out; size_t out_len;
  int failed;
  ZFail fail;
} ZWork;

static void z_work_run(TsWork *w) {
  ZWork *z = (ZWork *)w;
  z->failed = !z_run(&z->job, 1, z->in, z->in_len, &z->out, &z->out_len, &z->fail);
}

// A rejection carrying `e`, or `msg` alone for a program with no `Error` to
// have made one of.
static void z_reject(TsPromise *p, void *e, const char *msg) {
  if (e) {
    tsi_promise_reject_owned(p, e);
  } else {
    tsi_promise_settle_error(p, msg);
  }
}

static void z_work_done(TsWork *w) {
  ZWork *z = (ZWork *)w;
  if (z->failed) {
    char msg[96];
    void *e = z_error(&z->fail, &z->job, msg, sizeof msg);
    z_reject(z->promise, e, msg);
  } else {
    TsArray *a = ts_array_new(1, (int64_t)z->out_len, NULL);
    if (z->out_len) memcpy(a->data, z->out, z->out_len);
    tsi_promise_settle_array(z->promise, a);
  }
  ts_promise_drop(z->promise);
  if (z->job.max_text) ts_str_drop(z->job.max_text);
  free(z->in);
  free(z->out);
  free(z);
}

// The same whole transform on the pool, for node's callback names and this
// compiler's promise-returning ones. A megabyte at level 6 is about twelve
// milliseconds of processor time, so this is a pool job rather than a stall on
// the loop thread.
TsPromise *ts_zlib_async(TsArray *data, double mode, double bits, double level,
                         double mem_level, double strategy, double chunk, double max,
                         TsString *max_text) {
  TsPromise *p = tsi_promise_for_array();
  ZJob j;
  z_job(&j, mode, bits, level, mem_level, strategy, chunk, max, max_text);
  if (max_text) ts_str_dup(max_text);
  ZWork *z = calloc(1, sizeof *z);
  if (!z) trap("out of memory starting a compression");
  z->job = j;
  if (data->len > 0) {
    z->in = malloc((size_t)data->len);
    if (!z->in) trap("out of memory starting a compression");
    memcpy(z->in, data->data, (size_t)data->len);
    z->in_len = (size_t)data->len;
  }
  z->promise = p;
  ts_promise_dup(p);
  z->w.run = z_work_run;
  z->w.done = z_work_done;
  if (!tsi_loop_submit(&z->w)) {
    tsi_promise_settle_error(p, "could not start a compression");
    ts_promise_drop(p);
    if (max_text) ts_str_drop(max_text);
    free(z->in);
    free(z);
  }
  return p;
}

// ------------------------------------------------------------- the engine
//
// node's `binding.Zlib`, its `ZlibContext`: one library stream that
// `lib/node/zlib.ts` writes a run of input through into a run of an output
// buffer, and that answers how much of each was left. Everything a stream
// does with those two numbers, the chunks it slices, the buffer it replaces
// and the write it makes again, is node's `lib/zlib.js` ported there.
//
// A write runs on the calling thread, where node's goes to the pool, and its
// callback on a later turn of the loop, where node's pool answer arrives. The
// trip to the pool is the price of a JIT that cannot run C beside the loop; a
// step here is bounded by the output buffer, sixteen kilobytes by default, and
// costs less than the trip did.
typedef struct TsZlib {
  int32_t rc;
  int32_t kind;
  zng_stream s;
  int mode;
  // Whether the library's stream has been set up, which node does at the
  // first write, and whether it has since been ended.
  int inited;
  int closed;
  int err;
  int flush;
  int gzip_id_bytes_read;
  int reject_garbage;
  int level, bits, mem_level, strategy;
  uint8_t *dict;
  size_t dict_len;
  // What the last write left of each side, node's `_writeState`.
  uint32_t avail_in;
  uint32_t avail_out;
  // Why the last write failed, as node's `onerror` is handed it.
  const char *message;
} TsZlib;

enum { GZIP_ID1 = 0x1f, GZIP_ID2 = 0x8b };

static void zlib_end(TsZlib *z) {
  if (z->inited && !z->closed) {
    if (mode_deflates(z->mode)) zng_deflateEnd(&z->s);
    else zng_inflateEnd(&z->s);
  }
  z->closed = 1;
  free(z->dict);
  z->dict = NULL;
  z->dict_len = 0;
}

void ts_zlib_dup(void *p) {
  TsZlib *z = p;
  if (z && z->rc != TS_RC_PERSISTENT) z->rc++;
}

void ts_zlib_drop(void *p) {
  TsZlib *z = p;
  if (!z || z->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (z->rc <= 0 || (z->kind & TS_KIND_MASK) != TS_OBJ_ZLIB)
    rc_fail("drop of a zlib engine already freed", z);
#endif
  if (--z->rc > 0) return;
  zlib_end(z);
  ts_free(z, (int64_t)sizeof(TsZlib));
}

TS_ELEM_OPS(ts_elem_zlib, void, ts_zlib_dup, ts_zlib_drop);

// `new binding.Zlib(mode)` and its `init`, the options already held to
// node's ranges. The library's stream is set up at the first write, which is
// where node reports a failure to.
TsZlib *ts_zlib_open(double mode, double bits, double level, double mem_level,
                     double strategy, TsArray *dict, int32_t reject_garbage) {
  TsZlib *z = ts_alloc((int64_t)sizeof(TsZlib));
  memset(z, 0, sizeof *z);
  z->rc = 1;
  z->kind = TS_OBJ_ZLIB;
  z->mode = (int)mode;
  z->bits = mode_bits(z->mode, (int)bits);
  z->level = (int)level;
  z->mem_level = (int)mem_level;
  z->strategy = (int)strategy;
  z->reject_garbage = reject_garbage;
  if (dict && dict->len > 0) {
    z->dict = malloc((size_t)dict->len);
    if (!z->dict) trap("out of memory keeping a zlib dictionary");
    memcpy(z->dict, dict->data, (size_t)dict->len);
    z->dict_len = (size_t)dict->len;
  }
  return z;
}

// `SetDictionary`: where the stream has one, given to the library up front
// for the two that take it then. An inflater with a zlib header is given it
// when the library asks.
static int zlib_set_dictionary(TsZlib *z) {
  if (!z->dict) return 1;
  z->err = Z_OK;
  if (z->mode == ZM_DEFLATE || z->mode == ZM_DEFLATERAW) {
    z->err = zng_deflateSetDictionary(&z->s, z->dict, (uint32_t)z->dict_len);
  } else if (z->mode == ZM_INFLATERAW) {
    z->err = zng_inflateSetDictionary(&z->s, z->dict, (uint32_t)z->dict_len);
  }
  if (z->err != Z_OK) {
    z->message = z->s.msg ? z->s.msg : "Failed to set dictionary";
    return 0;
  }
  return 1;
}

static int zlib_init(TsZlib *z) {
  if (z->inited) return 1;
  z->s.msg = NULL;
  z->err = mode_deflates(z->mode)
      ? zng_deflateInit2(&z->s, z->level, Z_DEFLATED, z->bits, z->mem_level, z->strategy)
      : zng_inflateInit2(&z->s, z->bits);
  if (z->err != Z_OK) {
    z->closed = 1;
    return 0;
  }
  z->inited = 1;
  zlib_set_dictionary(z);
  return 1;
}

// node's `DoThreadPoolWork`, a step of the library under the flush the write
// asked for, with `unzip` deciding its framing from the first two bytes and a
// gzip stream read on into the next member where one follows.
static void zlib_step(TsZlib *z) {
  if (mode_deflates(z->mode)) {
    z->err = zng_deflate(&z->s, z->flush);
    return;
  }
  if (z->mode == ZM_UNZIP) {
    const uint8_t *next = z->s.avail_in > 0 ? z->s.next_in : NULL;
    if (z->gzip_id_bytes_read == 0 && next) {
      if (*next == GZIP_ID1) {
        z->gzip_id_bytes_read = 1;
        next = z->s.avail_in > 1 ? next + 1 : NULL;
      } else {
        z->mode = ZM_INFLATE;
      }
    }
    if (z->mode == ZM_UNZIP && z->gzip_id_bytes_read == 1 && next) {
      if (*next == GZIP_ID2) {
        z->gzip_id_bytes_read = 2;
        z->mode = ZM_GUNZIP;
      } else {
        z->mode = ZM_INFLATE;
      }
    }
  }
  z->err = zng_inflate(&z->s, z->flush);
  if (z->mode != ZM_INFLATERAW && z->err == Z_NEED_DICT && z->dict) {
    z->err = zng_inflateSetDictionary(&z->s, z->dict, (uint32_t)z->dict_len);
    if (z->err == Z_OK) {
      z->err = zng_inflate(&z->s, z->flush);
    } else if (z->err == Z_DATA_ERROR) {
      // Both say `Z_DATA_ERROR`, and a bad dictionary is told apart from bad
      // input by being reported as the missing one.
      z->err = Z_NEED_DICT;
    }
  }
  while (z->s.avail_in > 0 && z->mode == ZM_GUNZIP && z->err == Z_STREAM_END
         && !z->reject_garbage && z->s.next_in[0] != 0x00) {
    // Another member, or trailing bytes that are not padding: either way the
    // stream starts again and the library says which.
    z->err = zng_inflateReset(&z->s);
    if (z->err != Z_OK) break;
    z->err = zng_inflate(&z->s, z->flush);
  }
}

// node's `GetErrorInfo`: which statuses are a failure, and its words for one
// the library gave none of its own for.
static int zlib_failed(TsZlib *z) {
  const char *words = NULL;
  switch (z->err) {
    case Z_OK:
    case Z_BUF_ERROR:
      if (z->s.avail_out != 0 && z->flush == Z_FINISH) words = "unexpected end of file";
      break;
    case Z_STREAM_END: break;
    case Z_NEED_DICT: words = z->dict ? "Bad dictionary" : "Missing dictionary"; break;
    default: words = "Zlib error"; break;
  }
  if (!words) return 0;
  z->message = z->s.msg ? z->s.msg : words;
  return 1;
}

[[noreturn]] static void zlib_out_of_range(const char *which) {
  char why[64];
  snprintf(why, sizeof why, "%s buffer is out of bounds", which);
  tsi_throw_coded("RangeError", "ERR_OUT_OF_RANGE", why);
}

// `handle.write` and `handle.writeSync`, which differ in when the answer is
// looked at and not in what it is. Answers whether the step succeeded; where
// it did not, `message`, `errno` and `code` are what node's `onerror` is
// handed.
int32_t ts_zlib_write(TsZlib *z, double flush, TsArray *in, double in_off, double in_len,
                      TsArray *out, double out_off, double out_len) {
  if (z->closed && z->inited) tsi_throw_message("zlib binding closed");
  if (in_off < 0 || in_len < 0 || in_off + in_len > (double)in->len) zlib_out_of_range("input");
  if (out_off < 0 || out_len < 0 || out_off + out_len > (double)out->len) zlib_out_of_range("output");
  z->message = NULL;
  if (!zlib_init(z)) {
    z->message = "Zlib error";
    return 0;
  }
  static const uint8_t none[1] = {0};
  z->s.next_in = in->data ? (const uint8_t *)in->data + (size_t)in_off : none;
  z->s.avail_in = (uint32_t)in_len;
  z->s.next_out = (uint8_t *)out->data + (size_t)out_off;
  z->s.avail_out = (uint32_t)out_len;
  z->flush = (int)flush;
  zlib_step(z);
  if (zlib_failed(z)) return 0;
  z->avail_in = z->s.avail_in;
  z->avail_out = z->s.avail_out;
  return 1;
}

double ts_zlib_avail_in(TsZlib *z) { return z->avail_in; }
double ts_zlib_avail_out(TsZlib *z) { return z->avail_out; }
void *ts_zlib_error(TsZlib *z) {
  return tsi_status_error(z->message ? z->message : "Zlib error", z->err, z_code(z->err));
}

// `ResetStream`: back to where it started, the dictionary given again.
int32_t ts_zlib_reset(TsZlib *z) {
  z->message = NULL;
  if (!zlib_init(z)) {
    z->message = "Failed to init stream before reset";
    return 0;
  }
  z->err = Z_OK;
  if (mode_deflates(z->mode)) z->err = zng_deflateReset(&z->s);
  else if (z->mode != ZM_UNZIP) z->err = zng_inflateReset(&z->s);
  if (z->err != Z_OK) {
    z->message = z->s.msg ? z->s.msg : "Failed to reset stream";
    return 0;
  }
  return zlib_set_dictionary(z);
}

// `SetParams`, which only a deflater has.
int32_t ts_zlib_params(TsZlib *z, double level, double strategy) {
  z->message = NULL;
  if (!zlib_init(z)) {
    z->message = "Failed to init stream before set parameters";
    return 0;
  }
  z->err = Z_OK;
  if (z->mode == ZM_DEFLATE || z->mode == ZM_DEFLATERAW) {
    z->err = zng_deflateParams(&z->s, (int)level, (int)strategy);
  }
  if (z->err != Z_OK && z->err != Z_BUF_ERROR) {
    z->message = z->s.msg ? z->s.msg : "Failed to set parameters";
    return 0;
  }
  return 1;
}

void ts_zlib_close(TsZlib *z) { zlib_end(z); }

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

// A format the program computed rather than wrote: which of the three it
// names, or node's `TypeError` for a name neither class has.
int32_t ts_compression_format(TsString *format, int32_t deflating) {
  const char *f = format ? tsi_cstr(format) : "undefined";
  if (strcmp(f, "deflate") == 0) return 0;
  if (strcmp(f, "gzip") == 0) return 1;
  if (strcmp(f, "deflate-raw") == 0) return 2;
  if (strcmp(f, "brotli") == 0) {
    tsi_throw_named("TypeError", "a brotli CompressionStream is not built: brotli is a second "
                                 "library and a second format beside zlib");
  }
  char msg[512];
  snprintf(msg, sizeof msg,
           "Failed to construct '%s': 1st argument '%.400s' is not a valid enum value of type "
           "CompressionFormat.",
           deflating ? "CompressionStream" : "DecompressionStream", f);
  ts_throw(tsi_coded_error("TypeError", "ERR_INVALID_ARG_VALUE", msg), tsi_error_ops);
}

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
