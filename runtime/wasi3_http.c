// `wasi:http` 0.3, hosted. A request and a response are each a header
// list, a body stream and a future for the trailers, and there are two
// ways across the boundary. `handle` is the component's, called by the
// program with one of the runtime's own `Request`s and answering one of its
// `Response`s; `send` is the host's, answered through the runtime's own
// `fetch`, and lives in `wasi3_send.c` because `fetch` is where the record
// layer is linked. A body crosses whole. The reader drives a task to its
// end inside one call of the program, so a request's bytes are collected
// before the task starts, a response's before the promise settles, and a
// `send` goes out once the guest has finished writing what it sends; a
// guest that waits on a `send` with its body still open is waiting on
// itself, and is told so. `wasi_host.h` is what this asks of the engine.
#include "wasi_host.h"
#include "async.h"
#include "collections.h"
#include "except.h"
#include "http.h"
#include "text.h"
#include "url.h"

#include <ctype.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <strings.h>

// `result<_, error-code>` and its siblings carrying a handle or an
// `option<trailers>`: the discriminant, the case at eight and its payload
// at sixteen, forty bytes because one payload is a `u64`.
enum { HTTP_RESULT = 40 };
// The cases of `error-code` this host answers.
enum { HTTP_E_URI_INVALID = 19, HTTP_E_INTERNAL = 38 };
// The cases of `header-error`.
enum { HDR_E_SYNTAX = 0, HDR_E_FORBIDDEN = 1, HDR_E_IMMUTABLE = 2 };
enum { METHOD_OTHER = 9, SCHEME_OTHER = 2 };

typedef struct {
  char *name;
  int32_t nlen;
  char *value;
  int32_t vlen;
} Field;

// `fields`: counted, because a message and the handle `get-headers`
// answers share one list, and immutable from the moment a message holds
// it, as wasmtime has it.
typedef struct {
  int rc;
  int immutable;
  int n;
  int cap;
  Field *rows;
} Fields;

typedef struct {
  int rc;
  int immutable;
  int has[3];
  int64_t ns[3];
} ReqOpts;

typedef struct HttpMsg {
  int is_response;
  Fields *headers;
  int method;
  char *method_other;
  int32_t method_other_len;
  int has_scheme;
  int scheme;
  char *scheme_other;
  int32_t scheme_other_len;
  int has_authority;
  char *authority;
  int32_t authority_len;
  int has_path;
  char *path;
  int32_t path_len;
  ReqOpts *options;
  int32_t status;
  // The body. One the guest made is a stream the host reads into a sink;
  // one the host made is bytes here until `consume-body` makes the stream
  // the guest reads them from.
  TsWasiBody *contents;
  int host_made;
  char *bytes;
  int64_t bytes_len;
  int consumed;
} HttpMsg;

static const char *const METHOD_NAMES[] = {"GET", "HEAD", "POST", "PUT", "DELETE", "CONNECT", "OPTIONS", "TRACE", "PATCH"};

static const char *const HTTP_ERROR_NAMES[] = {
  "DNS-timeout", "DNS-error", "destination-not-found", "destination-unavailable", "destination-IP-prohibited",
  "destination-IP-unroutable", "connection-refused", "connection-terminated", "connection-timeout",
  "connection-read-timeout", "connection-write-timeout", "connection-limit-reached", "TLS-protocol-error",
  "TLS-certificate-error", "TLS-alert-received", "HTTP-request-denied", "HTTP-request-length-required",
  "HTTP-request-body-size", "HTTP-request-method-invalid", "HTTP-request-URI-invalid", "HTTP-request-URI-too-long",
  "HTTP-request-header-section-size", "HTTP-request-header-size", "HTTP-request-trailer-section-size",
  "HTTP-request-trailer-size", "HTTP-response-incomplete", "HTTP-response-header-section-size",
  "HTTP-response-header-size", "HTTP-response-body-size", "HTTP-response-trailer-section-size",
  "HTTP-response-trailer-size", "HTTP-response-transfer-coding", "HTTP-response-content-coding",
  "HTTP-response-timeout", "HTTP-upgrade-failed", "HTTP-protocol-error", "loop-detected", "configuration-error",
  "internal-error",
};

// The names a header list may not carry, which are the connection's own
// rather than the message's: wasmtime's list.
static const char *const FORBIDDEN_HEADERS[] = {"connection", "keep-alive", "proxy-connection", "transfer-encoding", "upgrade", "http2-settings"};

static void *http_alloc(size_t n) {
  void *p = calloc(1, n);
  if (!p) trap("out of memory in a WASI component");
  return p;
}

static char *http_dup(const char *s, int64_t n) {
  char *d = malloc((size_t)n + 1);
  if (!d) trap("out of memory in a WASI component");
  if (n) memcpy(d, s, (size_t)n);
  d[n] = 0;
  return d;
}

// A runtime string over a copy of these bytes.
static TsString *http_str(const char *s, int64_t n) {
  char *b = tsi_bump_k((size_t)n + 1, TS_K_STR_DATA);
  if (n) memcpy(b, s, (size_t)n);
  b[n] = 0;
  return tsi_str_alloc(b, n);
}

static void *http_of(int32_t h, int kind) {
  return tsi_wasi_handle(h, kind)->u.p3;
}

static int32_t http_handle(int kind, void *p) {
  int32_t h = tsi_wasi_handle_new(kind);
  tsi_wasi_handle_at(h)->u.p3 = p;
  return h;
}

