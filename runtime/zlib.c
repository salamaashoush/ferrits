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

// A number as JavaScript writes it, which is the program's to hand over rather
// than this file's to call. Writing a double that way is sixteen kilobytes of
// tables, and the only numbers here that are not whole are ones a program
// wrote in an options object: so a call that wrote one passes this, a call
// that wrote none passes nothing, and a program that only ever inflates what
// it is given does not carry the tables for the sake of an error message.
typedef TsString *(*ZText)(double);

// What one transform is asked for, the options already held to node's ranges.
typedef struct ZJob {
  int deflating;
  int wrap;
  int level;
  // Whether a gzip stream is read as every member it holds, one after
  // another, which node's is and a `content-encoding` body here is not.
  int members;
  // The most bytes the answer may be, as the program wrote it: node compares
  // against the number itself and prints it unrounded, so 1.5 is a bound.
  double max;
  ZText text;
} ZJob;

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

// node's `addNumericalSeparator`: an underscore before every three characters
// counted from the right, a leading sign left out of the count.
static void z_separated(const char *val, char *out, size_t cap) {
  size_t n = strlen(val);
  size_t start = val[0] == '-' ? 1 : 0;
  size_t head = n;
  while (head >= start + 4) head -= 3;
  size_t at = 0;
  for (size_t i = 0; i < n && at + 2 < cap; i++) {
    if (i >= head && (i - head) % 3 == 0) out[at++] = '_';
    out[at++] = val[i];
  }
  out[at] = 0;
}

// How long node's words for an option out of its range can be.
enum { Z_WHY = 192 };

// One option as node's `checkRangesOrGetDefault` reads it. A NaN is the
// default, which covers an option the program did not write, one it wrote as
// `undefined` and one it computed as a NaN, exactly the three node defaults.
// Anything else outside the range answers zero with node's words in `why`,
// which are a `RangeError`'s under `ERR_OUT_OF_RANGE`: thrown by a call that
// answers a value and a rejection from one that answers a promise.
static int z_option(double v, const char *name, double lo, double hi, double def,
                    ZText text, double *out, char *why) {
  *out = isnan(v) ? def : v;
  if (isnan(v) || (isfinite(v) && v >= lo && v <= hi)) return 1;
  char got[48];
  if (v == 0) {
    // node prints a zero's sign here, and a number as JavaScript writes it has
    // none.
    snprintf(got, sizeof got, "%s", signbit(v) ? "-0" : "0");
  } else {
    TsString *s = text(v);
    // An integer past 2^32 is the one node groups; everything else is the
    // number as JavaScript writes it.
    if (isfinite(v) && v == trunc(v) && fabs(v) > 4294967296.0) {
      z_separated(tsi_cstr(s), got, sizeof got);
    } else {
      snprintf(got, sizeof got, "%s", tsi_cstr(s));
    }
    ts_str_drop(s);
  }
  if (isfinite(v)) {
    snprintf(why, Z_WHY,
             "The value of \"options.%s\" is out of range. It must be >= %.0f "
             "and <= %.0f. Received %s",
             name, lo, hi, got);
  } else {
    snprintf(why, Z_WHY,
             "The value of \"options.%s\" is out of range. It must be a finite "
             "number. Received %s",
             name, got);
  }
  return 0;
}

// `level`, which node hands zlib as an integer: a fraction inside the range is
// accepted and loses its fraction. The default is `Z_DEFAULT_COMPRESSION`,
// passed through as the -1 it is so that what it means stays zlib's to say.
//
// No `text` is a call that wrote no options, and then there is nothing to
// read: what arrived in their place is not looked at.
static int z_level(double level, ZText text, int *out, char *why) {
  double v = Z_DEFAULT_COMPRESSION;
  if (text && !z_option(level, "level", -1, 9, v, text, &v, why)) return 0;
  *out = (int)v;
  return 1;
}

