// `EventSource`: the client half of server-sent events.
//
// A unit of its own rather than part of `runtime/sse.c`, for the reason
// `runtime/httpc.c` is separate from `runtime/http.c`: this file reaches
// `ts_fetch`, and `ts_fetch` is where the record layer is linked, so a program
// that only serves an event stream would otherwise carry BoringSSL's SSL layer
// for a client it never opens. That is 1.2 MB.
//
// It is `fetch` with `Accept: text/event-stream`, `runtime/sse.c`'s parser run
// over the body a chunk at a time, and a reconnect carrying the `retry` the
// server sent and the `Last-Event-ID` this saw. Nothing here reads a socket:
// the transport is the one `fetch` already had, including the redirects, the
// pool and `https`.
//
// **The event set is open and the surface's is closed.** A server chooses an
// `event:` name at run time, and `crates/tsllvm/src/api/event.rs` resolves a listener's
// parameter types from a name it can see, so there is no signature to resolve
// for one of those. Every event therefore reaches the `message` listener
// carrying its own name, which is what a program reads out of `ev.type`
// anyway.
//
// That is a divergence and it is measured rather than assumed. Node 26 under
// `--experimental-eventsource` sends a named event only to
// `addEventListener(name)` and an unnamed one only to `onmessage`; a program
// written against that and run here sees its named events arrive at `message`
// instead. Everything else below was read off the same node: `readyState`
// going 0, then 1, then 0 again while it reconnects and 2 once closed;
// `Last-Event-ID` on the second request and not the first; the last event id
// outliving both the event that set it and the connection that carried it; and
// a `retry:` taking effect from the next reconnect.
#include "async.h"
#include "buf.h"
#include "collections.h"
#include "emitter.h"
#include "except.h"
#include "http.h"
#include "rt.h"
#include "sse.h"
#include "stream.h"
#include "text.h"

#include <stdlib.h>
#include <string.h>

// `fetch`, which is the transport and is the one name here that reaches the
// record layer. Declared rather than reached through a header for the reason
// `runtime/http.c` declares `tsi_ws_adopt`: it is the whole of the boundary.
TsPromise *ts_fetch(TsString *url, TsString *method, void *headers,
                    TsString *body_str, TsArray *body_bytes, void *body_stream,
                    int32_t follow, int32_t form, void *signal);

enum { ES_CONNECTING = 0, ES_OPEN = 1, ES_CLOSED = 2 };

// What a browser waits before reconnecting where the server named nothing, and
// what node's own client waits: three seconds.
#define ES_RETRY_DEFAULT 3000.0

typedef struct TsEventSource {
  int32_t rc;
  int32_t kind;
  TsString *url;
  int32_t state;
  double retry_ms;
  // The last event id seen, which outlives the event that set it and the
  // connection that carried it: it goes back out as `Last-Event-ID` on every
  // reconnect until a later event replaces it.
  TsBuf last_id;
  TsSseParser *parser;
  // The response body while one is open, and the wait before the next attempt
  // while one is not. Never both.
  TsStream *body;
  TsPromise *timer;
  TsListener *on_open;
  TsListener *on_message;
  TsListener *on_error;
} TsEventSource;

static void es_connect(TsEventSource *es);
static void es_read(TsEventSource *es);

void ts_eventsource_dup(void *p) {
  TsEventSource *es = p;
  if (!es || es->rc == TS_RC_PERSISTENT) return;
  es->rc++;
}

// The terminal state, which is where the listener lists go back.
//
// A listener that captured the source it is registered on is a reference from
// the source to itself, which is what `es.on("message", () => es.close())` is
// and what every program that stops after a message looks like. The lists go
// back here rather than when a count falls, exactly as a socket's do in
// `ws_finish`, and that is the whole of what breaks the cycle.
static void es_stop(TsEventSource *es) {
  if (es->state == ES_CLOSED) return;
  es->state = ES_CLOSED;
  if (es->timer) {
    tsi_timer_cancel(es->timer);
    ts_promise_drop(es->timer);
    es->timer = NULL;
  }
  if (es->body) {
    TsStream *b = es->body;
    es->body = NULL;
    // The consumer giving up, which is what tells the connection underneath to
    // stop reading rather than leaving it filling a stream nobody drains.
    TsPromise *c = ts_stream_cancel(b);
    if (c) ts_promise_drop(c);
    ts_stream_drop(b);
  }
  tsi_listeners_free(&es->on_open);
  tsi_listeners_free(&es->on_message);
  tsi_listeners_free(&es->on_error);
}

void ts_eventsource_drop(void *p) {
  TsEventSource *es = p;
  if (!es || es->rc == TS_RC_PERSISTENT) return;
  if (--es->rc > 0) return;
  es_stop(es);
  if (es->url) ts_str_drop(es->url);
  free(es->last_id.data);
  tsi_sse_parser_free(es->parser);
  ts_free(es, (int64_t)sizeof(TsEventSource));
}