// A token, which is what a header name and a method are.
static int http_token(const char *s, int32_t n) {
  if (n <= 0) return 0;
  for (int32_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)s[i];
    if (c <= 32 || c >= 127) return 0;
    if (strchr("\"(),/:;<=>?@[\\]{}", (int)c)) return 0;
  }
  return 1;
}

static int http_value_ok(const char *s, int32_t n) {
  for (int32_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)s[i];
    if (c == 0 || c == '\r' || c == '\n') return 0;
  }
  return 1;
}

static int http_forbidden(const char *name, int32_t n) {
  for (size_t i = 0; i < sizeof FORBIDDEN_HEADERS / sizeof *FORBIDDEN_HEADERS; i++) {
    if ((int32_t)strlen(FORBIDDEN_HEADERS[i]) == n && strncasecmp(FORBIDDEN_HEADERS[i], name, (size_t)n) == 0) return 1;
  }
  return 0;
}

// ---- fields

static Fields *fields_new(void) {
  Fields *f = http_alloc(sizeof *f);
  f->rc = 1;
  return f;
}

static void fields_drop(Fields *f) {
  if (!f || --f->rc > 0) return;
  for (int i = 0; i < f->n; i++) {
    free(f->rows[i].name);
    free(f->rows[i].value);
  }
  free(f->rows);
  free(f);
}

static Fields *fields_of(int32_t h) {
  return http_of(h, TSI_WASI_H_FIELDS);
}

// Names are kept lowercased, which is what `http::HeaderName` does under
// wasmtime and what makes `get` case-insensitive.
static void fields_push(Fields *f, const char *name, int32_t nlen, const char *value, int32_t vlen) {
  if (f->n == f->cap) {
    int cap = f->cap ? f->cap * 2 : 8;
    Field *rows = realloc(f->rows, (size_t)cap * sizeof *rows);
    if (!rows) trap("out of memory in a WASI component");
    f->rows = rows;
    f->cap = cap;
  }
  Field *r = &f->rows[f->n++];
  r->name = http_dup(name, nlen);
  for (int32_t i = 0; i < nlen; i++) r->name[i] = (char)tolower((unsigned char)r->name[i]);
  r->nlen = nlen;
  r->value = http_dup(value, vlen);
  r->vlen = vlen;
}

static int fields_match(const Field *r, const char *name, int32_t nlen) {
  return r->nlen == nlen && strncasecmp(r->name, name, (size_t)nlen) == 0;
}

static void fields_remove(Fields *f, const char *name, int32_t nlen) {
  int k = 0;
  for (int i = 0; i < f->n; i++) {
    if (fields_match(&f->rows[i], name, nlen)) {
      free(f->rows[i].name);
      free(f->rows[i].value);
    } else {
      f->rows[k++] = f->rows[i];
    }
  }
  f->n = k;
}

static Fields *fields_clone(const Fields *f) {
  Fields *c = fields_new();
  for (int i = 0; i < f->n; i++) fields_push(c, f->rows[i].name, f->rows[i].nlen, f->rows[i].value, f->rows[i].vlen);
  return c;
}

// What may stop a change to a list: which `header-error` it is, or -1.
static int32_t fields_refuses(const Fields *f, const char *name, int32_t nlen) {
  if (f->immutable) return HDR_E_IMMUTABLE;
  if (!http_token(name, nlen)) return HDR_E_SYNTAX;
  if (http_forbidden(name, nlen)) return HDR_E_FORBIDDEN;
  return -1;
}

// `result<_, header-error>`, `result<fields, header-error>` and
// `result<list<field-value>, header-error>`: twenty bytes, the error's
// case at four, the value at four.
static void hdr_err(TsWasmMemory *m, int32_t ret, int32_t code) {
  char *p = tsi_wasi_area(m, ret, 20);
  memset(p, 0, 20);
  p[0] = 1;
  p[4] = (char)code;
}

static void hdr_ok(TsWasmMemory *m, int32_t ret) {
  memset(tsi_wasi_area(m, ret, 20), 0, 20);
}

// The values under a name as a `list<list<u8>>` at `at`: the list first,
// since an allocation in the guest may move its memory, and the two words
// naming it after.
static void put_values(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t at, const Fields *f, const char *name, int32_t nlen) {
  int n = 0;
  for (int i = 0; i < f->n; i++) n += fields_match(&f->rows[i], name, nlen);
  int32_t base = n ? tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)n * 8) : 0;
  int k = 0;
  for (int i = 0; i < f->n; i++) {
    const Field *r = &f->rows[i];
    if (!fields_match(r, name, nlen)) continue;
    tsi_wasi_put_bytes(m, realloc_fn, base + k * 8, r->value, r->vlen);
    k++;
  }
  char *p = tsi_wasi_area(m, at, 8);
  tsi_wasi_put_u32(p, (uint32_t)base);
  tsi_wasi_put_u32(p + 4, (uint32_t)n);
}

int32_t ts_wasi3_http_fields_new(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return http_handle(TSI_WASI_H_FIELDS, fields_new());
}

