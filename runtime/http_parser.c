// node's `HTTPParser`, the binding `_http_common.js` builds every request and
// response on, over picohttpparser.
//
// `execute(bytes, onHeaders, onBody, onMessageComplete)` runs the bytes
// through as many messages as they hold and answers how many it consumed, or a
// negative number with `errorCode` and `errorReason` saying why, the way
// llhttp's `HPE_*` codes do. The three functions are handed over on each call
// rather than kept: the handle holds no function, so the socket that owns it
// and the closures that capture the socket are no cycle the collector has to
// find. A message's fields are read back through the getters while
// `onHeaders` runs, which answers what node's `kOnHeadersComplete` returns: 0,
// 1 for a body that is not there whatever the framing says (a response to
// `HEAD`), or 2 for that and an upgrade.
//
// A head that arrives in pieces is held until it is whole, because
// picohttpparser parses a whole one; a body never is, each piece going to
// `onBody` as it comes. A head over `maxHeaderSize` is node's
// `HPE_HEADER_OVERFLOW`.
#include "rt.h"
#include "buffer.h"
#include "collections.h"
#include "text.h"

#include "vendor/picohttpparser/picohttpparser.h"

#include <stdlib.h>
#include <string.h>

enum { HP_REQUEST = 1, HP_RESPONSE = 2 };

enum {
  P_HEAD,
  P_LENGTH,
  P_CHUNKED,
  P_TRAILERS,
  P_EOF,
  P_UPGRADED,
  P_FAILED,
};

typedef struct TsHttpParser {
  int32_t rc;
  int32_t kind;
  int32_t type;
  int32_t phase;
  double max_header;
  int32_t lenient;
  // The head so far, where it did not arrive in one read, and the trailer
  // section of a chunked body the same way.
  char *held;
  size_t held_len;
  size_t held_cap;
  struct phr_header *rows;
  size_t rows_cap;
  // The message whose head was parsed last, read back by the getters.
  int32_t major;
  int32_t minor;
  int32_t status;
  int32_t upgrade;
  int32_t keep_alive;
  int32_t header_flags;
  TsString *method;
  TsString *url;
  TsString *status_message;
  TsArray *headers;
  TsArray *trailers;
  uint64_t remaining;
  struct phr_chunked_decoder chunk;
  char *scratch;
  size_t scratch_cap;
  const char *error_code;
  const char *error_reason;
  double consumed;
  // Small per-connection ring cache for short ASCII header values/tokens
  // reused across keep-alive requests (e.g. `Host`, `User-Agent`). Kept
  // across `ts_http_parser_initialize`, released in `ts_http_parser_drop`.
  TsString *val_cache[8];
  uint8_t val_cache_len;
  uint8_t val_cache_next;
} TsHttpParser;

static void hp_str_drop(TsString **s) {
  if (*s) ts_str_drop(*s);
  *s = NULL;
}

static void hp_arr_drop(TsArray **a) {
  if (*a) ts_array_drop(*a);
  *a = NULL;
}

static void hp_message_clear(TsHttpParser *p) {
  hp_str_drop(&p->method);
  hp_str_drop(&p->url);
  hp_str_drop(&p->status_message);
  hp_arr_drop(&p->headers);
  hp_arr_drop(&p->trailers);
}

void ts_http_parser_dup(void *v) {
  TsHttpParser *p = v;
  if (p && p->rc != TS_RC_PERSISTENT) p->rc++;
}

void ts_http_parser_drop(void *v) {
  TsHttpParser *p = v;
  if (!p || p->rc == TS_RC_PERSISTENT) return;
  if (--p->rc > 0) return;
  hp_message_clear(p);
  for (uint8_t i = 0; i < p->val_cache_len; i++) {
    hp_str_drop(&p->val_cache[i]);
  }
  p->val_cache_len = 0;
  p->val_cache_next = 0;
  free(p->held);
  free(p->rows);
  free(p->scratch);
  ts_free(p, (int64_t)sizeof(TsHttpParser));
}

TS_ELEM_OPS(ts_elem_http_parser, void, ts_http_parser_dup, ts_http_parser_drop);

