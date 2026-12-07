// `Blob`, from the File API, which WinterTC's Minimum Common API requires and
// which `Response.blob()` and `Request.blob()` were refused by name for.
//
// A blob is immutable bytes and a media type. It keeps the parts it was made
// from rather than one run of them, because that is what a program can see:
// `blob.stream()` yields one chunk per part in node, and a blob made of three
// strings reads back as three chunks.
//
// A slice copies rather than sharing. The standard says a slice is a view over
// the same bytes and nothing observable follows from which it is, a blob being
// immutable; what sharing would buy is memory on a program that slices a large
// one, and what it would cost is the aliasing decision `NEXT-IO.md` stage 11
// has not made yet. `ROADMAP.md` names it.
#include "blob.h"

#include "arraybuffer.h"
#include "async.h"
#include "collections.h"
#include "encoding.h"
#include "except.h"
#include "rt.h"
#include "stream.h"
#include "text.h"

#include <math.h>
#include <stdlib.h>
#include <string.h>

typedef struct BlobPart {
  char *data;
  int64_t len;
} BlobPart;

struct TsBlob {
  int32_t rc;
  int32_t kind;
  // Whether this is a `File`, which is a blob with a name and a modification
  // time and nothing else. One object rather than two, because everything a
  // program does with the bytes is the same: the surface differs by two
  // members and the two types differ so that `blob.name` is not a thing.
  int32_t is_file;
  BlobPart *parts;
  int64_t nparts;
  int64_t size;
  // Normalised at construction and never after: lower-cased where every byte
  // is one the standard allows in a type, and empty where any is not.
  TsString *type;
  // A file's, and null for a blob. The time is node's `Date.now()` at
  // construction where the call left it out, which is what the standard says.
  TsString *name;
  double last_modified;
};

void ts_blob_dup(void *p) {
  TsBlob *b = p;
  if (!b || b->rc == TS_RC_PERSISTENT) return;
  b->rc++;
}

void ts_blob_drop(void *p) {
  TsBlob *b = p;
  if (!b || b->rc == TS_RC_PERSISTENT) return;
  if (--b->rc > 0) return;
  for (int64_t i = 0; i < b->nparts; i++) free(b->parts[i].data);
  free(b->parts);
  ts_str_drop(b->type);
  ts_str_drop(b->name);
  ts_free(b, (int64_t)sizeof(TsBlob));
}

TS_ELEM_OPS(ts_elem_blob, void, ts_blob_dup, ts_blob_drop);

// The standard's rule, which node follows: a type every byte of which is
// between 0x20 and 0x7E is kept, lower-cased, and anything else becomes the
// empty string. There is no parse here and no check that it is a media type at
// all, which is why `new Blob(["x"], { type: "bad type" }).type` is
// `"bad type"` rather than empty.
static TsString *blob_type_of(TsString *raw) {
  if (!raw || raw->len == 0) return ts_str_new_lit("");
  const char *d = tsi_bytes(raw);
  int64_t n = raw->len;
  for (int64_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    if (c < 0x20 || c > 0x7E) return ts_str_new_lit("");
  }
  char *out = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  for (int64_t i = 0; i < n; i++) {
    char c = d[i];
    out[i] = (c >= 'A' && c <= 'Z') ? (char)(c + 32) : c;
  }
  out[n] = '\0';
  return tsi_str_known(out, n, n);
}

static TsBlob *blob_alloc(int64_t nparts, TsString *type) {
  TsBlob *b = ts_alloc((int64_t)sizeof(TsBlob));
  memset(b, 0, sizeof *b);
  b->rc = 1;
  b->kind = TS_OBJ_BLOB;
  b->type = blob_type_of(type);
  if (nparts > 0) {
    b->parts = calloc((size_t)nparts, sizeof *b->parts);
    if (!b->parts) trap("out of memory building a blob");
  }
  return b;
}

static void blob_add(TsBlob *b, const char *p, int64_t n) {
  char *copy = malloc((size_t)n ? (size_t)n : 1);
  if (!copy) trap("out of memory building a blob");
  if (n) memcpy(copy, p, (size_t)n);
  b->parts[b->nparts].data = copy;
  b->parts[b->nparts].len = n;
  b->nparts++;
  b->size += n;
}