void ts_wasi3_http_fields_from_list(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ptr, int32_t n, int32_t ret) {
  (void)realloc_fn;
  Fields *f = fields_new();
  for (int32_t i = 0; i < n; i++) {
    const char *e = tsi_wasi_area(m, ptr + i * 16, 16);
    int32_t np = (int32_t)tsi_wasi_get_u32(e), nl = (int32_t)tsi_wasi_get_u32(e + 4);
    int32_t vp = (int32_t)tsi_wasi_get_u32(e + 8), vl = (int32_t)tsi_wasi_get_u32(e + 12);
    const char *name = tsi_wasi_area(m, np, nl);
    const char *value = tsi_wasi_area(m, vp, vl);
    int32_t why = fields_refuses(f, name, nl);
    if (why < 0 && !http_value_ok(value, vl)) why = HDR_E_SYNTAX;
    if (why >= 0) {
      fields_drop(f);
      hdr_err(m, ret, why);
      return;
    }
    fields_push(f, name, nl, value, vl);
  }
  int32_t h = http_handle(TSI_WASI_H_FIELDS, f);
  char *p = tsi_wasi_area(m, ret, 20);
  memset(p, 0, 20);
  tsi_wasi_put_u32(p + 4, (uint32_t)h);
}

void ts_wasi3_http_fields_get(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t name, int32_t nlen, int32_t ret) {
  Fields *f = fields_of(h);
  char *key = http_dup(tsi_wasi_area(m, name, nlen), nlen);
  put_values(m, realloc_fn, ret, f, key, nlen);
  free(key);
}

int32_t ts_wasi3_http_fields_has(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t name, int32_t nlen) {
  (void)realloc_fn;
  Fields *f = fields_of(h);
  const char *key = tsi_wasi_area(m, name, nlen);
  for (int i = 0; i < f->n; i++) {
    if (fields_match(&f->rows[i], key, nlen)) return 1;
  }
  return 0;
}

void ts_wasi3_http_fields_set(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t name, int32_t nlen, int32_t vals, int32_t nvals, int32_t ret) {
  (void)realloc_fn;
  Fields *f = fields_of(h);
  const char *key = tsi_wasi_area(m, name, nlen);
  int32_t why = fields_refuses(f, key, nlen);
  for (int32_t i = 0; why < 0 && i < nvals; i++) {
    const char *e = tsi_wasi_area(m, vals + i * 8, 8);
    int32_t vp = (int32_t)tsi_wasi_get_u32(e), vl = (int32_t)tsi_wasi_get_u32(e + 4);
    if (!http_value_ok(tsi_wasi_area(m, vp, vl), vl)) why = HDR_E_SYNTAX;
  }
  if (why >= 0) {
    hdr_err(m, ret, why);
    return;
  }
  char *k = http_dup(key, nlen);
  fields_remove(f, k, nlen);
  for (int32_t i = 0; i < nvals; i++) {
    const char *e = tsi_wasi_area(m, vals + i * 8, 8);
    int32_t vp = (int32_t)tsi_wasi_get_u32(e), vl = (int32_t)tsi_wasi_get_u32(e + 4);
    fields_push(f, k, nlen, tsi_wasi_area(m, vp, vl), vl);
  }
  free(k);
  hdr_ok(m, ret);
}

void ts_wasi3_http_fields_delete(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t name, int32_t nlen, int32_t ret) {
  (void)realloc_fn;
  Fields *f = fields_of(h);
  const char *key = tsi_wasi_area(m, name, nlen);
  int32_t why = fields_refuses(f, key, nlen);
  if (why >= 0) {
    hdr_err(m, ret, why);
    return;
  }
  fields_remove(f, key, nlen);
  hdr_ok(m, ret);
}

void ts_wasi3_http_fields_get_and_delete(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t name, int32_t nlen, int32_t ret) {
  Fields *f = fields_of(h);
  const char *key = tsi_wasi_area(m, name, nlen);
  int32_t why = fields_refuses(f, key, nlen);
  if (why >= 0) {
    hdr_err(m, ret, why);
    return;
  }
  char *k = http_dup(key, nlen);
  put_values(m, realloc_fn, ret + 4, f, k, nlen);
  fields_remove(f, k, nlen);
  free(k);
  tsi_wasi_area(m, ret, 1)[0] = 0;
}

void ts_wasi3_http_fields_append(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t name, int32_t nlen, int32_t val, int32_t vlen, int32_t ret) {
  (void)realloc_fn;
  Fields *f = fields_of(h);
  const char *key = tsi_wasi_area(m, name, nlen);
  const char *value = tsi_wasi_area(m, val, vlen);
  int32_t why = fields_refuses(f, key, nlen);
  if (why < 0 && !http_value_ok(value, vlen)) why = HDR_E_SYNTAX;
  if (why >= 0) {
    hdr_err(m, ret, why);
    return;
  }
  fields_push(f, key, nlen, value, vlen);
  hdr_ok(m, ret);
}

void ts_wasi3_http_fields_copy_all(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  Fields *f = fields_of(h);
  int32_t base = f->n ? tsi_wasi_galloc(m, realloc_fn, 4, (int64_t)f->n * 16) : 0;
  for (int i = 0; i < f->n; i++) {
    tsi_wasi_put_bytes(m, realloc_fn, base + i * 16, f->rows[i].name, f->rows[i].nlen);
    tsi_wasi_put_bytes(m, realloc_fn, base + i * 16 + 8, f->rows[i].value, f->rows[i].vlen);
  }
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)base);
  tsi_wasi_put_u32(p + 4, (uint32_t)f->n);
}