// `parser.initialize(type, resource, maxHeaderSize, lenient)`, which is also
// how a parser node keeps in its free list starts over.
void ts_http_parser_initialize(TsHttpParser *p, double type, double max_header, double lenient) {
  hp_message_clear(p);
  p->type = type == HP_RESPONSE ? HP_RESPONSE : HP_REQUEST;
  p->phase = P_HEAD;
  p->max_header = max_header > 0 ? max_header : 16384;
  p->lenient = (int32_t)lenient;
  p->held_len = 0;
  p->remaining = 0;
  memset(&p->chunk, 0, sizeof p->chunk);
  p->error_code = NULL;
  p->error_reason = NULL;
  p->upgrade = 0;
  p->keep_alive = 0;
  p->consumed = 0;
}

TsHttpParser *ts_http_parser_new(double type, double max_header, double lenient) {
  TsHttpParser *p = ts_alloc((int64_t)sizeof(TsHttpParser));
  memset(p, 0, sizeof *p);
  p->rc = 1;
  p->kind = TS_OBJ_HTTP_PARSER;
  ts_http_parser_initialize(p, type, max_header, lenient);
  return p;
}

static int hp_fail(TsHttpParser *p, const char *code, const char *reason) {
  p->phase = P_FAILED;
  p->error_code = code;
  p->error_reason = reason;
  return -1;
}

// Header bytes are read as latin1, as node reads them: a byte at or above 0x80
// is the code point it is, which in UTF-8 is two bytes.

static void hp_push(TsArray *a, TsString *s) { ts_store_ptr(ts_array_push_slot(a), s); }

static int hp_ieq(const char *a, size_t an, const char *b) {
  size_t bn = strlen(b);
  if (an != bn) return 0;
  for (size_t i = 0; i < an; i++) {
    char x = a[i];
    if (x >= 'A' && x <= 'Z') x = (char)(x - 'A' + 'a');
    if (x != b[i]) return 0;
  }
  return 1;
}

// Whether a comma-separated header value carries the token, as `Connection:
// keep-alive, Upgrade` carries `upgrade`.
static int hp_has_token(const char *v, size_t n, const char *token) {
  size_t i = 0;
  while (i < n) {
    while (i < n && (v[i] == ' ' || v[i] == '\t' || v[i] == ',')) i++;
    size_t start = i;
    while (i < n && v[i] != ',') i++;
    size_t end = i;
    while (end > start && (v[end - 1] == ' ' || v[end - 1] == '\t')) end--;
    if (hp_ieq(v + start, end - start, token)) return 1;
  }
  return 0;
}

// The last coding of `Transfer-Encoding`, which is what says a body is chunked.
static int hp_last_chunked(const char *v, size_t n) {
  size_t end = n;
  while (end > 0 && (v[end - 1] == ' ' || v[end - 1] == '\t')) end--;
  size_t start = end;
  while (start > 0 && v[start - 1] != ',') start--;
  while (start < end && (v[start] == ' ' || v[start] == '\t')) start++;
  return hp_ieq(v + start, end - start, "chunked");
}

static int hp_token_char(unsigned char c) {
  if (c >= '0' && c <= '9') return 1;
  if ((c | 0x20) >= 'a' && (c | 0x20) <= 'z') return 1;
  return strchr("!#$%&'*+-.^_`|~", c) != NULL && c != 0;
}

// What picohttpparser's one failure was, in llhttp's words, so a server's
// `clientError` carries the code node's does.
static int hp_classify(TsHttpParser *p, const char *b, size_t n) {
  size_t i = 0;
  while (i + 1 < n && b[i] == '\r' && b[i + 1] == '\n') i += 2;
  if (p->type == HP_REQUEST) {
    size_t m = i;
    while (m < n && hp_token_char((unsigned char)b[m])) m++;
    if (m == i || (m < n && b[m] != ' ')) return hp_fail(p, "HPE_INVALID_METHOD", "Invalid method encountered");
  } else if (n - i < 5 || memcmp(b + i, "HTTP/", 5) != 0) {
    return hp_fail(p, "HPE_INVALID_CONSTANT", "Expected HTTP/");
  }
  const char *eol = memchr(b + i, '\n', n - i);
  if (!eol) return hp_fail(p, "HPE_INVALID_CONSTANT", "Expected HTTP/");
  const char *line = memchr(b + i, ' ', (size_t)(eol - (b + i)));
  if (p->type == HP_REQUEST && line) {
    const char *version = memchr(line + 1, ' ', (size_t)(eol - line - 1));
    if (!version || eol - version < 9 || memcmp(version + 1, "HTTP/", 5) != 0)
      return hp_fail(p, "HPE_INVALID_CONSTANT", "Expected HTTP/");
  }
  return hp_fail(p, "HPE_INVALID_HEADER_TOKEN", "Invalid header value char");
}

