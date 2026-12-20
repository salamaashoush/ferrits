// `fetch` in a page, which is the page's own.
//
// Every other target fetches through `httpc.c`: a socket, a record layer, a
// parser and a redirect chain. A page has none of those and needs none of
// them, because it has `fetch` already, with the connection pool, the cache,
// HTTP/2 and the cookie jar of the browser it is running in. What is missing
// is only the two ends: a request built out of this runtime's objects, and a
// `Response` of this runtime's that the page fills in.
//
// So the request crosses in pieces, one import per part, and the response
// comes back through exports: a head, then chunks, then an end or a failure.
// The bytes travel through a buffer this file hands out, `ferrits_fetch_room`,
// because a page may not allocate in the module's memory. The `Response` is
// `message.c`'s, the same object a server hands a handler and the same
// `text()`, `json()` and `body` over it, so nothing here is a second one.
//
// A body arrives as it is read rather than whole: `response.body` is the
// page's stream pushed through `tsi_msg_body_push`, and a consumer that stops
// reading stops the page's reader through `fetch_pull`. `docs/design/wasm.md`
// under *The browser* is the design.

#include "http.h"

#include "async.h"
#include "browser/host.h"
#include "collections.h"
#include "except.h"
#include "rt.h"
#include "stream.h"
#include "text.h"

#include <stdlib.h>
#include <string.h>

// How much of a body may sit unread before the page's reader is told to
// stop, which is `httpc.c`'s own mark.
#define WEB_BODY_WATER (64 * 1024)

typedef struct WebFetch {
  int32_t rc;
  int32_t id;
  struct WebFetch *next;
  // The promise `fetch` answered, until the head arrives and settles it.
  TsPromise *out;
  TsMessage *res;
  TsStream *sink;
  TsSignal *signal;
  int32_t watching;
  // Whether the message holds this as its filler, which is one reference.
  int32_t filling;
  int32_t done;
  // What the page writes into, grown to the largest part it has handed over.
  char *room;
  int64_t room_cap;
} WebFetch;

static WebFetch *web_live;
static int32_t web_next_id = 1;

static WebFetch *web_of(int32_t id) {
  for (WebFetch *r = web_live; r; r = r->next) {
    if (r->id == id) return r;
  }
  return NULL;
}

static void web_dup(WebFetch *r) { r->rc++; }

static void web_forget(WebFetch *r) {
  WebFetch **at = &web_live;
  while (*at) {
    if (*at == r) {
      *at = r->next;
      return;
    }
    at = &(*at)->next;
  }
}

static void web_drop(WebFetch *r) {
  if (--r->rc > 0) return;
  if (r->watching) tsi_signal_unwatch(r->signal, r);
  if (r->signal) ts_signal_drop(r->signal);
  if (r->out) ts_promise_drop(r->out);
  if (r->res) ts_msg_drop(r->res);
  if (r->sink) ts_stream_drop(r->sink);
  free(r->room);
  free(r);
}

// The reference the message holds through its filler table, which is let go
// of when there is nothing left to fill. Nothing may touch `r` afterwards.
static void web_stop_filling(WebFetch *r) {
  if (!r->filling) return;
  r->filling = 0;
  web_drop(r);
}

// The end of the whole exchange, however it ended: the page is told to let
// its side go and the id stops answering.
static void web_finish(WebFetch *r) {
  if (r->done) return;
  r->done = 1;
  web_forget(r);
  tsi_web_fetch_close(r->id);
  web_drop(r);
}

// A `TypeError`, which is what a failed `fetch` rejects with wherever it
// runs, and node's own words for it: the page says more, and what it says
// goes to the console the way node's detail goes on a `cause` this runtime
// has no field for.
static void web_fail(WebFetch *r, const char *why) {
  if (r->out) {
    void *err = tsi_error_named("TypeError", why);
    if (err) {
      tsi_promise_reject_owned(r->out, err);
    } else {
      tsi_promise_settle_error(r->out, why);
    }
    ts_promise_drop(r->out);
    r->out = NULL;
  } else if (r->res) {
    TsStream *st = r->sink;
    r->sink = NULL;
    if (st) tsi_stream_fail(st, why);
    TsMessage *res = r->res;
    r->res = NULL;
    tsi_msg_set_filler(res, NULL, NULL);
    tsi_msg_body_failed(res, why);
    ts_msg_drop(res);
    web_stop_filling(r);
  }
  web_finish(r);
}

// -------------------------------------------------------------- the body

static void web_body_want(void *source, int on) {
  WebFetch *r = source;
  if (!r->done) tsi_web_fetch_pull(r->id, on ? 1 : 0);
}

static TsPromise *web_body_cancel(void *source) {
  WebFetch *r = source;
  if (!r->done) tsi_web_fetch_abort(r->id);
  return NULL;
}

static const TsStreamSource web_body_source = {web_body_want, web_body_cancel};

static void web_await_body(void *owner, TsMessage *m, TsPromise *p, int32_t as) {
  (void)owner;
  tsi_msg_park_body(m, p, as);
}