int32_t ts_wasi3_http_fields_clone(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return http_handle(TSI_WASI_H_FIELDS, fields_clone(fields_of(h)));
}

void ts_wasi3_http_fields_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  fields_drop(fields_of(h));
  tsi_wasi_handle_free(h);
}

// ---- request options

static ReqOpts *opts_of(int32_t h) {
  return http_of(h, TSI_WASI_H_REQOPTS);
}

static ReqOpts *opts_new(void) {
  ReqOpts *o = http_alloc(sizeof *o);
  o->rc = 1;
  return o;
}

static void opts_drop(ReqOpts *o) {
  if (o && --o->rc == 0) free(o);
}

// `option<duration>`: sixteen bytes, the nanoseconds at eight.
static void put_duration(TsWasmMemory *m, int32_t ret, const ReqOpts *o, int which) {
  char *p = tsi_wasi_area(m, ret, 16);
  memset(p, 0, 16);
  if (!o->has[which]) return;
  p[0] = 1;
  tsi_wasi_put_u64(p + 8, (uint64_t)o->ns[which]);
}

// `result<_, request-options-error>`: the same twenty bytes as a header
// error's, `immutable` being its second case.
static void set_duration(TsWasmMemory *m, int32_t h, int which, int32_t has, int64_t ns, int32_t ret) {
  ReqOpts *o = opts_of(h);
  if (o->immutable) {
    hdr_err(m, ret, 1);
    return;
  }
  o->has[which] = has != 0;
  o->ns[which] = ns;
  hdr_ok(m, ret);
}

int32_t ts_wasi3_http_request_options_new(TsWasmMemory *m, TsWasiRealloc realloc_fn) {
  (void)m;
  (void)realloc_fn;
  return http_handle(TSI_WASI_H_REQOPTS, opts_new());
}

void ts_wasi3_http_request_options_get_connect_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  put_duration(m, ret, opts_of(h), 0);
}

void ts_wasi3_http_request_options_set_connect_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t has, int64_t ns, int32_t ret) {
  (void)realloc_fn;
  set_duration(m, h, 0, has, ns, ret);
}

void ts_wasi3_http_request_options_get_first_byte_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  put_duration(m, ret, opts_of(h), 1);
}

void ts_wasi3_http_request_options_set_first_byte_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t has, int64_t ns, int32_t ret) {
  (void)realloc_fn;
  set_duration(m, h, 1, has, ns, ret);
}

void ts_wasi3_http_request_options_get_between_bytes_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  put_duration(m, ret, opts_of(h), 2);
}

void ts_wasi3_http_request_options_set_between_bytes_timeout(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t has, int64_t ns, int32_t ret) {
  (void)realloc_fn;
  set_duration(m, h, 2, has, ns, ret);
}

int32_t ts_wasi3_http_request_options_clone(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  ReqOpts *c = opts_new();
  const ReqOpts *o = opts_of(h);
  memcpy(c->has, o->has, sizeof c->has);
  memcpy(c->ns, o->ns, sizeof c->ns);
  return http_handle(TSI_WASI_H_REQOPTS, c);
}

void ts_wasi3_http_request_options_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  opts_drop(opts_of(h));
  tsi_wasi_handle_free(h);
}

// ---- messages

static HttpMsg *msg_new(int is_response) {
  HttpMsg *r = http_alloc(sizeof *r);
  r->is_response = is_response;
  r->headers = fields_new();
  r->status = 200;
  return r;
}

static void msg_free(HttpMsg *r) {
  fields_drop(r->headers);
  free(r->method_other);
  free(r->scheme_other);
  free(r->authority);
  free(r->path);
  opts_drop(r->options);
  if (r->contents) tsi_wasi3_body_release(r->contents);
  free(r->bytes);
  free(r);
}

static HttpMsg *msg_of(int32_t h, int kind) {
  return http_of(h, kind);
}

static int http_body_over(void *ctx) {
  HttpMsg *r = ctx;
  return !r->contents || tsi_wasi3_body_over(r->contents);
}

// The trailers the guest wrote, `result<option<trailers>, error-code>`:
// the fields, if any, are the host's now and nothing here sends trailers,
// so they are released.
static void drop_trailers(const char *p, int64_t n) {
  if (n < HTTP_RESULT || p[0] != 0 || p[8] != 1) return;
  int32_t h = (int32_t)tsi_wasi_get_u32(p + 12);
  if (tsi_wasi_handle_kind(h) == TSI_WASI_H_FIELDS) {
    fields_drop(fields_of(h));
    tsi_wasi_handle_free(h);
  }
}

static void pair_write(TsWasmMemory *m, int32_t ret, int32_t a, int32_t b) {
  char *p = tsi_wasi_area(m, ret, 8);
  tsi_wasi_put_u32(p, (uint32_t)a);
  tsi_wasi_put_u32(p + 4, (uint32_t)b);
}

static void put_method(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret, const HttpMsg *r) {
  memset(tsi_wasi_area(m, ret, 12), 0, 12);
  if (r->method == METHOD_OTHER) tsi_wasi_put_bytes(m, realloc_fn, ret + 4, r->method_other, r->method_other_len);
  tsi_wasi_area(m, ret, 1)[0] = (char)r->method;
}