static double hp_call_headers(void *closure) {
  ts_obj_dup(closure);
  const TsClosureRef *f = closure;
  double r = ((double (*)(void *, int64_t))f->code)(f->env, 0);
  ts_closure_drop(closure);
  return r;
}

static void hp_call_body(void *closure, const char *at, size_t n) {
  TsArray *b = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(b->data, at, n);
  ts_obj_dup(closure);
  const TsClosureRef *f = closure;
  ((void (*)(void *, void *, int64_t))f->code)(f->env, b, 1);
  ts_closure_drop(closure);
  ts_array_drop(b);
}

static void hp_call_done(void *closure) {
  ts_obj_dup(closure);
  const TsClosureRef *f = closure;
  ((void (*)(void *, int64_t))f->code)(f->env, 0);
  ts_closure_drop(closure);
}

static int hp_hold(TsHttpParser *p, const char *b, size_t n) {
  if (p->held_len + n > p->held_cap) {
    size_t cap = p->held_cap ? p->held_cap : 1024;
    while (cap < p->held_len + n) cap *= 2;
    char *grown = realloc(p->held, cap);
    if (!grown) return 0;
    p->held = grown;
    p->held_cap = cap;
  }
  memcpy(p->held + p->held_len, b, n);
  p->held_len += n;
  return 1;
}

static int hp_rows(TsHttpParser *p, size_t want) {
  if (p->rows_cap >= want) return 1;
  struct phr_header *grown = realloc(p->rows, want * sizeof *grown);
  if (!grown) return 0;
  p->rows = grown;
  p->rows_cap = want;
  return 1;
}

// Persistent literals for the most frequent HTTP tokens so the parser avoids
// per-request string allocation and release on every request head. Non-const
// so `str_hash_fill` can atomically cache the hash on first lookup, matching
// `empty_slice` and `tsi_ascii_strs`.
#define HP_LIT(name, lit)                                                       \
  static TsString name = {.rc = TS_RC_PERSISTENT,                               \
                          .kind = TS_STR_FLAT,                                  \
                          .len = (int64_t)(sizeof(lit) - 1),                    \
                          .data = lit,                                          \
                          .left = NULL,                                         \
                          .right = NULL,                                        \
                          .u16len = (int64_t)(sizeof(lit) - 1),                 \
                          .hash = 0,                                            \
                          .pad_ = 0}

HP_LIT(hp_lit_empty, "");
HP_LIT(hp_lit_slash, "/");
HP_LIT(hp_lit_get, "GET");
HP_LIT(hp_lit_put, "PUT");
HP_LIT(hp_lit_any, "*/*");
HP_LIT(hp_lit_host, "host");
HP_LIT(hp_lit_Host, "Host");
HP_LIT(hp_lit_post, "POST");
HP_LIT(hp_lit_head, "HEAD");
HP_LIT(hp_lit_close, "close");
HP_LIT(hp_lit_patch, "PATCH");
HP_LIT(hp_lit_accept, "accept");
HP_LIT(hp_lit_Accept, "Accept");
HP_LIT(hp_lit_delete, "DELETE");
HP_LIT(hp_lit_options, "OPTIONS");
HP_LIT(hp_lit_connection, "connection");
HP_LIT(hp_lit_Connection, "Connection");
HP_LIT(hp_lit_keep_alive, "keep-alive");
HP_LIT(hp_lit_user_agent, "user-agent");
HP_LIT(hp_lit_User_Agent, "User-Agent");
HP_LIT(hp_lit_content_type, "content-type");
HP_LIT(hp_lit_Content_Type, "Content-Type");
HP_LIT(hp_lit_content_length, "content-length");
HP_LIT(hp_lit_Content_Length, "Content-Length");
HP_LIT(hp_lit_accept_encoding, "accept-encoding");
HP_LIT(hp_lit_Accept_Encoding, "Accept-Encoding");

