// `URL` and `URLSearchParams`.
//
// Everything that parses is `ada`, reached through its C header. What this
// file is, is the two counted objects, the copies out of ada's storage that a
// program can keep, and the one link between them that the standard makes
// observable.
//
// **Every string ada hands back points into the URL it came from and is
// invalidated by the next mutation.** So a getter copies. That is not a cost
// worth avoiding: a borrowed component would be a use-after-free the first
// time a program read `u.pathname`, set `u.host`, and then printed what it
// read.
#include "url.h"

#include "collections.h"
#include "except.h"
#include "fs.h"
#include "rt.h"
#include "text.h"

// `pathToFileURL` makes its path absolute first, which is `node:path`'s job
// and not this file's.
TsString *ts_path_resolve1(TsString *a);

#include "ada_c.h"
#if TS_BROWSER
#include "browser/host.h"
#endif

TsString *ts_platform(void);

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

struct TsUrl {
  int32_t rc;
  int32_t kind;
  ada_url u;
  // Borrowed. The params holds a reference to this URL and clears this on its
  // way out, so two reads of `searchParams` are one object and the pointer
  // cannot outlive what it points at.
  TsParams *params;
};

struct TsParams {
  int32_t rc;
  int32_t kind;
  ada_url_search_params p;
  // A reference, or NULL for a free-standing `new URLSearchParams`. Mutating
  // the params rewrites the URL's query, which is why this direction is the
  // counted one.
  TsUrl *url;
};

// A copy of what ada handed back. The bytes are ASCII for every URL component,
// because that is what the serialisation is; a search parameter is
// percent-decoded and can be anything, so it goes past the validator the same
// way a request body does.
static TsString *str_of(const char *p, size_t n) {
  if (!p || n == 0) return ts_str_new_lit("");
  if (tsi_utf8_measure(p, n) >= 0) {
    char *b = tsi_bump_k(n + 1, TS_K_STR_DATA);
    memcpy(b, p, n);
    b[n] = '\0';
    return tsi_str_alloc(b, (int64_t)n);
  }
  size_t fixed_n = 0;
  int64_t u16 = 0;
  char *fixed = tsi_utf8_repair(p, n, &fixed_n, &u16);
  if (!fixed) return ts_str_new_lit("");
  return tsi_str_own(fixed, (int64_t)fixed_n, u16);
}

static TsString *str_of_ada(ada_string s) { return str_of(s.data, s.length); }

static TsString *str_of_owned(ada_owned_string s) {
  TsString *out = str_of(s.data, s.length);
  ada_free_owned_string(s);
  return out;
}

// ------------------------------------------------------------------ the URL