// `option<string>`: twelve bytes, the string at four.
static void put_opt_string(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret, int has, const char *s, int32_t n) {
  memset(tsi_wasi_area(m, ret, 12), 0, 12);
  if (!has) return;
  tsi_wasi_put_bytes(m, realloc_fn, ret + 4, s, n);
  tsi_wasi_area(m, ret, 1)[0] = 1;
}

static int set_method(HttpMsg *r, int32_t disc, const char *s, int32_t n) {
  if (disc < 0 || disc > METHOD_OTHER) return 1;
  if (disc == METHOD_OTHER && !http_token(s, n)) return 1;
  free(r->method_other);
  r->method_other = NULL;
  r->method_other_len = 0;
  r->method = disc;
  if (disc == METHOD_OTHER) {
    r->method_other = http_dup(s, n);
    r->method_other_len = n;
  }
  return 0;
}

static void set_method_bytes(HttpMsg *r, const char *s, int32_t n) {
  for (int i = 0; i < METHOD_OTHER; i++) {
    if ((int32_t)strlen(METHOD_NAMES[i]) == n && strncmp(METHOD_NAMES[i], s, (size_t)n) == 0) {
      set_method(r, i, NULL, 0);
      return;
    }
  }
  set_method(r, METHOD_OTHER, s, n);
}

static void set_string(char **slot, int32_t *len, int *has, int32_t got, const char *s, int32_t n) {
  free(*slot);
  *slot = NULL;
  *len = 0;
  *has = got != 0;
  if (got) {
    *slot = http_dup(s, n);
    *len = n;
  }
}

// ---- request

static HttpMsg *req_of(int32_t h) {
  return msg_of(h, TSI_WASI_H_REQUEST);
}

void ts_wasi3_http_request_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t headers, int32_t has_contents, int32_t contents, int32_t trailers, int32_t has_options, int32_t options, int32_t ret) {
  (void)realloc_fn;
  HttpMsg *r = msg_new(0);
  fields_drop(r->headers);
  r->headers = fields_of(headers);
  r->headers->immutable = 1;
  tsi_wasi_handle_free(headers);
  if (has_options) {
    r->options = opts_of(options);
    r->options->immutable = 1;
    tsi_wasi_handle_free(options);
  }
  r->contents = has_contents ? tsi_wasi3_take_body(contents) : NULL;
  tsi_wasi3_take_future(trailers, drop_trailers);
  int32_t fut = r->contents ? tsi_wasi3_body_done_future(r->contents) : tsi_wasi3_resolved_future();
  pair_write(m, ret, http_handle(TSI_WASI_H_REQUEST, r), fut);
}

void ts_wasi3_http_request_get_method(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  put_method(m, realloc_fn, ret, req_of(h));
}

int32_t ts_wasi3_http_request_set_method(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t disc, int32_t ptr, int32_t len) {
  (void)realloc_fn;
  const char *s = disc == METHOD_OTHER ? tsi_wasi_area(m, ptr, len) : NULL;
  return set_method(req_of(h), disc, s, len);
}

void ts_wasi3_http_request_get_path_with_query(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  const HttpMsg *r = req_of(h);
  put_opt_string(m, realloc_fn, ret, r->has_path, r->path, r->path_len);
}

int32_t ts_wasi3_http_request_set_path_with_query(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t has, int32_t ptr, int32_t len) {
  (void)realloc_fn;
  HttpMsg *r = req_of(h);
  const char *s = has ? tsi_wasi_area(m, ptr, len) : NULL;
  if (has && !http_value_ok(s, len)) return 1;
  for (int32_t i = 0; has && i < len; i++) {
    if ((unsigned char)s[i] <= ' ') return 1;
  }
  set_string(&r->path, &r->path_len, &r->has_path, has, s, len);
  return 0;
}

// `option<scheme>`: sixteen bytes, the scheme's case at four and its
// string at eight.
void ts_wasi3_http_request_get_scheme(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  const HttpMsg *r = req_of(h);
  memset(tsi_wasi_area(m, ret, 16), 0, 16);
  if (!r->has_scheme) return;
  if (r->scheme == SCHEME_OTHER) tsi_wasi_put_bytes(m, realloc_fn, ret + 8, r->scheme_other, r->scheme_other_len);
  char *p = tsi_wasi_area(m, ret, 8);
  p[0] = 1;
  p[4] = (char)r->scheme;
}

int32_t ts_wasi3_http_request_set_scheme(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t has, int32_t disc, int32_t ptr, int32_t len) {
  (void)realloc_fn;
  HttpMsg *r = req_of(h);
  if (has && (disc < 0 || disc > SCHEME_OTHER)) return 1;
  const char *s = has && disc == SCHEME_OTHER ? tsi_wasi_area(m, ptr, len) : NULL;
  if (s && !http_token(s, len)) return 1;
  int other = has && disc == SCHEME_OTHER;
  set_string(&r->scheme_other, &r->scheme_other_len, &other, other, s, len);
  r->has_scheme = has != 0;
  r->scheme = has ? disc : 0;
  return 0;
}

void ts_wasi3_http_request_get_authority(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  const HttpMsg *r = req_of(h);
  put_opt_string(m, realloc_fn, ret, r->has_authority, r->authority, r->authority_len);
}