static TsString *hp_intern_token(TsHttpParser *p, const char *s, size_t n) {
  switch (n) {
    case 0:
      return &hp_lit_empty;
    case 1:
      if (s[0] == '/') return &hp_lit_slash;
      break;
    case 3:
      if (memcmp(s, "GET", 3) == 0) return &hp_lit_get;
      if (memcmp(s, "PUT", 3) == 0) return &hp_lit_put;
      if (memcmp(s, "*/*", 3) == 0) return &hp_lit_any;
      break;
    case 4:
      if (memcmp(s, "host", 4) == 0) return &hp_lit_host;
      if (memcmp(s, "Host", 4) == 0) return &hp_lit_Host;
      if (memcmp(s, "POST", 4) == 0) return &hp_lit_post;
      if (memcmp(s, "HEAD", 4) == 0) return &hp_lit_head;
      break;
    case 5:
      if (memcmp(s, "close", 5) == 0) return &hp_lit_close;
      if (memcmp(s, "PATCH", 5) == 0) return &hp_lit_patch;
      break;
    case 6:
      if (memcmp(s, "accept", 6) == 0) return &hp_lit_accept;
      if (memcmp(s, "Accept", 6) == 0) return &hp_lit_Accept;
      if (memcmp(s, "DELETE", 6) == 0) return &hp_lit_delete;
      break;
    case 7:
      if (memcmp(s, "OPTIONS", 7) == 0) return &hp_lit_options;
      break;
    case 10:
      if (memcmp(s, "connection", 10) == 0) return &hp_lit_connection;
      if (memcmp(s, "Connection", 10) == 0) return &hp_lit_Connection;
      if (memcmp(s, "keep-alive", 10) == 0) return &hp_lit_keep_alive;
      if (memcmp(s, "user-agent", 10) == 0) return &hp_lit_user_agent;
      if (memcmp(s, "User-Agent", 10) == 0) return &hp_lit_User_Agent;
      break;
    case 12:
      if (memcmp(s, "content-type", 12) == 0) return &hp_lit_content_type;
      if (memcmp(s, "Content-Type", 12) == 0) return &hp_lit_Content_Type;
      break;
    case 14:
      if (memcmp(s, "content-length", 14) == 0) return &hp_lit_content_length;
      if (memcmp(s, "Content-Length", 14) == 0) return &hp_lit_Content_Length;
      break;
    case 15:
      if (memcmp(s, "accept-encoding", 15) == 0) return &hp_lit_accept_encoding;
      if (memcmp(s, "Accept-Encoding", 15) == 0) return &hp_lit_Accept_Encoding;
      break;
    default:
      break;
  }
  if (p && n <= 64) {
    for (uint8_t i = 0; i < p->val_cache_len; i++) {
      TsString *c = p->val_cache[i];
      if ((size_t)c->len == n && tsi_bytes_eq(c->data, s, n)) {
        ts_str_dup(c);
        return c;
      }
    }
  }
  TsString *res = tsi_latin1_str((const uint8_t *)s, n);
  if (p && n <= 64 && res && res->data && res->u16len == res->len
      && tsi_rc_read(&res->rc) != TS_RC_PERSISTENT) {
    uint8_t slot = (uint8_t)(p->val_cache_next & 7u);
    p->val_cache_next = (uint8_t)(p->val_cache_next + 1u);
    if (slot < p->val_cache_len) {
      ts_str_drop(p->val_cache[slot]);
    } else {
      p->val_cache_len = (uint8_t)(slot + 1u);
    }
    ts_str_dup(res);
    p->val_cache[slot] = res;
  }
  return res;
}