// A second blob over the same bytes, which is what a structured clone of one
// is: node answers a `Blob` with the same size and type, and `===` against the
// source is false there.
//
// The parts are copied one for one rather than run together, because `stream()`
// yields a chunk per part and a program can see the difference. The type is
// built fresh rather than shared: it is already normalised, so normalising it
// again answers the same bytes, and a copy that owns its own string is a copy
// no thread has to count atomically.
TsBlob *tsi_blob_copy(const TsBlob *b) {
  TsBlob *d = blob_alloc(b->nparts, b->type);
  for (int64_t i = 0; i < b->nparts; i++) blob_add(d, b->parts[i].data, b->parts[i].len);
  d->is_file = b->is_file;
  d->last_modified = b->last_modified;
  if (b->name) {
    ts_str_dup(b->name);
    d->name = b->name;
  }
  return d;
}

// `new Blob(parts, { type })`, where every part is a string. The three element
// types the standard allows are three entries rather than one that inspects
// what it was given: the compiler knows which it is at the call and the
// runtime would have to be told.
TsBlob *ts_blob_from_strings(TsArray *parts, TsString *type) {
  int64_t n = parts ? parts->len : 0;
  TsBlob *b = blob_alloc(n, type);
  for (int64_t i = 0; i < n; i++) {
    TsString *s = ts_load_ptr(parts->data + i * TS_PTR);
    if (!s) continue;
    blob_add(b, tsi_utf8(s), s->len);
  }
  return b;
}

TsBlob *ts_blob_from_bytes(TsArray *parts, TsString *type) {
  int64_t n = parts ? parts->len : 0;
  TsBlob *b = blob_alloc(n, type);
  for (int64_t i = 0; i < n; i++) {
    TsArray *a = ts_load_ptr(parts->data + i * TS_PTR);
    if (!a) continue;
    blob_add(b, a->data, a->len * a->elem_size);
  }
  return b;
}

// A blob made of blobs takes their parts rather than one run each, so the
// chunking a `stream()` answers is the same it would have been.
TsBlob *ts_blob_from_blobs(TsArray *parts, TsString *type) {
  int64_t n = parts ? parts->len : 0;
  int64_t total = 0;
  for (int64_t i = 0; i < n; i++) {
    TsBlob *o = ts_load_ptr(parts->data + i * TS_PTR);
    if (o) total += o->nparts;
  }
  TsBlob *b = blob_alloc(total, type);
  for (int64_t i = 0; i < n; i++) {
    TsBlob *o = ts_load_ptr(parts->data + i * TS_PTR);
    if (!o) continue;
    for (int64_t k = 0; k < o->nparts; k++) {
      blob_add(b, o->parts[k].data, o->parts[k].len);
    }
  }
  return b;
}

// One blob out of a byte run the caller already has, which is what a body read
// off the wire is.
TsBlob *tsi_blob_of(const char *p, int64_t n, TsString *type) {
  TsBlob *b = blob_alloc(n ? 1 : 0, type);
  if (n) blob_add(b, p, n);
  return b;
}

double ts_blob_size(TsBlob *b) { return (double)b->size; }

// `String(blob)`: the tag its class declares, which a `File` held as a
// `Blob` still answers with its own.
TsString *ts_blob_tag(TsBlob *b) {
  return ts_str_new_lit(b && b->is_file ? "[object File]" : "[object Blob]");
}

TsString *ts_blob_type(TsBlob *b) {
  ts_str_dup(b->type);
  return b->type;
}

int64_t tsi_blob_size(const TsBlob *b) { return b->size; }

const char *tsi_blob_part(const TsBlob *b, int64_t i, int64_t *n) {
  if (i < 0 || i >= b->nparts) return NULL;
  *n = b->parts[i].len;
  return b->parts[i].data;
}

int64_t tsi_blob_parts(const TsBlob *b) { return b->nparts; }

TsString *tsi_blob_type(const TsBlob *b) { return b->type; }