void ts_url_dup(void *v) {
  TsUrl *u = v;
  if (!u || u->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (u->rc < 0) rc_fail("dup of a URL whose count is already negative", u);
  if (u->kind != TS_OBJ_URL)
    rc_fail("dup of a URL with a corrupt kind, probably already freed", u);
#endif
  u->rc++;
}

void ts_url_drop(void *v) {
  TsUrl *u = v;
  if (!u || u->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (u->rc < 0) rc_fail("drop of a URL whose count is already negative", u);
  if (u->kind != TS_OBJ_URL)
    rc_fail("drop of a URL with a corrupt kind, probably already freed", u);
#endif
  if (--u->rc > 0) return;
  // A live params holds a reference to this, so reaching here means there is
  // none: the borrowed pointer cannot be stale.
  if (u->u) ada_free(u->u);
  ts_free(u, (int64_t)sizeof(TsUrl));
}

TS_ELEM_OPS(ts_elem_url, void, ts_url_dup, ts_url_drop);

static TsUrl *url_wrap(ada_url raw) {
  TsUrl *u = ts_alloc((int64_t)sizeof(TsUrl));
  memset(u, 0, sizeof *u);
  u->rc = 1;
  u->kind = TS_OBJ_URL;
  u->u = raw;
  return u;
}

static ada_url url_parse(TsString *input, TsString *base) {
  const char *in = input ? tsi_cstr(input) : "";
  size_t in_n = input ? (size_t)input->len : 0;
  if (!base) return ada_parse(in, in_n);
  return ada_parse_with_base(in, in_n, tsi_cstr(base), (size_t)base->len);
}

// `new URL(input, base)`. The message is node's, which is node's because it is
// ada's: a URL that will not parse is a `TypeError` reading `Invalid URL`.
TsUrl *ts_url_new(TsString *input, TsString *base) {
  ada_url raw = url_parse(input, base);
  if (!ada_is_valid(raw)) {
    ada_free(raw);
    tsi_throw_message("Invalid URL");
  }
  return url_wrap(raw);
}

// ------------------------------------------- `fileURLToPath` and its inverse
//
// Node's own two, and they are string work rather than parsing: what makes
// them worth having is that `fileURLToPath(import.meta.url)` is how every ESM
// program finds a file beside itself.
//
// The rules are node's and were read off it rather than assumed. A scheme
// other than `file:` is refused, and so is a host that is neither empty nor
// `localhost`, because on this platform a path has no host to put it on. An
// encoded `/` is refused too: decoding it would make one path component into
// two and answer a file the URL did not name.

static int url_hexval(unsigned char c) {
  if (c >= '0' && c <= '9') return c - '0';
  if (c >= 'A' && c <= 'F') return c - 'A' + 10;
  if (c >= 'a' && c <= 'f') return c - 'a' + 10;
  return -1;
}

// Whether the parser would serialise these bytes as exactly these bytes: an
// `http:` or `https:` URL with a lowercase name for a host, no port and no
// credentials, a path with no dot segment, and nothing in the path, query or
// fragment that one of the six percent-encoding sets would escape. It answers
// no for anything it is unsure of, a host whose last label could be read as
// an IPv4 number or one IDNA would check included, and only ever costs the
// parser's work in that case. A `Request` made from a URL a program wrote out
// asks this, and node parses it every time.
// The characters a path, query or fragment holds that no percent-encoding
// set escapes: letters, digits and `-._~!$&()*+,;=:@/`.
static const uint64_t url_plain[4] = {0x2fffff5200000000u, 0x47fffffe87ffffffu, 0x0000000000000000u, 0x0000000000000000u};

static int url_canonical(const unsigned char *d, size_t n) {
  size_t i;
  if (n > 7 && memcmp(d, "http://", 7) == 0) i = 7;
  else if (n > 8 && memcmp(d, "https://", 8) == 0) i = 8;
  else return 0;
  size_t label = i;
  int letter = 0;
  for (; i < n && d[i] != '/'; i++) {
    const unsigned char c = d[i];
    if (c == '.') {
      if (i == label) return 0;
      label = i + 1;
      letter = 0;
      continue;
    }
    if (i == label && n - i >= 4 && memcmp(d + i, "xn--", 4) == 0) return 0;
    if (c >= 'a' && c <= 'z') letter = 1;
    else if (!((c >= '0' && c <= '9') || c == '-')) return 0;
  }
  if (i == n || i == label || !letter) return 0;
  if (i - label >= 2 && d[label] == '0' && d[label + 1] == 'x') return 0;
  int part = 0;
  for (; i < n; i++) {
    const unsigned char c = d[i];
    if ((url_plain[c >> 6] >> (c & 63)) & 1) {
      if (c != '.' || part != 0 || d[i - 1] != '/') continue;
      size_t e = i + 1;
      if (e < n && d[e] == '.') e++;
      if (e == n || d[e] == '/' || d[e] == '?' || d[e] == '#') return 0;
      continue;
    }
    if (c == '%') {
      if (i + 2 >= n || url_hexval(d[i + 1]) < 0 || url_hexval(d[i + 2]) < 0) return 0;
      if (d[i + 1] == '2' && (d[i + 2] == 'e' || d[i + 2] == 'E')) return 0;
      i += 2;
    } else if (c == '?') {
      if (part == 0) part = 1;
    } else if (c == '#' && part < 2) {
      part = 2;
    } else {
      return 0;
    }
  }
  return 1;
}

TsString *tsi_url_href_of(TsString *input, int *credentials) {
  const char *in = input ? tsi_cstr(input) : "";
  const size_t in_n = input ? (size_t)input->len : 0;
  *credentials = 0;
  if (input && url_canonical((const unsigned char *)in, in_n)) {
    ts_str_dup(input);
    return input;
  }
  ada_url raw = ada_parse(in, in_n);
#if TS_BROWSER
  // In a page a relative URL is one beside the document, which is the base
  // the standard gives a `Request` there. Node has no document and refuses.
  if (!ada_is_valid(raw)) {
    char base[2048];
    int32_t n = tsi_web_base_url(base, (int32_t)sizeof base);
    ada_free(raw);
    raw = ada_parse_with_base(in, in_n, base, (size_t)n);
  }
#endif
  if (!ada_is_valid(raw)) {
    ada_free(raw);
    return NULL;
  }
  *credentials = ada_get_username(raw).length > 0 || ada_get_password(raw).length > 0;
  TsString *href = str_of_ada(ada_get_href(raw));
  ada_free(raw);
  return href;
}

TsString *ts_file_url_to_path(TsString *input) {
  ada_url raw = url_parse(input, NULL);
  if (!ada_is_valid(raw)) {
    ada_free(raw);
    tsi_throw_message("Invalid URL");
  }
  ada_string proto = ada_get_protocol(raw);
  if (proto.length != 5 || memcmp(proto.data, "file:", 5) != 0) {
    ada_free(raw);
    tsi_throw_coded("TypeError", "ERR_INVALID_URL_SCHEME", "The URL must be of scheme file");
  }
  ada_string host = ada_get_hostname(raw);
  if (host.length != 0
      && !(host.length == 9 && memcmp(host.data, "localhost", 9) == 0)) {
    ada_free(raw);
    // node names the platform it runs on, which is `process.platform`, and
    // so does this: a WebAssembly build is `wasi` there and here alike.
    char msg[96];
    snprintf(msg, sizeof msg, "File URL host must be \"localhost\" or empty on %s", tsi_cstr(ts_platform()));
    tsi_throw_coded("TypeError", "ERR_INVALID_FILE_URL_HOST", msg);
  }
  ada_string path = ada_get_pathname(raw);
  // Counted first, so the answer is allocated at exactly its size and the
  // refusal happens before anything is built.
  size_t need = 0;
  for (size_t i = 0; i < path.length;) {
    if (path.data[i] == '%' && i + 2 < path.length) {
      int hi = url_hexval((unsigned char)path.data[i + 1]);
      int lo = url_hexval((unsigned char)path.data[i + 2]);
      if (hi >= 0 && lo >= 0) {
        int b = hi << 4 | lo;
        if (b == '/') {
          ada_free(raw);
          tsi_throw_coded(
              "TypeError", "ERR_INVALID_FILE_URL_PATH",
              "File URL path must not include encoded / characters");
        }
        need++;
        i += 3;
        continue;
      }
    }
    need++;
    i++;
  }
  char *out = tsi_bump_k(need + 1, TS_K_STR_DATA);
  size_t at = 0;
  for (size_t i = 0; i < path.length;) {
    if (path.data[i] == '%' && i + 2 < path.length) {
      int hi = url_hexval((unsigned char)path.data[i + 1]);
      int lo = url_hexval((unsigned char)path.data[i + 2]);
      if (hi >= 0 && lo >= 0) {
        out[at++] = (char)(hi << 4 | lo);
        i += 3;
        continue;
      }
    }
    out[at++] = path.data[i++];
  }
  out[at] = '\0';
  ada_free(raw);
  // The bytes came out of a URL's percent-encoding, which carries UTF-8, so a
  // decoded path may be any of it and the length has to be measured.
  return tsi_str_alloc(out, (int64_t)at);
}

// The inverse. The path is made absolute first, which is what node does, and
// the six characters a pathname would otherwise read as structure are escaped
// before the parser sees them; everything else the parser escapes itself,
// which is what keeps one set of rules rather than two.
TsUrl *ts_path_to_file_url(TsString *path) {
  TsString *abs = ts_path_resolve1(path);
  const char *d = tsi_bytes(abs);
  size_t n = (size_t)abs->len;
  static const char HEX[] = "0123456789ABCDEF";
  size_t need = 7;  // "file://"
  for (size_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    int escape = c == '%' || c == '#' || c == '?' || c == '\n' || c == '\r'
                 || c == '\t' || c == '\\';
    need += escape ? 3u : 1u;
  }
  char *buf = malloc(need + 1);
  if (!buf) trap("out of memory building a file URL");
  memcpy(buf, "file://", 7);
  size_t at = 7;
  for (size_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)d[i];
    int escape = c == '%' || c == '#' || c == '?' || c == '\n' || c == '\r'
                 || c == '\t' || c == '\\';
    if (!escape) {
      buf[at++] = (char)c;
      continue;
    }
    buf[at++] = '%';
    buf[at++] = HEX[c >> 4];
    buf[at++] = HEX[c & 15];
  }
  buf[at] = '\0';
  ts_str_drop(abs);
  ada_url raw = ada_parse(buf, at);
  free(buf);
  if (!ada_is_valid(raw)) {
    ada_free(raw);
    tsi_throw_message("Invalid URL");
  }
  return url_wrap(raw);
}

int32_t ts_url_can_parse(TsString *input, TsString *base) {
  const char *in = input ? tsi_cstr(input) : "";
  size_t in_n = input ? (size_t)input->len : 0;
  if (!base) return ada_can_parse(in, in_n) ? 1 : 0;
  return ada_can_parse_with_base(in, in_n, tsi_cstr(base), (size_t)base->len) ? 1 : 0;
}

// `URL.parse`, which answers `null` rather than throwing. The null is the
// program's own singleton, because a null pointer already means `undefined`
// and the two are distinguishable in the source.
void *ts_url_parse(TsString *input, TsString *base) {
  ada_url raw = url_parse(input, base);
  if (!ada_is_valid(raw)) {
    ada_free(raw);
    return tsi_null;
  }
  return url_wrap(raw);
}

#define URL_GETTER(name, call)                    \
  TsString *ts_url_##name(TsUrl *u) {             \
    if (!u) return ts_str_new_lit("");            \
    return str_of_ada(call(u->u));                \
  }