// The head is whole: its fields, its framing, and what keeps the connection.
// Answers 0 for a body to read, 1 for a message already complete, 2 for an
// upgrade, or -1.
static int hp_head(TsHttpParser *p, void *on_headers, size_t rows) {
  int chunked = 0, has_length = 0, close = 0, keep = 0, upgrade_header = 0, connection_upgrade = 0;
  int header_flags = 0;
  uint64_t length = 0;
  p->headers = ts_array_new(TS_PTR, 0, &ts_elem_str);
  if (rows) tsi_array_reserve(p->headers, (int64_t)(rows * 2));
  for (size_t i = 0; i < rows; i++) {
    struct phr_header *h = &p->rows[i];
    if (!h->name) continue;
    hp_push(p->headers, hp_intern_token(p, h->name, h->name_len));
    hp_push(p->headers, hp_intern_token(p, h->value, h->value_len));
    switch (h->name_len) {
      case 4:
        if (hp_ieq(h->name, 4, "host")) header_flags |= 1;
        break;
      case 6:
        if (hp_ieq(h->name, 6, "expect")) header_flags |= 2;
        break;
      case 7:
        if (hp_ieq(h->name, 7, "upgrade")) upgrade_header = 1;
        break;
      case 10:
        if (hp_ieq(h->name, 10, "connection")) {
          close |= hp_has_token(h->value, h->value_len, "close");
          keep |= hp_has_token(h->value, h->value_len, "keep-alive");
          connection_upgrade |= hp_has_token(h->value, h->value_len, "upgrade");
        }
        break;
      case 14:
        if (hp_ieq(h->name, 14, "content-length")) {
          uint64_t v = 0;
          if (h->value_len == 0) return hp_fail(p, "HPE_INVALID_CONTENT_LENGTH", "Invalid character in Content-Length");
          for (size_t k = 0; k < h->value_len; k++) {
            char c = h->value[k];
            if (c < '0' || c > '9') return hp_fail(p, "HPE_INVALID_CONTENT_LENGTH", "Invalid character in Content-Length");
            v = v * 10 + (uint64_t)(c - '0');
          }
          if (has_length && v != length) return hp_fail(p, "HPE_UNEXPECTED_CONTENT_LENGTH", "Duplicate Content-Length");
          has_length = 1;
          length = v;
        }
        break;
      case 17:
        if (hp_ieq(h->name, 17, "transfer-encoding")) {
          chunked = hp_last_chunked(h->value, h->value_len);
          if (!chunked && p->type == HP_REQUEST && !(p->lenient & 1))
            return hp_fail(p, "HPE_INVALID_TRANSFER_ENCODING", "Request has invalid `Transfer-Encoding`");
        }
        break;
      default:
        break;
    }
  }
  p->header_flags = header_flags;
  if (chunked && has_length && !(p->lenient & 2))
    return hp_fail(p, "HPE_UNEXPECTED_CONTENT_LENGTH", "Content-Length can't be present with Transfer-Encoding");
  int connect = p->type == HP_REQUEST && p->method && p->method->len == 7
                && memcmp(tsi_bytes(p->method), "CONNECT", 7) == 0;
  int no_body = 0, until_eof = 0;
  if (p->type == HP_REQUEST) {
    p->upgrade = connect || (upgrade_header && connection_upgrade);
    no_body = !chunked && (!has_length || length == 0);
  } else {
    p->upgrade = p->status == 101 && upgrade_header;
    no_body = (p->status >= 100 && p->status < 200) || p->status == 204 || p->status == 304;
    if (!no_body && !chunked && !has_length) until_eof = 1;
    if (!no_body && !chunked && has_length && length == 0) no_body = 1;
  }
  if (p->major > 1 || (p->major == 1 && p->minor >= 1)) p->keep_alive = !close;
  else p->keep_alive = keep && !close;
  if (until_eof) p->keep_alive = 0;
  double asked = hp_call_headers(on_headers);
  if (p->phase == P_FAILED) return -1;
  if (asked == 2) {
    p->upgrade = 1;
    p->phase = P_UPGRADED;
    return 2;
  }
  p->upgrade = 0;
  if (asked == 1 || no_body) return 1;
  if (chunked) {
    memset(&p->chunk, 0, sizeof p->chunk);
    p->phase = P_CHUNKED;
  } else if (has_length) {
    p->remaining = length;
    p->phase = P_LENGTH;
  } else {
    p->phase = P_EOF;
  }
  return 0;
}