TS_ELEM_OPS(ts_elem_eventsource, void, ts_eventsource_dup, ts_eventsource_drop);

static TsString *es_str(const char *p, size_t n) {
  char *out = tsi_bump_k(n + 1, TS_K_STR_DATA);
  if (n) memcpy(out, p, n);
  out[n] = '\0';
  int64_t u16 = tsi_utf8_measure(out, n);
  // A stream that is not valid UTF-8 is not a reason to lose the event. The
  // format fixes the encoding at UTF-8 and a server that broke that has still
  // sent something a program can look at.
  if (u16 < 0) u16 = (int64_t)n;
  return tsi_str_known(out, (int64_t)n, u16);
}

static void es_sink_event(void *owner, const char *data, size_t dlen,
                          const char *type, size_t tlen) {
  TsEventSource *es = owner;
  if (!tsi_listening(es->on_message)) return;
  TsString *d = es_str(data, dlen);
  TsString *t = tlen ? es_str(type, tlen) : ts_str_new_lit("message");
  TsString *i = es_str(es->last_id.data ? es->last_id.data : "",
                       es->last_id.len);
  void *args[3];
  args[0] = d;
  args[1] = t;
  args[2] = i;
  tsi_emit(&es->on_message, args, 3);
  ts_str_drop(d);
  ts_str_drop(t);
  ts_str_drop(i);
}

static void es_sink_id(void *owner, const char *p, size_t n) {
  TsEventSource *es = owner;
  tsi_buf_reset(&es->last_id);
  tsi_buf_put(&es->last_id, p, n);
}

static void es_sink_retry(void *owner, double ms) {
  ((TsEventSource *)owner)->retry_ms = ms;
}

static const TsSseSink es_sink = {es_sink_event, es_sink_id, es_sink_retry};

static void es_fail(TsEventSource *es, const char *why) {
  if (!tsi_listening(es->on_error)) return;
  // Handed over rather than lent, for the reason `ws_emit_error` gives: a
  // listener that keeps it holds the only reference.
  tsi_emit_error(&es->on_error, tsi_error_new(why));
}

typedef struct EsStep {
  TsEventSource *es;
  TsPromise *p;
} EsStep;

static void es_step_drop(void *p) {
  EsStep *s = p;
  ts_promise_drop(s->p);
  ts_eventsource_drop(s->es);
  free(s);
}

static void es_chain(TsEventSource *es, TsPromise *p, void (*resume)(void *)) {
  EsStep *s = malloc(sizeof *s);
  if (!s) trap("out of memory driving an EventSource");
  s->es = es;
  ts_eventsource_dup(es);
  s->p = p;
  ts_promise_dup(p);
  tsi_promise_continue(p, resume, s, es_step_drop);
}

static void es_wait_over(void *p) {
  EsStep *s = p;
  TsEventSource *es = s->es;
  if (es->timer) {
    ts_promise_drop(es->timer);
    es->timer = NULL;
  }
  if (es->state == ES_CLOSED) return;
  es_connect(es);
}

// The connection went, which the format calls reestablishing it: back to
// CONNECTING, an `error` to say so, and another attempt after whatever the
// server last asked for.
static void es_reconnect(TsEventSource *es, const char *why) {
  if (es->state == ES_CLOSED) return;
  es->state = ES_CONNECTING;
  if (es->body) {
    ts_stream_drop(es->body);
    es->body = NULL;
  }
  es_fail(es, why);
  // A listener may have closed it, and a timer armed after that would keep the
  // loop alive for a source nobody is reading.
  if (es->state == ES_CLOSED) return;
  TsPromise *t = ts_timer(es->retry_ms);
  es->timer = t;
  ts_promise_dup(t);
  es_chain(es, t, es_wait_over);
  ts_promise_drop(t);
}

static void es_chunk(void *p) {
  EsStep *s = p;
  TsEventSource *es = s->es;
  if (es->state == ES_CLOSED) return;
  if (tsi_promise_state(s->p) == 2) {
    es_reconnect(es, "the connection to the event stream failed");
    return;
  }
  if (ts_stream_read_done(s->p)) {
    es_reconnect(es, "the event stream ended");
    return;
  }
  uint64_t v = ts_promise_take_value(s->p);
  TsArray *chunk;
  memcpy(&chunk, &v, sizeof chunk);
  if (chunk) {
    tsi_sse_parse(es->parser, (const char *)chunk->data,
                  (size_t)(chunk->len * chunk->elem_size));
    ts_array_drop(chunk);
  }
  if (es->state == ES_CLOSED) return;
  es_read(es);
}

static void es_read(TsEventSource *es) {
  if (!es->body) return;
  TsPromise *p = ts_stream_read(es->body);
  es_chain(es, p, es_chunk);
  ts_promise_drop(p);
}