URL_GETTER(href, ada_get_href)
URL_GETTER(protocol, ada_get_protocol)
URL_GETTER(username, ada_get_username)
URL_GETTER(password, ada_get_password)
URL_GETTER(host, ada_get_host)
URL_GETTER(hostname, ada_get_hostname)
URL_GETTER(port, ada_get_port)
URL_GETTER(pathname, ada_get_pathname)
URL_GETTER(search, ada_get_search)
URL_GETTER(hash, ada_get_hash)

// The one that allocates rather than pointing into the URL, because an origin
// is assembled rather than stored. A scheme with no origin serialises as the
// string "null", which is the standard's opaque origin and is a string like
// any other.
TsString *ts_url_origin(TsUrl *u) {
  if (!u) return ts_str_new_lit("");
  return str_of_owned(ada_get_origin(u->u));
}

// A params taken off this URL is stale the moment the query changes, so the
// setters that can change it reset what it holds. `href`, `search` and
// `protocol` are the three: the first two obviously, and a protocol change can
// re-serialise the query with a different special-scheme rule.
static void url_resync(TsUrl *u) {
  if (!u->params) return;
  ada_string s = ada_get_search(u->u);
  const char *at = s.data;
  size_t n = s.length;
  if (n && at[0] == '?') {
    at++;
    n--;
  }
  ada_search_params_reset(u->params->p, at, n);
}