// `level` first, which is the order node reads the two in and so which of
// two bad options a program is told about.
static int z_job(ZJob *j, double wrap, double level, double max, int32_t deflating,
                 ZText text, char *why) {
  memset(j, 0, sizeof *j);
  j->deflating = deflating;
  j->wrap = (int)wrap;
  j->members = 1;
  j->max = Z_MAX_LENGTH;
  j->text = text;
  return z_level(level, text, &j->level, why)
         && (!text
             || z_option(max, "maxOutputLength", 1, Z_MAX_LENGTH, Z_MAX_LENGTH, text,
                         &j->max, why));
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
      ? zng_deflateInit2(&r->s, j->level, Z_DEFLATED, window_of(j->wrap), 8,
                         Z_DEFAULT_STRATEGY)
      : zng_inflateInit2(&r->s, window_of(j->wrap));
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
  uint8_t *room = malloc(Z_NODE_CHUNK);
  uint64_t bound = (uint64_t)j->max;
  uint64_t held = 0;
  size_t at = 0;
  for (int finish = stream ? 0 : 1; room && finish < 2; finish++) {
    // The second write carries no bytes: whatever the first left unread is
    // what followed the end of the stream.
    if (stream && finish) r.in_len = r.in_at;
    for (;;) {
      size_t made;
      int rc = z_step(&r, finish, room + at, Z_NODE_CHUNK - at, &made);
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
  if (j->text) {
    TsString *n = j->text(j->max);
    snprintf(msg, cap, "Cannot create a Buffer larger than %s bytes", tsi_cstr(n));
    ts_str_drop(n);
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
  ZJob j = {0};
  j.wrap = gzip ? WRAP_GZIP : WRAP_ZLIB;
  j.max = Z_MAX_LENGTH;
  uint8_t *buf = NULL;
  ZFail f;
  if (!z_whole(&j, (const uint8_t *)in, in_len, &buf, out_len, &f)) {
    snprintf(err, err_cap, "%s", f.text[0] ? f.text : zerror(f.rc, NULL));
    return 0;
  }
  *out = buf;
  return 1;
}

// The synchronous half, which is what node's `*Sync` names are. It is on the
// calling thread because that is what synchronous means, and a program that
// wants the pool writes the promise-returning name.
TsArray *ts_zlib_sync(TsArray *data, double wrap, double level, double max,
                      int32_t deflating, ZText text) {
  ZJob j;
  char why[Z_WHY];
  if (!z_job(&j, wrap, level, max, deflating, text, why)) {
    tsi_throw_coded("RangeError", "ERR_OUT_OF_RANGE", why);
  }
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
  free(z->in);
  free(z->out);
  free(z);
}

// The promise-returning half, which is node's callback API without the
// callback. A megabyte at level 6 is about twelve milliseconds of processor
// time, so this is a pool job rather than a stall on the loop thread.
//
// An option out of its range is a rejection rather than a throw, a function
// that answers a promise having nothing else to fail through. node's callback
// form throws it where the call is written, and `util.promisify` over that
// form, which is what this stands in for, turns the throw into the same
// rejection.
TsPromise *ts_zlib_async(TsArray *data, double wrap, double level, double max,
                         int32_t deflating, ZText text) {
  TsPromise *p = tsi_promise_for_array();
  ZJob j;
  char why[Z_WHY];
  if (!z_job(&j, wrap, level, max, deflating, text, why)) {
    z_reject(p, tsi_coded_error("RangeError", "ERR_OUT_OF_RANGE", why), why);
    return p;
  }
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

void *ts_zlib_new(double wrap, double level, int32_t deflating, ZText text) {
  // Before there is anything to give back: an inflater holds `level` to the
  // range as well, as node's does, and throws from here.
  int effort;
  char why[Z_WHY];
  if (!z_level(level, text, &effort, why)) {
    tsi_throw_coded("RangeError", "ERR_OUT_OF_RANGE", why);
  }
  TsZlib *z = ts_alloc((int64_t)sizeof(TsZlib));
  memset(z, 0, sizeof *z);
  z->rc = 1;
  z->kind = TS_OBJ_ZLIB;
  z->deflating = deflating;
  int rc = deflating
      ? zng_deflateInit2(&z->s, effort, Z_DEFLATED, window_of((int)wrap), 8,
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