int32_t ts_wasi3_http_request_set_authority(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t has, int32_t ptr, int32_t len) {
  (void)realloc_fn;
  HttpMsg *r = req_of(h);
  const char *s = has ? tsi_wasi_area(m, ptr, len) : NULL;
  if (has && (len == 0 || !http_value_ok(s, len))) return 1;
  for (int32_t i = 0; has && i < len; i++) {
    if ((unsigned char)s[i] <= ' ' || s[i] == '/' || s[i] == '?' || s[i] == '#') return 1;
  }
  set_string(&r->authority, &r->authority_len, &r->has_authority, has, s, len);
  return 0;
}

// `option<request-options>`: eight bytes, a handle to the same options.
void ts_wasi3_http_request_get_options(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t ret) {
  (void)realloc_fn;
  HttpMsg *r = req_of(h);
  char *p = tsi_wasi_area(m, ret, 8);
  memset(p, 0, 8);
  if (!r->options) return;
  r->options->rc++;
  p[0] = 1;
  tsi_wasi_put_u32(p + 4, (uint32_t)http_handle(TSI_WASI_H_REQOPTS, r->options));
}

static int32_t headers_handle(HttpMsg *r) {
  r->headers->rc++;
  r->headers->immutable = 1;
  return http_handle(TSI_WASI_H_FIELDS, r->headers);
}

int32_t ts_wasi3_http_request_get_headers(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return headers_handle(req_of(h));
}

// `consume-body` takes the message and answers its body as a stream and
// the trailers as a future the host settles when the stream is over; the
// future the guest hands in is its word that it has finished, which the
// host reads and needs nothing from.
static void consume_body(TsWasmMemory *m, int32_t h, int kind, int32_t res, int32_t ret) {
  HttpMsg *r = msg_of(h, kind);
  if (r->consumed) ts_wasm_trap("`consume-body` on a body already consumed");
  if (!r->host_made) ts_wasm_trap("`consume-body` on a body the guest wrote, which this host does not hand back");
  r->consumed = 1;
  tsi_wasi3_take_future(res, NULL);
  int32_t stream, fut;
  tsi_wasi3_mem_stream(r->bytes ? r->bytes : http_dup("", 0), r->bytes_len, &stream, &fut);
  r->bytes = NULL;
  r->bytes_len = 0;
  msg_free(r);
  tsi_wasi_handle_free(h);
  pair_write(m, ret, stream, fut);
}

void ts_wasi3_http_request_consume_body(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t res, int32_t ret) {
  (void)realloc_fn;
  consume_body(m, h, TSI_WASI_H_REQUEST, res, ret);
}

void ts_wasi3_http_request_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  msg_free(req_of(h));
  tsi_wasi_handle_free(h);
}

// ---- response

static HttpMsg *res_of(int32_t h) {
  return msg_of(h, TSI_WASI_H_RESPONSE);
}

void ts_wasi3_http_response_new(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t headers, int32_t has_contents, int32_t contents, int32_t trailers, int32_t ret) {
  (void)realloc_fn;
  HttpMsg *r = msg_new(1);
  fields_drop(r->headers);
  r->headers = fields_of(headers);
  r->headers->immutable = 1;
  tsi_wasi_handle_free(headers);
  r->contents = has_contents ? tsi_wasi3_take_body(contents) : NULL;
  tsi_wasi3_take_future(trailers, drop_trailers);
  int32_t fut = r->contents ? tsi_wasi3_body_done_future(r->contents) : tsi_wasi3_resolved_future();
  pair_write(m, ret, http_handle(TSI_WASI_H_RESPONSE, r), fut);
}

int32_t ts_wasi3_http_response_get_status_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return res_of(h)->status;
}

int32_t ts_wasi3_http_response_set_status_code(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t code) {
  (void)m;
  (void)realloc_fn;
  code &= 0xffff;
  if (code < 100 || code > 999) return 1;
  res_of(h)->status = code;
  return 0;
}

int32_t ts_wasi3_http_response_get_headers(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  return headers_handle(res_of(h));
}

void ts_wasi3_http_response_consume_body(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h, int32_t res, int32_t ret) {
  (void)realloc_fn;
  consume_body(m, h, TSI_WASI_H_RESPONSE, res, ret);
}

void ts_wasi3_http_response_drop(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t h) {
  (void)m;
  (void)realloc_fn;
  msg_free(res_of(h));
  tsi_wasi_handle_free(h);
}

// ---- across the boundary

// Turns of the program's own loop until a promise the runtime made
// settles: the body of a request still arriving, a `fetch` on its way.
static void http_wait(TsPromise *p) {
  while (!ts_promise_settled(p)) tsi_loop_turn();
}

// The bytes a message's body settles to, or none where it cannot be read.
static int http_body_bytes(TsMessage *msg, char **out, int64_t *len) {
  TsPromise *p = ts_msg_bytes(msg);
  http_wait(p);
  if (tsi_promise_state(p) != 1) {
    tsi_promise_handled(p);
    ts_promise_drop(p);
    return 0;
  }
  uint64_t bits = ts_promise_take_value(p);
  TsArray *a;
  memcpy(&a, &bits, sizeof a);
  *len = a ? a->len : 0;
  *out = http_dup(a ? a->data : "", *len);
  if (a) ts_array_drop(a);
  ts_promise_drop(p);
  return 1;
}

static void msg_take_headers(HttpMsg *r, TsHeaders *hs) {
  int32_t n = tsi_headers_count(hs);
  for (int32_t i = 0; i < n; i++) {
    const char *name, *value;
    size_t nl, vl;
    tsi_headers_at(hs, i, &name, &nl, &value, &vl);
    fields_push(r->headers, name, (int32_t)nl, value, (int32_t)vl);
  }
  r->headers->immutable = 1;
}