#define URL_SETTER(name, call)                              \
  void ts_url_set_##name(TsUrl *u, TsString *v) {           \
    if (!u) return;                                         \
    call(u->u, v ? tsi_cstr(v) : "", v ? (size_t)v->len : 0); \
    url_resync(u);                                          \
  }

// Every one of these ignores a value the standard says cannot be set, which is
// what both engines do: `u.protocol = "nope"` leaves the URL as it was rather
// than throwing.
URL_SETTER(href, (void)ada_set_href)
URL_SETTER(protocol, (void)ada_set_protocol)
URL_SETTER(username, (void)ada_set_username)
URL_SETTER(password, (void)ada_set_password)
URL_SETTER(host, (void)ada_set_host)
URL_SETTER(hostname, (void)ada_set_hostname)
URL_SETTER(port, (void)ada_set_port)
URL_SETTER(pathname, (void)ada_set_pathname)
URL_SETTER(search, ada_set_search)
URL_SETTER(hash, ada_set_hash)

// ------------------------------------------------------- the search params

void ts_params_dup(void *v) {
  TsParams *p = v;
  if (!p || p->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (p->rc < 0) rc_fail("dup of a search params whose count is already negative", p);
  if (p->kind != TS_OBJ_PARAMS)
    rc_fail("dup of a search params with a corrupt kind, probably already freed", p);
#endif
  p->rc++;
}

void ts_params_drop(void *v) {
  TsParams *p = v;
  if (!p || p->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (p->rc < 0) rc_fail("drop of a search params whose count is already negative", p);
  if (p->kind != TS_OBJ_PARAMS)
    rc_fail("drop of a search params with a corrupt kind, probably already freed", p);
#endif
  if (--p->rc > 0) return;
  if (p->p) ada_free_search_params(p->p);
  if (p->url) {
    // The URL's pointer back here is borrowed, so it is cleared before the
    // reference that kept the URL alive is given up.
    p->url->params = NULL;
    ts_url_drop(p->url);
  }
  ts_free(p, (int64_t)sizeof(TsParams));
}

TS_ELEM_OPS(ts_elem_params, void, ts_params_dup, ts_params_drop);

static TsParams *params_wrap(ada_url_search_params raw, TsUrl *owner) {
  TsParams *p = ts_alloc((int64_t)sizeof(TsParams));
  memset(p, 0, sizeof *p);
  p->rc = 1;
  p->kind = TS_OBJ_PARAMS;
  p->p = raw;
  p->url = owner;
  return p;
}

// `new URLSearchParams(init)`, where the init is the query text with or
// without its leading `?`. The record and the array-of-pairs forms are the
// other two the standard has and neither is an argument the table can spell.
TsParams *ts_params_new(TsString *init) {
  const char *at = init ? tsi_cstr(init) : "";
  size_t n = init ? (size_t)init->len : 0;
  if (n && at[0] == '?') {
    at++;
    n--;
  }
  return params_wrap(ada_parse_search_params(at, n), NULL);
}

// `url.searchParams`, which is one object per URL for as long as anything
// holds it. The standard makes that observable: `u.searchParams ===
// u.searchParams` is true, and mutating what comes back rewrites the URL.
TsParams *ts_url_search_params(TsUrl *u) {
  if (!u) return ts_params_new(NULL);
  if (u->params) {
    ts_params_dup(u->params);
    return u->params;
  }
  ada_string s = ada_get_search(u->u);
  const char *at = s.data;
  size_t n = s.length;
  if (n && at[0] == '?') {
    at++;
    n--;
  }
  TsParams *p = params_wrap(ada_parse_search_params(at, n), u);
  ts_url_dup(u);
  u->params = p;
  return p;
}

// What a mutation owes the URL it came from. An empty serialisation clears the
// query rather than leaving a bare `?`, which is what both engines print.
static void params_writeback(TsParams *p) {
  if (!p->url) return;
  ada_owned_string s = ada_search_params_to_string(p->p);
  if (s.length == 0) ada_clear_search(p->url->u);
  else ada_set_search(p->url->u, s.data, s.length);
  ada_free_owned_string(s);
}

void ts_params_append(TsParams *p, TsString *k, TsString *v) {
  if (!p) return;
  ada_search_params_append(p->p, k ? tsi_cstr(k) : "", k ? (size_t)k->len : 0,
                           v ? tsi_cstr(v) : "", v ? (size_t)v->len : 0);
  params_writeback(p);
}

// `new URLSearchParams(record)`: each entry in the order the record keeps.
void ts_params_fill_record(TsParams *p, TsMap *record) {
  if (!p || !record) return;
  TsArray *order = tsi_record_order(record);
  int64_t n = order ? order->len : tsi_map_slots(record);
  for (int64_t i = 0; i < n; i++) {
    TsString *k = NULL;
    void *v = NULL;
    if (!tsi_map_at(record, tsi_record_position(order, i), &k, &v)) continue;
    ada_search_params_append(p->p, tsi_cstr(k), (size_t)k->len, v ? tsi_cstr(v) : "",
                             v ? (size_t)((TsString *)v)->len : 0);
  }
  if (order) ts_array_drop(order);
  params_writeback(p);
}

// `new URLSearchParams([["a", "1"], ...])`, each list a name and a value.
void ts_params_fill_lists(TsParams *p, TsArray *lists) {
  if (!p || !lists) return;
  for (int64_t i = 0; i < lists->len; i++) {
    TsArray *pair = ts_load_ptr(lists->data + i * TS_PTR);
    if (!pair || pair->len != 2) {
      ts_throw(tsi_coded_error("TypeError", "ERR_INVALID_TUPLE",
                               "Each query pair must be an iterable [name, value] tuple"),
               tsi_error_ops);
    }
    TsString *k = ts_load_ptr(pair->data);
    TsString *v = ts_load_ptr(pair->data + TS_PTR);
    ada_search_params_append(p->p, tsi_cstr(k), (size_t)k->len, tsi_cstr(v), (size_t)v->len);
  }
  params_writeback(p);
}

// `new URLSearchParams(other)`, a copy of its pairs.
void ts_params_fill_from(TsParams *p, TsParams *from) {
  if (!p || !from || p == from) return;
  TsArray *keys = ts_params_keys(from);
  TsArray *values = ts_params_values(from);
  for (int64_t i = 0; i < keys->len && i < values->len; i++) {
    TsString *k = ts_load_ptr(keys->data + i * TS_PTR);
    TsString *v = ts_load_ptr(values->data + i * TS_PTR);
    ada_search_params_append(p->p, tsi_cstr(k), (size_t)k->len, tsi_cstr(v), (size_t)v->len);
  }
  ts_array_drop(keys);
  ts_array_drop(values);
  params_writeback(p);
}

void ts_params_set(TsParams *p, TsString *k, TsString *v) {
  if (!p) return;
  ada_search_params_set(p->p, k ? tsi_cstr(k) : "", k ? (size_t)k->len : 0,
                        v ? tsi_cstr(v) : "", v ? (size_t)v->len : 0);
  params_writeback(p);
}

// The one-argument form removes every value under the name and the
// two-argument form removes only the pairs that match both, which is the
// revision of the standard node and bun both have.
void ts_params_delete(TsParams *p, TsString *k, TsString *v, int32_t given) {
  if (!p) return;
  if (given > 1) {
    ada_search_params_remove_value(p->p, k ? tsi_cstr(k) : "", k ? (size_t)k->len : 0,
                                   v ? tsi_cstr(v) : "", v ? (size_t)v->len : 0);
  } else {
    ada_search_params_remove(p->p, k ? tsi_cstr(k) : "", k ? (size_t)k->len : 0);
  }
  params_writeback(p);
}

void *ts_params_get(TsParams *p, TsString *k) {
  if (!p) return tsi_null;
  if (!ada_search_params_has(p->p, k ? tsi_cstr(k) : "", k ? (size_t)k->len : 0)) {
    return tsi_null;
  }
  return str_of_ada(
      ada_search_params_get(p->p, k ? tsi_cstr(k) : "", k ? (size_t)k->len : 0));
}

TsArray *ts_params_get_all(TsParams *p, TsString *k) {
  if (!p) return ts_array_new(TS_PTR, 0, &ts_elem_str);
  ada_strings all =
      ada_search_params_get_all(p->p, k ? tsi_cstr(k) : "", k ? (size_t)k->len : 0);
  size_t n = ada_strings_size(all);
  TsArray *out = ts_array_new(TS_PTR, (int64_t)n, &ts_elem_str);
  for (size_t i = 0; i < n; i++) {
    ts_store_ptr(out->data + i * (size_t)TS_PTR, str_of_ada(ada_strings_get(all, i)));
  }
  ada_free_strings(all);
  return out;
}

int32_t ts_params_has(TsParams *p, TsString *k, TsString *v, int32_t given) {
  if (!p) return 0;
  if (given > 1) {
    return ada_search_params_has_value(p->p, k ? tsi_cstr(k) : "", k ? (size_t)k->len : 0,
                                       v ? tsi_cstr(v) : "", v ? (size_t)v->len : 0)
               ? 1
               : 0;
  }
  return ada_search_params_has(p->p, k ? tsi_cstr(k) : "", k ? (size_t)k->len : 0) ? 1 : 0;
}

void ts_params_sort(TsParams *p) {
  if (!p) return;
  ada_search_params_sort(p->p);
  params_writeback(p);
}

double ts_params_size(TsParams *p) {
  return p ? (double)ada_search_params_size(p->p) : 0;
}

TsString *ts_params_to_string(TsParams *p) {
  if (!p) return ts_str_new_lit("");
  return str_of_owned(ada_search_params_to_string(p->p));
}

// The two halves, as dense snapshots. A tuple is a layout the compiler lays
// out and this knows nothing about, so `for (const [k, v] of params)` and
// `entries()` are the two arrays zipped where the layout is known, which is
// the same answer `map.entries()` already gets.
TsArray *ts_params_keys(TsParams *p) {
  if (!p) return ts_array_new(TS_PTR, 0, &ts_elem_str);
  ada_url_search_params_keys_iter it = ada_search_params_get_keys(p->p);
  size_t n = ada_search_params_size(p->p);
  TsArray *out = ts_array_new(TS_PTR, (int64_t)n, &ts_elem_str);
  for (size_t i = 0; i < n && ada_search_params_keys_iter_has_next(it); i++) {
    ts_store_ptr(out->data + i * (size_t)TS_PTR, str_of_ada(ada_search_params_keys_iter_next(it)));
  }
  ada_free_search_params_keys_iter(it);
  return out;
}

TsArray *ts_params_values(TsParams *p) {
  if (!p) return ts_array_new(TS_PTR, 0, &ts_elem_str);
  ada_url_search_params_values_iter it = ada_search_params_get_values(p->p);
  size_t n = ada_search_params_size(p->p);
  TsArray *out = ts_array_new(TS_PTR, (int64_t)n, &ts_elem_str);
  for (size_t i = 0; i < n && ada_search_params_values_iter_has_next(it); i++) {
    ts_store_ptr(out->data + i * (size_t)TS_PTR, str_of_ada(ada_search_params_values_iter_next(it)));
  }
  ada_free_search_params_values_iter(it);
  return out;
}

// `URLSearchParams { 'a' => '1' }`: each pair is a key and a value printed
// as values, the way a `Map`'s entries are, with no size in front.
void ts_ins_brace(TsString *name);
void ts_ins_begin(int32_t kind);
void ts_ins_str(TsString *s);
void ts_ins_arrow(void);
void ts_ins_end(void);
void tsi_ins_fresh(void);
int32_t ts_ins_limit(int32_t limit);
int32_t tsi_ins_restart_depth(void);

void ts_ins_params(TsParams *p) {
  int32_t limit = tsi_ins_restart_depth();
  TsString *brace = ts_str_new_lit("URLSearchParams ");
  ts_ins_brace(brace);
  ts_str_drop(brace);
  ts_ins_begin(0);
  tsi_ins_fresh();
  TsArray *keys = ts_params_keys(p);
  TsArray *values = ts_params_values(p);
  for (int64_t i = 0; i < keys->len && i < values->len; i++) {
    ts_ins_str(ts_load_ptr(keys->data + i * TS_PTR));
    ts_ins_arrow();
    ts_ins_str(ts_load_ptr(values->data + i * TS_PTR));
  }
  ts_array_drop(keys);
  ts_array_drop(values);
  ts_ins_end();
  ts_ins_limit(limit);
}

// ------------------------------------------------------- what a client asks

// The origin and the target, as slices into a URL the caller then holds.
//
// It is here rather than in the client because the parse is ada's and this
// file is where ada is reached from. What it saves the client is five string
// allocations a request: the getters above each copy, for the reason at the
// top of this file, and none of that is needed by a caller that reads the
// components once and writes them onto a wire before it lets the URL go.
int32_t tsi_url_parts(TsString *input, TsString *base, TsUrlParts *out,
                      TsUrl **keep) {
  *keep = NULL;
  memset(out, 0, sizeof *out);
  ada_url raw = url_parse(input, base);
  if (!ada_is_valid(raw)) {
    ada_free(raw);
    return 0;
  }
  TsUrl *u = url_wrap(raw);
  ada_string scheme = ada_get_protocol(raw);
  // The serialisation carries the colon and the connection does not.
  size_t slen = scheme.length;
  while (slen > 0 && scheme.data[slen - 1] == ':') slen--;
  int secure;
  if (slen == 5 && memcmp(scheme.data, "https", 5) == 0) {
    secure = 1;
  } else if (slen == 4 && memcmp(scheme.data, "http", 4) == 0) {
    secure = 0;
  } else {
    ts_url_drop(u);
    return -1;
  }
  ada_string host = ada_get_hostname(raw);
  ada_string port = ada_get_port(raw);
  ada_string path = ada_get_pathname(raw);
  ada_string query = ada_get_search(raw);
  out->scheme = scheme.data;
  out->scheme_len = slen;
  out->host = host.data;
  out->host_len = host.length;
  out->secure = secure;
  // A port the serialisation kept is one that is not the scheme's default,
  // which is the whole of what ada drops: `http://a:80/` answers an empty
  // port and connects to eighty either way.
  out->port = secure ? 443 : 80;
  if (port.length > 0) {
    int32_t v = 0;
    for (size_t i = 0; i < port.length; i++) v = v * 10 + (port.data[i] - '0');
    out->port = v;
  }
  // A URL with no path serialises as one, so this is never empty for the two
  // schemes above; the fallback is what a scheme with an opaque path would
  // need and those were refused already.
  out->path = path.length ? path.data : "/";
  out->path_len = path.length ? path.length : 1;
  out->query = query.data;
  out->query_len = query.length;
  *keep = u;
  return 1;
}

void tsi_url_parts_free(TsUrl *keep) { ts_url_drop(keep); }

TsString *tsi_url_parts_href(TsUrl *keep) { return ts_url_href(keep); }