static int hp_parse_head(TsHttpParser *p, void *on_headers, const char *b, size_t n, size_t *used) {
  size_t want = p->rows_cap ? p->rows_cap : 64;
  for (;;) {
    if (!hp_rows(p, want)) return hp_fail(p, "HPE_HEADER_OVERFLOW", "Header overflow");
    size_t rows = p->rows_cap;
    int minor = -1, r;
    if (p->type == HP_REQUEST) {
      const char *m, *path;
      size_t m_len, path_len;
      r = phr_parse_request(b, n, &m, &m_len, &path, &path_len, &minor, p->rows, &rows, 0);
      if (r > 0) {
        hp_message_clear(p);
        p->method = hp_intern_token(p, m, m_len);
        p->url = hp_intern_token(p, path, path_len);
        p->status = 0;
        p->status_message = NULL;
      }
    } else {
      const char *msg;
      size_t msg_len;
      int status = 0;
      r = phr_parse_response(b, n, &minor, &status, &msg, &msg_len, p->rows, &rows, 0);
      if (r > 0) {
        hp_message_clear(p);
        p->status = status;
        p->status_message = tsi_latin1_str((const uint8_t *)msg, msg_len);
      }
    }
    if (r == -2) {
      if ((double)n > p->max_header) return hp_fail(p, "HPE_HEADER_OVERFLOW", "Header overflow");
      *used = 0;
      return -2;
    }
    if (r == -1) {
      if (rows == p->rows_cap && (double)(want * 4) <= p->max_header) {
        want *= 4;
        continue;
      }
      return hp_classify(p, b, n);
    }
    if ((double)r > p->max_header) return hp_fail(p, "HPE_HEADER_OVERFLOW", "Header overflow");
    p->major = 1;
    p->minor = minor;
    *used = (size_t)r;
    return hp_head(p, on_headers, rows);
  }
}

static void hp_complete(TsHttpParser *p, void *on_done) {
  p->phase = P_HEAD;
  hp_call_done(on_done);
}

// The trailer section of a chunked body, which may be nothing but its CRLF.
static int hp_trailers(TsHttpParser *p, const char *b, size_t n, size_t *used) {
  if (n >= 2 && b[0] == '\r' && b[1] == '\n') {
    *used = 2;
    return 1;
  }
  if (!hp_rows(p, p->rows_cap ? p->rows_cap : 64)) return hp_fail(p, "HPE_HEADER_OVERFLOW", "Header overflow");
  size_t rows = p->rows_cap;
  int r = phr_parse_headers(b, n, p->rows, &rows, 0);
  if (r == -2) {
    if ((double)n > p->max_header) return hp_fail(p, "HPE_HEADER_OVERFLOW", "Header overflow");
    *used = 0;
    return -2;
  }
  if (r == -1) return hp_fail(p, "HPE_INVALID_HEADER_TOKEN", "Invalid header value char");
  hp_arr_drop(&p->trailers);
  p->trailers = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (size_t i = 0; i < rows; i++) {
    if (!p->rows[i].name) continue;
    hp_push(p->trailers, tsi_latin1_str((const uint8_t *)p->rows[i].name, p->rows[i].name_len));
    hp_push(p->trailers, tsi_latin1_str((const uint8_t *)p->rows[i].value, p->rows[i].value_len));
  }
  *used = (size_t)r;
  return 1;
}