// Everything, in one run, for the two readers below.
//
// `malloc` rather than the runtime's allocator, and the caller frees it: what
// comes back here is copied into a string or a buffer and never becomes the
// storage of either, so a block from `tsi_bump_k` would be one `--stats` never
// sees back. That is what `tests/leaks/blob.ts` measured.
static char *blob_flat(const TsBlob *b, int64_t *n) {
  char *out = malloc((size_t)b->size + 1);
  if (!out) trap("out of memory reading a blob");
  int64_t at = 0;
  for (int64_t i = 0; i < b->nparts; i++) {
    memcpy(out + at, b->parts[i].data, (size_t)b->parts[i].len);
    at += b->parts[i].len;
  }
  out[at] = '\0';
  *n = at;
  return out;
}

// `text()`, which the standard says decodes UTF-8 and replaces what is not,
// which is `TextDecoder` without `fatal` rather than a second rule.
TsPromise *ts_blob_text(TsBlob *b) {
  TsPromise *p = tsi_promise_for_str();
  int64_t n = 0;
  char *bytes = blob_flat(b, &n);
  tsi_promise_settle_str(p, tsi_utf8_lenient((const unsigned char *)bytes, (size_t)n));
  free(bytes);
  return p;
}

TsPromise *ts_blob_bytes(TsBlob *b) {
  TsPromise *p = tsi_promise_for_array();
  TsArray *a = ts_array_new(1, b->size, NULL);
  int64_t at = 0;
  for (int64_t i = 0; i < b->nparts; i++) {
    memcpy(a->data + at, b->parts[i].data, (size_t)b->parts[i].len);
    at += b->parts[i].len;
  }
  tsi_promise_settle_array(p, a);
  return p;
}

// The bytes as an `ArrayBuffer`, which is a copy for the reason `bytes()` is:
// a blob is immutable and a buffer is not, so handing one out over the same
// storage would make the blob change under whoever else is holding it.
TsPromise *ts_blob_array_buffer(TsBlob *b) {
  TsPromise *p = tsi_promise_for(&ts_elem_buffer);
  int64_t n = 0;
  char *bytes = blob_flat(b, &n);
  tsi_promise_settle_ptr(p, tsi_buffer_of(bytes, n));
  free(bytes);
  return p;
}

// `slice(start, end, type)`, with the standard's clamping: a negative index is
// relative to the end, and anything outside the blob is the nearest edge.
TsBlob *ts_blob_slice(TsBlob *b, double start, double end, TsString *type) {
  int64_t size = b->size;
  int64_t from = tsi_clamp_index(start, size);
  int64_t to = end != end ? size : tsi_clamp_index(end, size);
  if (to < from) to = from;
  int64_t n = to - from;
  // A slice keeps the parts it spans rather than joining them, which is what
  // node answers: `blob.slice(0, 8)` over a blob of `"hello "` and `"world"`
  // streams as two chunks, not one. The first and the last are trimmed and
  // everything between travels whole.
  TsBlob *out = blob_alloc(b->nparts, type);
  int64_t taken = 0;
  int64_t seen = 0;
  for (int64_t i = 0; i < b->nparts && taken < n; i++) {
    int64_t plen = b->parts[i].len;
    int64_t pstart = seen;
    seen += plen;
    if (seen <= from) continue;
    int64_t off = from > pstart ? from - pstart : 0;
    int64_t take = plen - off;
    if (take > n - taken) take = n - taken;
    if (!take) continue;
    blob_add(out, b->parts[i].data + off, take);
    taken += take;
  }
  return out;
}

// `stream()`, which yields one chunk per part. The bytes are already here, so
// there is nothing to wait for and nothing to pull: they go in and the stream
// closes. A source with a `want` would be answering an appetite about memory
// that has already been spent.
void *ts_blob_stream(TsBlob *b) {
  TsStream *s = tsi_stream_new(NULL, NULL, 1);
  for (int64_t i = 0; i < b->nparts; i++) {
    if (!tsi_stream_push(s, b->parts[i].data, b->parts[i].len)) break;
  }
  tsi_stream_close(s);
  return s;
}

// ------------------------------------------------------------------ File
//
// A `File` is a blob with a name and a modification time, which is the whole
// of the difference: the bytes, the type, the readers and the slice are the
// blob's. So it is the same object with two fields filled in and a flag, and
// the two are separate *types* only so that `blob.name` is not a thing a
// program can write.