// Whether the answer is an event stream at all. A server that answered
// something else is not going to start, so this is where a client stops for
// good rather than reconnecting into the same wrong answer.
static int es_is_stream(TsMessage *res) {
  static const char want[] = "text/event-stream";
  int32_t n = tsi_msg_header_count(res);
  for (int32_t i = 0; i < n; i++) {
    const char *name;
    const char *value;
    size_t nlen;
    size_t vlen;
    tsi_msg_header_at(res, i, &name, &nlen, &value, &vlen);
    if (nlen != 12) continue;
    int same = 1;
    for (size_t j = 0; j < 12; j++) {
      if ((name[j] | 32) != "content-type"[j]) {
        same = 0;
        break;
      }
    }
    if (!same) continue;
    if (vlen < 17) return 0;
    for (size_t j = 0; j < 17; j++) {
      if ((value[j] | 32) != want[j]) return 0;
    }
    // What follows the type is the charset, which the format fixes at UTF-8,
    // so only the type itself decides.
    return vlen == 17 || value[17] == ';' || value[17] == ' ';
  }
  return 0;
}

static void es_answered(void *p) {
  EsStep *s = p;
  TsEventSource *es = s->es;
  if (es->state == ES_CLOSED) return;
  if (tsi_promise_state(s->p) == 2) {
    es_reconnect(es, "the event stream could not be reached");
    return;
  }
  uint64_t v = ts_promise_take_value(s->p);
  TsMessage *res;
  memcpy(&res, &v, sizeof res);
  if (!res) {
    es_reconnect(es, "the event stream could not be reached");
    return;
  }
  if (tsi_msg_status(res) != 200 || !es_is_stream(res)) {
    // The format's own rule: anything but a 200 carrying `text/event-stream`
    // fails the connection permanently rather than being retried into the same
    // wrong answer.
    es_stop(es);
    ts_msg_drop(res);
    return;
  }
  void *body = ts_msg_body_stream(res);
  ts_msg_drop(res);
  if (!body || body == tsi_null) {
    es_reconnect(es, "the event stream answered no body");
    return;
  }
  es->body = body;
  es->state = ES_OPEN;
  tsi_emit0(&es->on_open);
  if (es->state == ES_CLOSED) return;
  es_read(es);
}

static void es_connect(TsEventSource *es) {
  TsHeaders *h = ts_headers_new();
  TsString *name = ts_str_new_lit("accept");
  TsString *value = ts_str_new_lit("text/event-stream");
  ts_headers_set(h, name, value);
  ts_str_drop(name);
  ts_str_drop(value);
  if (es->last_id.len) {
    TsString *idn = ts_str_new_lit("last-event-id");
    TsString *idv = es_str(es->last_id.data, es->last_id.len);
    ts_headers_set(h, idn, idv);
    ts_str_drop(idn);
    ts_str_drop(idv);
  }
  TsString *method = ts_str_new_lit("GET");
  TsPromise *p = ts_fetch(es->url, method, h, NULL, NULL, NULL, 1, 0, NULL);
  ts_str_drop(method);
  ts_headers_drop(h);
  es_chain(es, p, es_answered);
  ts_promise_drop(p);
}

TsEventSource *ts_eventsource_new(TsString *url) {
  TsEventSource *es = ts_alloc((int64_t)sizeof(TsEventSource));
  memset(es, 0, sizeof *es);
  es->rc = 1;
  es->kind = TS_OBJ_EVENTSOURCE;
  es->state = ES_CONNECTING;
  es->retry_ms = ES_RETRY_DEFAULT;
  ts_str_dup(url);
  es->url = url;
  es->parser = tsi_sse_parser_new(es, &es_sink);
  // No deferral. `ts_fetch` answers a promise and nothing it settles runs
  // before this call returns, so a listener written on the next line is
  // registered in time; a `WebSocketServer`'s bind is the one that is not.
  es_connect(es);
  return es;
}

TsString *ts_eventsource_url(TsEventSource *es) {
  ts_str_dup(es->url);
  return es->url;
}

int32_t ts_eventsource_ready_state(TsEventSource *es) { return es->state; }

// The id this would send as `Last-Event-ID` if it reconnected now, which is
// where the standard puts `lastEventId` on the event object. It is on the
// source here for the same reason the event's name is an argument: what the
// standard hands over is one object and there is no union to hold it.
TsString *ts_eventsource_last_id(TsEventSource *es) {
  return es_str(es->last_id.data ? es->last_id.data : "", es->last_id.len);
}

void ts_eventsource_close(TsEventSource *es) { es_stop(es); }

#define TS_ES_ON(fn, slot)                                             \
  void fn(void *p, void *cb, double mode, const TsElemOps *ops) {      \
    (void)ops;                                                         \
    tsi_listen(&((TsEventSource *)p)->slot, cb, (int32_t)mode);        \
  }

TS_ES_ON(ts_eventsource_on_open, on_open)
TS_ES_ON(ts_eventsource_on_message, on_message)
TS_ES_ON(ts_eventsource_on_error, on_error)