double ts_http_parser_execute(TsHttpParser *p, TsArray *bytes, void *on_headers, void *on_body, void *on_done) {
  if (p->phase == P_FAILED) return -1;
  if (p->phase == P_UPGRADED) return 0;
  ts_http_parser_dup(p);
  const char *in = bytes ? bytes->data : "";
  size_t n = bytes ? (size_t)bytes->len : 0;
  size_t off = 0;
  double out = 0;
  while (off < n && p->phase != P_FAILED && p->phase != P_UPGRADED) {
    const char *at = in + off;
    size_t avail = n - off;
    if (p->phase == P_HEAD || p->phase == P_TRAILERS) {
      // Parsed where it lies when nothing is held, and copied only where the
      // section did not arrive whole.
      const char *b = at;
      size_t bn = avail;
      size_t before = p->held_len;
      if (before) {
        if (!hp_hold(p, at, avail)) {
          hp_fail(p, "HPE_HEADER_OVERFLOW", "Header overflow");
          break;
        }
        b = p->held;
        bn = p->held_len;
      }
      size_t used = 0;
      int r = p->phase == P_HEAD ? hp_parse_head(p, on_headers, b, bn, &used) : hp_trailers(p, b, bn, &used);
      if (r == -1) break;
      if (r == -2) {
        if (!before && !hp_hold(p, at, avail)) {
          hp_fail(p, "HPE_HEADER_OVERFLOW", "Header overflow");
          break;
        }
        off = n;
        break;
      }
      off += used - before;
      p->held_len = 0;
      if (p->phase == P_TRAILERS || r == 1) {
        hp_complete(p, on_done);
        hp_arr_drop(&p->trailers);
      } else if (r == 2) {
        break;
      }
      continue;
    }
    if (p->phase == P_LENGTH) {
      size_t take = avail < p->remaining ? avail : (size_t)p->remaining;
      p->remaining -= take;
      off += take;
      hp_call_body(on_body, at, take);
      if (p->remaining == 0 && p->phase == P_LENGTH) hp_complete(p, on_done);
      continue;
    }
    if (p->phase == P_CHUNKED) {
      if (avail > p->scratch_cap) {
        char *grown = realloc(p->scratch, avail);
        if (!grown) {
          hp_fail(p, "HPE_INVALID_CHUNK_SIZE", "Out of memory");
          break;
        }
        p->scratch = grown;
        p->scratch_cap = avail;
      }
      memcpy(p->scratch, at, avail);
      size_t decoded = avail;
      ssize_t r = phr_decode_chunked(&p->chunk, p->scratch, &decoded);
      if (r == -1) {
        hp_fail(p, "HPE_INVALID_CHUNK_SIZE", "Invalid character in chunk size");
        break;
      }
      if (decoded) hp_call_body(on_body, p->scratch, decoded);
      if (p->phase != P_CHUNKED) break;
      if (r == -2) {
        off = n;
        break;
      }
      off += avail - (size_t)r;
      p->phase = P_TRAILERS;
      continue;
    }
    if (p->phase == P_EOF) {
      off = n;
      hp_call_body(on_body, at, avail);
      continue;
    }
  }
  if (p->phase == P_FAILED) out = -1;
  else out = (double)off;
  p->consumed = (double)off;
  ts_http_parser_drop(p);
  return out;
}

// The end of the stream, which completes a body read until it and is an error
// part-way through anything else.
double ts_http_parser_finish(TsHttpParser *p, void *on_done) {
  if (p->phase == P_FAILED) return -1;
  if (p->phase == P_EOF) {
    hp_complete(p, on_done);
    return 0;
  }
  if (p->phase == P_UPGRADED || (p->phase == P_HEAD && p->held_len == 0)) return 0;
  hp_fail(p, "HPE_INVALID_EOF_STATE", "Invalid EOF state");
  return -1;
}

double ts_http_parser_version_major(TsHttpParser *p) { return p->major; }
double ts_http_parser_version_minor(TsHttpParser *p) { return p->minor; }
double ts_http_parser_status_code(TsHttpParser *p) { return p->status; }
int32_t ts_http_parser_upgrade(TsHttpParser *p) { return p->upgrade; }
int32_t ts_http_parser_keep_alive(TsHttpParser *p) { return p->keep_alive; }
double ts_http_parser_header_flags(TsHttpParser *p) { return (double)p->header_flags; }
double ts_http_parser_consumed(TsHttpParser *p) { return p->consumed; }

static TsString *hp_str_or_empty(TsString *s) {
  if (!s) return &hp_lit_empty;
  ts_str_dup(s);
  return s;
}

TsString *ts_http_parser_method(TsHttpParser *p) { return hp_str_or_empty(p->method); }
TsString *ts_http_parser_url(TsHttpParser *p) { return hp_str_or_empty(p->url); }
TsString *ts_http_parser_status_message(TsHttpParser *p) { return hp_str_or_empty(p->status_message); }

static TsArray *hp_arr_or_empty(TsArray *a) {
  if (!a) return ts_array_new(TS_PTR, 0, &ts_elem_str);
  ts_array_dup(a);
  return a;
}

TsArray *ts_http_parser_headers(TsHttpParser *p) { return hp_arr_or_empty(p->headers); }
int32_t ts_http_parser_has_trailers(TsHttpParser *p) { return p->trailers && p->trailers->len > 0 ? 1 : 0; }
TsArray *ts_http_parser_trailers(TsHttpParser *p) { return hp_arr_or_empty(p->trailers); }