// `result<response, error-code>` at `ret`, forty bytes: the handle at
// eight for `ok`; the case at eight and, for `internal-error`, its
// `option<string>` at sixteen for `err`.
static void http_result_ok(TsWasmMemory *m, int32_t ret, int32_t handle) {
  char *p = tsi_wasi_area(m, ret, HTTP_RESULT);
  memset(p, 0, HTTP_RESULT);
  tsi_wasi_put_u32(p + 8, (uint32_t)handle);
}

static void http_result_err(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret, int32_t code, const char *msg) {
  memset(tsi_wasi_area(m, ret, HTTP_RESULT), 0, HTTP_RESULT);
  if (msg) tsi_wasi_put_bytes(m, realloc_fn, ret + 20, msg, (int64_t)strlen(msg));
  char *p = tsi_wasi_area(m, ret, HTTP_RESULT);
  p[0] = 1;
  p[8] = (char)code;
  p[16] = msg ? 1 : 0;
}

static int http_entered;

int32_t ts_wasi3_http_begin(TsWasmMemory *m, TsWasiRealloc realloc_fn, void *msg) {
  (void)m;
  (void)realloc_fn;
  TsMessage *req = msg;
  if (http_entered) tsi_throw_named("TypeError", "a component is already handling a request; `handle` waits for one to finish");
  HttpMsg *r = msg_new(0);
  r->host_made = 1;
  TsString *ms = ts_msg_method(req);
  set_method_bytes(r, tsi_cstr(ms), (int32_t)ms->len);
  ts_str_drop(ms);
  TsString *us = ts_msg_url(req);
  TsUrlParts parts;
  TsUrl *keep = NULL;
  if (tsi_url_parts(us, NULL, &parts, &keep) == 1) {
    r->has_scheme = 1;
    r->scheme = parts.secure ? 1 : 0;
    int32_t deflt = parts.secure ? 443 : 80;
    char authority[512];
    int n = parts.port == deflt
              ? snprintf(authority, sizeof authority, "%.*s", (int)parts.host_len, parts.host)
              : snprintf(authority, sizeof authority, "%.*s:%d", (int)parts.host_len, parts.host, parts.port);
    if (n > 0 && (size_t)n < sizeof authority) set_string(&r->authority, &r->authority_len, &r->has_authority, 1, authority, n);
    char *path = malloc(parts.path_len + parts.query_len + 2);
    if (!path) trap("out of memory in a WASI component");
    memcpy(path, parts.path, parts.path_len);
    memcpy(path + parts.path_len, parts.query, parts.query_len);
    int32_t plen = (int32_t)(parts.path_len + parts.query_len);
    if (plen == 0) {
      path[0] = '/';
      plen = 1;
    }
    set_string(&r->path, &r->path_len, &r->has_path, 1, path, plen);
    free(path);
    tsi_url_parts_free(keep);
  } else {
    const char *raw = tsi_cstr(us);
    set_string(&r->path, &r->path_len, &r->has_path, 1, raw, (int32_t)us->len);
  }
  ts_str_drop(us);
  TsHeaders *hs = ts_msg_headers(req);
  msg_take_headers(r, hs);
  ts_headers_drop(hs);
  if (!http_body_bytes(req, &r->bytes, &r->bytes_len)) {
    msg_free(r);
    tsi_throw_named("TypeError", "the request's body cannot be read: it was already used");
  }
  http_entered = 1;
  tsi_wasi3_task_begin();
  return http_handle(TSI_WASI_H_REQUEST, r);
}

// The runtime's `Response` a `response` resource holds: its status, its
// headers and whatever of its body the guest wrote.
static TsMessage *response_from(HttpMsg *r) {
  const char *b = NULL;
  int64_t n = 0;
  if (r->contents) {
    b = tsi_wasi3_body_bytes(r->contents, &n);
  } else if (r->bytes) {
    b = r->bytes;
    n = r->bytes_len;
  }
  TsArray *a = ts_array_new(1, n, NULL);
  if (n) memcpy(a->data, b, (size_t)n);
  TsMessage *out = ts_response_new_bytes(a);
  ts_array_drop(a);
  tsi_msg_set_wire_status(out, (int32_t)r->status);
  TsHeaders *hs = ts_msg_headers(out);
  for (int i = 0; i < r->headers->n; i++) {
    const Field *f = &r->headers->rows[i];
    TsString *name = http_str(f->name, f->nlen);
    TsString *value = http_str(f->value, f->vlen);
    ts_headers_append(hs, name, value);
    ts_str_drop(name);
    ts_str_drop(value);
  }
  ts_headers_drop(hs);
  return out;
}