static TsStream *web_body_stream(void *owner, TsMessage *m) {
  WebFetch *r = owner;
  TsStream *have = tsi_msg_stream(m);
  if (have) return have;
  TsStream *st = tsi_stream_new(r, &web_body_source, WEB_BODY_WATER);
  tsi_msg_set_stream(m, st);
  r->sink = st;
  // Whatever arrived before the program asked for `body` goes in first, so a
  // stream taken a turn late still starts at the first byte.
  size_t n = 0;
  const char *had = tsi_msg_body(m, &n);
  if (n) {
    tsi_stream_push(st, had, (int64_t)n);
    tsi_msg_drop_body(m);
  }
  return st;
}

static const TsBodyOps web_body_ops = {web_await_body, web_body_stream};

// ------------------------------------------------------------- the abort

static void web_aborted(void *ctx) {
  WebFetch *r = ctx;
  r->watching = 0;
  if (!r->done) tsi_web_fetch_abort(r->id);
  void *reason = ts_signal_reason(r->signal);
  if (r->out) {
    if (reason) {
      tsi_promise_reject_owned(r->out, reason);
    } else {
      tsi_promise_settle_error(r->out, "This operation was aborted");
    }
    ts_promise_drop(r->out);
    r->out = NULL;
    web_finish(r);
    return;
  }
  if (!r->res) {
    if (reason && tsi_error_ops) tsi_error_ops->drop(reason);
    web_finish(r);
    return;
  }
  TsStream *st = r->sink;
  r->sink = NULL;
  if (st) tsi_stream_fail(st, "This operation was aborted");
  TsMessage *res = r->res;
  r->res = NULL;
  tsi_msg_set_filler(res, NULL, NULL);
  if (reason) {
    tsi_msg_body_rejected(res, reason);
  } else {
    tsi_msg_body_failed(res, "This operation was aborted");
  }
  ts_msg_drop(res);
  web_stop_filling(r);
  web_finish(r);
}

// ------------------------------------------------------- what the page calls

// Where the page writes the next thing it hands over: a head block, a chunk
// of body or the text of a failure. One buffer per request, grown to the
// largest part and freed with it, and what is in it is read before anything
// else runs.
TS_WEB_EXPORT("ferrits_fetch_room") char *tsi_web_fetch_room(int32_t id, int32_t len) {
  WebFetch *r = web_of(id);
  if (!r || len < 0) return NULL;
  if ((int64_t)len > r->room_cap || !r->room) {
    int64_t want = len > 0 ? len : 1;
    char *grown = realloc(r->room, (size_t)want);
    if (!grown) return NULL;
    r->room = grown;
    r->room_cap = want;
  }
  return r->room;
}

// A line of the head block, which the page wrote as text: the reason phrase,
// then the URL the chain ended at, then a field per line.
static void web_head_line(TsMessage *res, const char *line, size_t n, int32_t which) {
  if (which == 0) {
    if (n) tsi_msg_set_status_text(res, line, n);
    return;
  }
  if (which == 1) {
    char *url = malloc(n + 1);
    if (!url) return;
    memcpy(url, line, n);
    url[n] = '\0';
    tsi_msg_set_line(res, "", url);
    free(url);
    return;
  }
  const char *colon = memchr(line, ':', n);
  if (!colon) return;
  size_t name_len = (size_t)(colon - line);
  const char *value = colon + 1;
  size_t value_len = n - name_len - 1;
  while (value_len && *value == ' ') {
    value++;
    value_len--;
  }
  tsi_msg_append_header(res, line, name_len, value, value_len);
}

// The response's head, which is where `fetch`'s promise settles. From here
// the body is still arriving and the message says so, which is what lets
// `text()` park and `body` stream.
TS_WEB_EXPORT("ferrits_fetch_head")
void tsi_web_fetch_head(int32_t id, int32_t status, int32_t head_len, int32_t redirected) {
  WebFetch *r = web_of(id);
  if (!r || !r->out) return;
  TsMessage *res = tsi_msg_new_response(status);
  r->res = res;
  const char *p = r->room;
  const char *end = p + head_len;
  int32_t which = 0;
  while (p <= end) {
    const char *nl = memchr(p, '\n', (size_t)(end - p));
    web_head_line(res, p, (size_t)((nl ? nl : end) - p), which++);
    if (!nl) break;
    p = nl + 1;
  }
  if (redirected) tsi_msg_set_redirected(res);
  // `basic`, which is what a response a client fetched is, and the version a
  // page never says: `fetch` hides which protocol carried it.
  tsi_msg_set_type(res, 1);
  tsi_msg_set_version(res, 1);
  r->filling = 1;
  web_dup(r);
  tsi_msg_set_filler(res, r, &web_body_ops);
  ts_msg_dup(res);
  tsi_promise_settle_ptr(r->out, res);
  ts_promise_drop(r->out);
  r->out = NULL;
}

TS_WEB_EXPORT("ferrits_fetch_chunk") void tsi_web_fetch_chunk(int32_t id, int32_t len) {
  WebFetch *r = web_of(id);
  if (!r || !r->res || len <= 0) return;
  int want = tsi_msg_body_push(r->res, r->room, (int64_t)len);
  if (!want) tsi_web_fetch_pull(id, 0);
}