// The name and the time put on a blob the three constructors above just made,
// which is what turns it into a file. `when` is NaN where the call left it
// out, and the standard says that is the moment of construction.
int64_t ts_now_ms(void);

static TsBlob *as_file(TsBlob *b, TsString *name, double when) {
  b->is_file = 1;
  if (name) {
    ts_str_dup(name);
    b->name = name;
  } else {
    b->name = ts_str_new_lit("");
  }
  b->last_modified = isnan(when) ? (double)ts_now_ms() : when;
  return b;
}

TsBlob *tsi_blob_as_file(TsBlob *blob, TsString *filename) {
  if (blob->is_file && !filename) {
    ts_blob_dup(blob);
    return blob;
  }
  TsBlob *copy = tsi_blob_copy(blob);
  ts_str_drop(copy->name);
  copy->name = NULL;
  TsString *name = filename;
  if (!name) name = ts_str_new_lit("blob");
  as_file(copy, name, blob->is_file ? blob->last_modified : (double)NAN);
  if (!filename) ts_str_drop(name);
  return copy;
}

TsBlob *ts_file_from_strings(TsArray *parts, TsString *type, TsString *name, double when) {
  return as_file(ts_blob_from_strings(parts, type), name, when);
}

TsBlob *ts_file_from_bytes(TsArray *parts, TsString *type, TsString *name, double when) {
  return as_file(ts_blob_from_bytes(parts, type), name, when);
}

TsBlob *ts_file_from_blobs(TsArray *parts, TsString *type, TsString *name, double when) {
  return as_file(ts_blob_from_blobs(parts, type), name, when);
}

TsString *ts_file_name(TsBlob *b) {
  if (b && b->name) {
    ts_str_dup(b->name);
    return b->name;
  }
  return ts_str_new_lit("");
}

double ts_file_last_modified(TsBlob *b) { return b ? b->last_modified : 0; }

// `URL.createObjectURL` / `URL.revokeObjectURL`: thread-local registry mapping
// `blob:nodedata:<uuid>` strings to retained `TsBlob*` handles.
typedef struct TsObjectUrlEntry {
  char id[64];
  TsBlob *blob;
  struct TsObjectUrlEntry *next;
} TsObjectUrlEntry;

static _Thread_local TsObjectUrlEntry *object_urls = NULL;
static _Thread_local uint64_t object_url_seq = 0;

TsString *ts_url_create_object_url(TsBlob *blob) {
  if (!blob) return ts_str_new_lit("");
  uint64_t seq = ++object_url_seq;
  uint64_t a = (uint64_t)(uintptr_t)blob ^ (seq * UINT64_C(0x9E3779B97F4A7C15));
  uint64_t b = ((uint64_t)(uintptr_t)&object_urls ^ (seq * UINT64_C(0xBF58476D1CE4E5B9)));
  a ^= a >> 30;
  a *= UINT64_C(0xBF58476D1CE4E5B9);
  b ^= b >> 27;
  b *= UINT64_C(0x94D049BB133111EB);
  TsObjectUrlEntry *entry = malloc(sizeof *entry);
  if (!entry) trap("out of memory registering object URL");
  snprintf(entry->id, sizeof entry->id,
           "blob:nodedata:%08x-%04x-4%03x-%04x-%012llx",
           (unsigned)(a >> 32),
           (unsigned)((a >> 16) & 0xffffu),
           (unsigned)(a & 0x0fffu),
           (unsigned)(0x8000u | ((b >> 48) & 0x3fffu)),
           (unsigned long long)(b & UINT64_C(0xffffffffffff)));
  ts_blob_dup(blob);
  entry->blob = blob;
  entry->next = object_urls;
  object_urls = entry;
  return ts_str_new_lit(entry->id);
}

void ts_url_revoke_object_url(TsString *url) {
  if (!url) return;
  const char *s = tsi_cstr(url);
  TsObjectUrlEntry **pp = &object_urls;
  while (*pp) {
    TsObjectUrlEntry *cur = *pp;
    if (strcmp(cur->id, s) == 0) {
      *pp = cur->next;
      ts_blob_drop(cur->blob);
      free(cur);
      return;
    }
    pp = &cur->next;
  }
}