TsString *ts_http_parser_error_code(TsHttpParser *p) {
  return ts_str_new_lit(p->error_code ? p->error_code : "");
}

TsString *ts_http_parser_error_reason(TsHttpParser *p) {
  return ts_str_new_lit(p->error_reason ? p->error_reason : "");
}

// RFC 7230 token characters (all ASCII < 128).
static const uint8_t hp_token_table[256] = {
    ['!'] = 1, ['#'] = 1, ['$'] = 1, ['%'] = 1, ['&'] = 1, ['\''] = 1, ['*'] = 1, ['+'] = 1,
    ['-'] = 1, ['.'] = 1, ['0'] = 1, ['1'] = 1, ['2'] = 1, ['3'] = 1,  ['4'] = 1, ['5'] = 1,
    ['6'] = 1, ['7'] = 1, ['8'] = 1, ['9'] = 1, ['A'] = 1, ['B'] = 1,  ['C'] = 1, ['D'] = 1,
    ['E'] = 1, ['F'] = 1, ['G'] = 1, ['H'] = 1, ['I'] = 1, ['J'] = 1,  ['K'] = 1, ['L'] = 1,
    ['M'] = 1, ['N'] = 1, ['O'] = 1, ['P'] = 1, ['Q'] = 1, ['R'] = 1,  ['S'] = 1, ['T'] = 1,
    ['U'] = 1, ['V'] = 1, ['W'] = 1, ['X'] = 1, ['Y'] = 1, ['Z'] = 1,  ['^'] = 1, ['_'] = 1,
    ['`'] = 1, ['a'] = 1, ['b'] = 1, ['c'] = 1, ['d'] = 1, ['e'] = 1,  ['f'] = 1, ['g'] = 1,
    ['h'] = 1, ['i'] = 1, ['j'] = 1, ['k'] = 1, ['l'] = 1, ['m'] = 1,  ['n'] = 1, ['o'] = 1,
    ['p'] = 1, ['q'] = 1, ['r'] = 1, ['s'] = 1, ['t'] = 1, ['u'] = 1,  ['v'] = 1, ['w'] = 1,
    ['x'] = 1, ['y'] = 1, ['z'] = 1, ['|'] = 1, ['~'] = 1,
};

int32_t ts_http_is_token(TsString *s) {
  if (!s || s->len == 0) return 0;
  const uint8_t *p = (const uint8_t *)ts_str_flatten(s);
  const int64_t n = s->len;
  for (int64_t i = 0; i < n; i++) {
    if (!hp_token_table[p[i]]) return 0;
  }
  return 1;
}

int32_t ts_http_invalid_header_char(TsString *s, int32_t lenient) {
  if (!s || s->len == 0) return 0;
  const uint8_t *p = (const uint8_t *)tsi_bytes(s);
  const int64_t n = s->len;
  // SWAR fast-skip: every printable ASCII byte in [0x20, 0x7E] is valid in
  // both strict and lenient modes and never starts a multi-byte sequence.
  int64_t i = 0;
  for (; i + 8 <= n; i += 8) {
    uint64_t w;
    memcpy(&w, p + i, 8);
    uint64_t bad = (w & 0x8080808080808080ULL)
                 | ((w + 0x0101010101010101ULL) & 0x8080808080808080ULL)
                 | (~(w + 0x6060606060606060ULL) & 0x8080808080808080ULL);
    if (bad) break;
  }
  if (!lenient) {
    for (; i < n; i++) {
      uint8_t c = p[i];
      if (c >= 32 && c <= 126) continue;
      if (c == 9) continue;
      if (c == 0xC2 || c == 0xC3) {
        if (i + 1 < n && (p[i + 1] & 0xC0) == 0x80) {
          i++;
          continue;
        }
      }
      return 1;
    }
    return 0;
  }
  for (; i < n; i++) {
    uint8_t c = p[i];
    if (c < 0x80) {
      if (c == 0 || c == 10 || c == 13) return 1;
      continue;
    }
    if (c == 0xC2 || c == 0xC3) {
      if (i + 1 < n && (p[i + 1] & 0xC0) == 0x80) {
        i++;
        continue;
      }
    }
    return 1;
  }
  return 0;
}