TS_WEB_EXPORT("ferrits_fetch_end") void tsi_web_fetch_end(int32_t id) {
  WebFetch *r = web_of(id);
  if (!r || !r->res) return;
  TsMessage *res = r->res;
  r->res = NULL;
  r->sink = NULL;
  tsi_msg_set_filler(res, NULL, NULL);
  tsi_msg_body_done(res);
  ts_msg_drop(res);
  web_stop_filling(r);
  web_finish(r);
}

// What the page could not do, in its own words: a network error, a URL the
// page will not fetch, or a policy that stopped it. The text is the browser's
// because the reason is the browser's, and there is nothing here that could
// say it better.
TS_WEB_EXPORT("ferrits_fetch_failed") void tsi_web_fetch_failed(int32_t id, int32_t len) {
  WebFetch *r = web_of(id);
  if (!r) return;
  char why[256];
  size_t n = (size_t)len < sizeof why - 1 ? (size_t)len : sizeof why - 1;
  memcpy(why, r->room, n);
  why[n] = '\0';
  web_fail(r, why);
}

// ----------------------------------------------------------- what a program calls

static void web_send_headers(WebFetch *r, TsHeaders *headers) {
  int32_t n = tsi_headers_count(headers);
  for (int32_t i = 0; i < n; i++) {
    const char *name = NULL;
    const char *value = NULL;
    size_t nlen = 0;
    size_t vlen = 0;
    tsi_headers_at(headers, i, &name, &nlen, &value, &vlen);
    tsi_web_fetch_header(r->id, name, (int32_t)nlen, value, (int32_t)vlen);
  }
}

static TsPromise *web_start(TsString *url, TsString *method, TsHeaders *headers,
                            TsString *body_str, TsArray *body_bytes, void *body_stream,
                            int32_t form, int32_t follow, TsSignal *signal) {
  TsPromise *out = tsi_promise_for(&ts_elem_msg);
  if (body_stream) {
    // A request whose body is a stream wants `duplex: "half"`, which a page
    // sends over HTTP/2 alone and only to an origin that negotiated it. The
    // refusal is the contract: an approximation here would buffer the whole
    // body and call it streaming.
    tsi_promise_settle_error(
        out, "a request body that is a stream is not something a page can send");
    return out;
  }
  WebFetch *r = calloc(1, sizeof *r);
  if (!r) trap("out of memory starting a fetch");
  r->rc = 1;
  r->id = web_next_id++;
  r->out = out;
  ts_promise_dup(out);
  r->next = web_live;
  web_live = r;

  const char *u = url ? tsi_cstr(url) : "";
  const char *m = method ? tsi_cstr(method) : "GET";
  tsi_web_fetch_begin(r->id, u, (int32_t)strlen(u), m, (int32_t)strlen(m), follow);
  if (headers) web_send_headers(r, headers);
  // The one field a page cannot be left to guess: `URLSearchParams` as a body
  // is form-encoded, which is what `form` says, and the page's `fetch` would
  // otherwise send the bytes with no type at all.
  if (form) {
    const char *name = "content-type";
    const char *value = "application/x-www-form-urlencoded;charset=UTF-8";
    tsi_web_fetch_header(r->id, name, (int32_t)strlen(name), value, (int32_t)strlen(value));
  }
  if (body_str) {
    tsi_web_fetch_body(r->id, tsi_bytes(body_str), (int32_t)body_str->len);
  } else if (body_bytes) {
    tsi_web_fetch_body(r->id, (const char *)body_bytes->data, (int32_t)body_bytes->len);
  }
  if (signal) {
    r->signal = signal;
    ts_signal_dup(signal);
    // A signal already aborted is a request that never starts, which is what
    // the standard says and what node does.
    if (tsi_signal_watch(signal, web_aborted, r)) {
      web_aborted(r);
      return out;
    }
    r->watching = 1;
  }
  tsi_web_fetch_send(r->id);
  return out;
}

TsPromise *ts_fetch(TsString *url, TsString *method, void *headers,
                    TsString *body_str, TsArray *body_bytes, void *body_stream,
                    int32_t follow, int32_t form, void *signal) {
  return web_start(url, method, headers, body_str, body_bytes, body_stream, form,
                   follow, signal);
}

// `fetch(request)`, where the program built the request rather than writing an
// init at the call. Everything is read off the message, which is the same four
// things the init would have said.
TsPromise *ts_fetch_request(TsMessage *req, int32_t follow, void *signal) {
  TsString *url = ts_msg_url(req);
  TsString *method = ts_msg_method(req);
  TsHeaders *headers = ts_msg_headers(req);
  size_t n = 0;
  const char *b = tsi_msg_body(req, &n);
  TsArray *bytes = NULL;
  if (b && n) {
    bytes = ts_array_new(1, (int64_t)n, NULL);
    memcpy(bytes->data, b, n);
  }
  TsPromise *p = web_start(url, method, headers, NULL, bytes, NULL, 0, follow, signal);
  ts_str_drop(url);
  ts_str_drop(method);
  ts_headers_drop(headers);
  if (bytes) ts_array_drop(bytes);
  return p;
}