void *ts_wasi3_http_end(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t sync, int32_t result) {
  (void)realloc_fn;
  http_entered = 0;
  int32_t disc, payload;
  int64_t first, second;
  if (tsi_wasi3_task_take(&first, &second)) {
    disc = (int32_t)first;
    payload = (int32_t)second;
  } else if (sync) {
    const char *p = tsi_wasi_area(m, result, HTTP_RESULT);
    disc = p[0];
    payload = (int32_t)tsi_wasi_get_u32(p + 8);
  } else {
    ts_wasm_trap("an async `handle` that finished without `task.return`");
  }
  TsPromise *pr = ts_promise_new_of(&ts_elem_msg);
  if (disc != 0) {
    char msg[128];
    const char *name = payload >= 0 && payload <= HTTP_E_INTERNAL ? HTTP_ERROR_NAMES[payload] : "unknown";
    snprintf(msg, sizeof msg, "the component answered `error-code::%s`", name);
    tsi_promise_settle_error(pr, msg);
    return pr;
  }
  HttpMsg *r = res_of(payload);
  tsi_wasi_handle_free(payload);
  TsMessage *out = response_from(r);
  msg_free(r);
  tsi_promise_settle_ptr(pr, out);
  return pr;
}

// A request the guest built, sent through `fetch` and answered as a
// response resource. The `fetch` itself is `wasi3_send.c`'s, handed in, so
// that this unit names nothing of the record layer.
static void send_now(TsWasmMemory *m, TsWasiRealloc realloc_fn, HttpMsg *r, int32_t ret, TsWasiHttpFetch fetch) {
  if (!r->has_scheme || !r->has_authority || r->scheme == SCHEME_OTHER) {
    http_result_err(m, realloc_fn, ret, HTTP_E_URI_INVALID, NULL);
    msg_free(r);
    return;
  }
  const char *scheme = r->scheme == 1 ? "https" : "http";
  const char *path = r->has_path ? r->path : "/";
  int32_t plen = r->has_path ? r->path_len : 1;
  char *url = malloc(strlen(scheme) + 3 + (size_t)r->authority_len + (size_t)plen + 1);
  if (!url) trap("out of memory in a WASI component");
  int ulen = sprintf(url, "%s://%.*s%.*s", scheme, (int)r->authority_len, r->authority, (int)plen, path);
  const char *mname = r->method == METHOD_OTHER ? r->method_other : METHOD_NAMES[r->method];
  int32_t mlen = r->method == METHOD_OTHER ? r->method_other_len : (int32_t)strlen(mname);
  TsHeaders *hs = ts_headers_new();
  for (int i = 0; i < r->headers->n; i++) {
    const Field *f = &r->headers->rows[i];
    TsString *name = http_str(f->name, f->nlen);
    TsString *value = http_str(f->value, f->vlen);
    ts_headers_append(hs, name, value);
    ts_str_drop(name);
    ts_str_drop(value);
  }
  TsArray *body = NULL;
  if (r->contents) {
    int64_t n = 0;
    const char *b = tsi_wasi3_body_bytes(r->contents, &n);
    if (n) {
      body = ts_array_new(1, n, NULL);
      memcpy(body->data, b, (size_t)n);
    }
  }
  TsString *url_s = http_str(url, ulen);
  TsString *method_s = http_str(mname, mlen);
  free(url);
  msg_free(r);
  TsMessage *res = fetch(url_s, method_s, hs, body);
  ts_str_drop(url_s);
  ts_str_drop(method_s);
  ts_headers_drop(hs);
  if (body) ts_array_drop(body);
  if (!res) {
    http_result_err(m, realloc_fn, ret, HTTP_E_INTERNAL, "the request could not be sent");
    return;
  }
  HttpMsg *out = msg_new(1);
  out->host_made = 1;
  out->status = tsi_msg_status(res);
  int32_t nh = tsi_msg_header_count(res);
  for (int32_t i = 0; i < nh; i++) {
    const char *name, *value;
    size_t nl, vl;
    tsi_msg_header_at(res, i, &name, &nl, &value, &vl);
    fields_push(out->headers, name, (int32_t)nl, value, (int32_t)vl);
  }
  out->headers->immutable = 1;
  if (!http_body_bytes(res, &out->bytes, &out->bytes_len)) {
    out->bytes = http_dup("", 0);
    out->bytes_len = 0;
  }
  ts_msg_drop(res);
  http_result_ok(m, ret, http_handle(TSI_WASI_H_RESPONSE, out));
}

typedef struct {
  HttpMsg *req;
  TsWasiHttpFetch fetch;
} SendLater;

static int send_ready(void *ctx) {
  return http_body_over(((SendLater *)ctx)->req);
}

static void send_done(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t ret, void *ctx) {
  SendLater *l = ctx;
  send_now(m, realloc_fn, l->req, ret, l->fetch);
  free(l);
}

int32_t tsi_wasi3_http_send(TsWasmMemory *m, TsWasiRealloc realloc_fn, int32_t req, int32_t ret, TsWasiHttpFetch fetch) {
  HttpMsg *r = req_of(req);
  tsi_wasi_handle_free(req);
  if (!http_body_over(r)) {
    SendLater *l = http_alloc(sizeof *l);
    l->req = r;
    l->fetch = fetch;
    return tsi_wasi3_pending(m, realloc_fn, ret, send_ready, send_done, l);
  }
  send_now(m, realloc_fn, r, ret, fetch);
  return 2;
}

// The whole of what `wasi3_send.c` needs: the settled outcome of a
// `fetch` the runtime made.
TsMessage *tsi_wasi3_http_settle(TsPromise *p) {
  http_wait(p);
  if (tsi_promise_state(p) != 1) {
    tsi_promise_handled(p);
    ts_promise_drop(p);
    return NULL;
  }
  uint64_t bits = ts_promise_take_value(p);
  TsMessage *res;
  memcpy(&res, &bits, sizeof res);
  ts_promise_drop(p);
  return res;
}
