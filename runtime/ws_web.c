// `WebSocket` in a page, which is the page's own.
//
// Every other target speaks RFC 6455 itself in `ws.c`: the handshake, the
// framing, the masking, permessage-deflate and the close handshake, over a
// socket of its own. A page has no socket and has the whole of that already
// in its `WebSocket`, so this is the two ends and nothing between them: the
// same `TsWs` surface the table names, over a socket the page holds by
// number. A message arrives through an export with its bytes in a room this
// file hands out, as a `fetch` chunk does, and goes out through an import
// with its bytes and their length.
//
// The object model is `ws.c`'s: one listener list per event carrying both
// spellings, the event built inside the walk only where something wants
// one, and `binaryType` deciding which of `MessageEvent.data`'s two binary
// shapes a frame arrives as. The page's own socket is held at
// `"arraybuffer"` whatever the program said, so the bytes cross once and
// this side makes the `Blob` or the `ArrayBuffer`, exactly as the native
// unit does from a frame.
//
// Two things a page's socket cannot do, and each is an error naming it
// rather than a frame not sent: `ping` and `pong`, since a browser answers
// pings itself and gives a page no control frame, and `terminate`, which is
// `close` here since a page has no descriptor to drop. What `ws`'s third
// argument says about certificates and deflate is the browser's decision
// in a page and is read and left.

#include "browser/host.h"

#include "arraybuffer.h"
#include "async.h"
#include "blob.h"
#include "collections.h"
#include "emitter.h"
#include "event.h"
#include "except.h"
#include "rt.h"
#include "text.h"

#include <stdlib.h>
#include <string.h>

enum { WS_CONNECTING = 0, WS_OPEN = 1, WS_CLOSING = 2, WS_CLOSED = 3 };
enum { WS_BINARY_BLOB = 0, WS_BINARY_ARRAYBUFFER = 1 };

typedef struct TsWs {
  int32_t rc;
  int32_t kind;
  int32_t state;
  // The number the page holds this socket under.
  int32_t id;
  TsString *url;
  TsString *protocol;
  TsString *extensions;
  int32_t close_code;
  TsString *close_reason;
  int32_t clean;
  int32_t binary_type;
  // The rooms this socket has joined, which `ws.c` keeps for a server's
  // `publish` and a client keeps for `isSubscribed`.
  TsString **topics;
  int32_t topic_count;
  int32_t topic_cap;
  TsListener *on_open;
  TsListener *on_message;
  TsListener *on_close;
  TsListener *on_error;
  TsListener *on_ping;
  TsListener *on_pong;
  struct TsWs *next;
} TsWs;

// Every socket the page still holds. The list holds one reference per open
// socket, which is what a native socket's chained continuations hold: a
// program that drops its last reference to an open socket still has its
// listeners run, as it does everywhere else.
static TsWs *ws_live;
static int32_t ws_next_id = 1;

static TsWs *ws_of(int32_t id) {
  for (TsWs *w = ws_live; w; w = w->next) {
    if (w->id == id) return w;
  }
  return NULL;
}

// ------------------------------------------------------------- the object

void ts_ws_dup(void *p) {
  TsWs *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
  w->rc++;
}

void ts_ws_drop(void *p) {
  TsWs *w = p;
  if (!w || w->rc == TS_RC_PERSISTENT) return;
  if (--w->rc > 0) return;
  if (w->url) ts_str_drop(w->url);
  if (w->protocol) ts_str_drop(w->protocol);
  if (w->extensions) ts_str_drop(w->extensions);
  if (w->close_reason) ts_str_drop(w->close_reason);
  for (int32_t i = 0; i < w->topic_count; i++) ts_str_drop(w->topics[i]);
  free(w->topics);
  tsi_listeners_free(&w->on_open);
  tsi_listeners_free(&w->on_message);
  tsi_listeners_free(&w->on_close);
  tsi_listeners_free(&w->on_error);
  tsi_listeners_free(&w->on_ping);
  tsi_listeners_free(&w->on_pong);
  ts_free(w, (int64_t)sizeof(TsWs));
}

TS_ELEM_OPS(ts_elem_ws, void, ts_ws_dup, ts_ws_drop);

// ------------------------------------------------------------- the room

// Where the page writes what it hands over: a message's bytes, a close
// reason, the protocol and extensions an open settled on. One buffer for
// every socket, read before anything else runs.
static char *ws_room;
static int64_t ws_room_cap;

TS_WEB_EXPORT("ferrits_ws_room") char *tsi_web_ws_room(int32_t len) {
  if (len < 0) return NULL;
  // A payload of no bytes still wants a pointer that is not null, which is
  // the page's test for "no room", so the room is never smaller than one.
  if ((int64_t)len > ws_room_cap || !ws_room) {
    int64_t want = len > 0 ? len : 1;
    char *grown = realloc(ws_room, (size_t)want);
    if (!grown) return NULL;
    ws_room = grown;
    ws_room_cap = want;
  }
  return ws_room;
}

static TsString *ws_str_utf8(const char *p, size_t n) {
  int64_t u16 = tsi_utf8_measure(p, n);
  if (u16 < 0) return NULL;
  char *out = tsi_bump_k(n + 1, TS_K_STR_DATA);
  if (n) memcpy(out, p, n);
  out[n] = '\0';
  return tsi_str_known(out, (int64_t)n, u16);
}

// -------------------------------------------------------------- the events

typedef struct WsEvent {
  TsWs *w;
  const char *bytes;
  int64_t len;
  int bin;
  void *error;
} WsEvent;

// The scheme, host and port this socket connected to, which is what node
// fills `MessageEvent.origin` with: everything before the path.
static TsString *ws_origin(TsWs *w) {
  if (!w->url || w->url->len == 0) return ts_str_new_lit("");
  const char *d = tsi_bytes(w->url);
  size_t n = (size_t)w->url->len;
  size_t i = 0;
  for (int slashes = 0; i < n; i++) {
    if (d[i] == '/' && ++slashes == 3) break;
  }
  TsString *out = ws_str_utf8(d, i);
  return out ? out : ts_str_new_lit("");
}

static void *ws_open_event(void *ctx) {
  (void)ctx;
  return tsi_event_new("open");
}

static void *ws_message_event(void *ctx) {
  WsEvent *e = ctx;
  TsString *origin = ws_origin(e->w);
  int32_t kind = TS_EVDATA_STRING;
  void *data;
  if (!e->bin) {
    TsString *text = ws_str_utf8(e->bytes, (size_t)e->len);
    data = text ? text : ts_str_new_lit("");
  } else if (e->w->binary_type == WS_BINARY_ARRAYBUFFER) {
    kind = TS_EVDATA_BUFFER;
    data = tsi_buffer_of(e->bytes, e->len);
  } else {
    kind = TS_EVDATA_BLOB;
    data = tsi_blob_of(e->bytes, e->len, NULL);
  }
  TsEvent *ev = tsi_message_event(kind, data, origin, NULL);
  switch (kind) {
    case TS_EVDATA_STRING: ts_str_drop(data); break;
    case TS_EVDATA_BUFFER: ts_buffer_drop(data); break;
    default: ts_blob_drop(data); break;
  }
  ts_str_drop(origin);
  return ev;
}

static void *ws_close_event(void *ctx) {
  WsEvent *e = ctx;
  return tsi_close_event(e->w->close_code, e->w->close_reason, e->w->clean);
}

static void *ws_error_event(void *ctx) {
  WsEvent *e = ctx;
  return tsi_error_event(NULL, e->error);
}

static void ws_event_drop(void *ev) { ts_event_drop(ev); }

// The terminal state, which is where the listener lists go back, for the
// reason `ws.c` gives: a listener that captured its own socket is a
// reference from the socket to itself.
static void ws_finish(TsWs *w) {
  if (w->state == WS_CLOSED) return;
  w->state = WS_CLOSED;
  if (tsi_listening(w->on_close)) {
    TsString *reason = w->close_reason ? w->close_reason : ts_str_new_lit("");
    ts_str_dup(reason);
    WsEvent e = {.w = w, .bytes = NULL, .len = 0, .bin = 0, .error = NULL};
    tsi_emit_close_at(&w->on_close, (double)w->close_code, reason, ws_close_event, ws_event_drop,
                      tsi_event_phase, &e);
    ts_str_drop(reason);
    if (!w->close_reason) ts_str_drop(reason);
  }
  tsi_listeners_free(&w->on_open);
  tsi_listeners_free(&w->on_message);
  tsi_listeners_free(&w->on_close);
  tsi_listeners_free(&w->on_error);
  tsi_listeners_free(&w->on_ping);
  tsi_listeners_free(&w->on_pong);
  // Off the live list, and the list's reference with it.
  for (TsWs **at = &ws_live; *at; at = &(*at)->next) {
    if (*at == w) {
      *at = w->next;
      ts_ws_drop(w);
      break;
    }
  }
}

// ------------------------------------------------------- what the page calls

// The handshake settled: the room holds the protocol and the extensions the
// browser agreed on, on two lines.
TS_WEB_EXPORT("ferrits_ws_open") void tsi_web_ws_did_open(int32_t id, int32_t len) {
  TsWs *w = ws_of(id);
  if (!w || w->state != WS_CONNECTING) return;
  size_t n = len < 0 ? 0 : (size_t)len;
  const char *nl = memchr(ws_room, '\n', n);
  size_t pl = nl ? (size_t)(nl - ws_room) : n;
  if (w->protocol) ts_str_drop(w->protocol);
  if (w->extensions) ts_str_drop(w->extensions);
  w->protocol = ws_str_utf8(ws_room, pl);
  if (!w->protocol) w->protocol = ts_str_new_lit("");
  w->extensions = nl ? ws_str_utf8(nl + 1, n - pl - 1) : NULL;
  if (!w->extensions) w->extensions = ts_str_new_lit("");
  w->state = WS_OPEN;
  WsEvent open = {.w = w, .bytes = NULL, .len = 0, .bin = 0, .error = NULL};
  tsi_emit0_at(&w->on_open, ws_open_event, ws_event_drop, tsi_event_phase, &open);
}

// One message, its bytes in the room. Both shapes of listener see it, the
// event built inside the walk only where something is registered for one.
TS_WEB_EXPORT("ferrits_ws_message") void tsi_web_ws_did_message(int32_t id, int32_t len, int32_t binary) {
  TsWs *w = ws_of(id);
  if (!w || w->state != WS_OPEN) return;
  int64_t n = len < 0 ? 0 : len;
  // The listener may run a turn's worth of program, and the room is one
  // buffer, so the bytes are the walk's own copy.
  TsArray *bytes = ts_array_new(1, n, NULL);
  if (n) memcpy(bytes->data, ws_room, (size_t)n);
  WsEvent e = {.w = w, .bytes = bytes->data, .len = n, .bin = binary != 0, .error = NULL};
  tsi_emit_data_at(&w->on_message, bytes, binary != 0, ws_message_event, ws_event_drop, tsi_event_phase, &e);
  ts_array_drop(bytes);
}

// The browser's `error` event, which says nothing about why, as node's does
// not either: what `Error.message` answers is the empty string.
TS_WEB_EXPORT("ferrits_ws_error") void tsi_web_ws_did_error(int32_t id) {
  TsWs *w = ws_of(id);
  if (!w || w->state == WS_CLOSED) return;
  if (!tsi_listening(w->on_error)) return;
  void *err = tsi_error_new("");
  WsEvent e = {.w = w, .bytes = NULL, .len = 0, .bin = 0, .error = err};
  tsi_emit1_at(&w->on_error, err, ws_error_event, ws_event_drop, tsi_event_phase, &e);
  if (err && tsi_error_ops) tsi_error_ops->drop(err);
}

// The connection is over, with the code and whether it closed cleanly as
// the browser reports them and the reason in the room.
TS_WEB_EXPORT("ferrits_ws_close") void tsi_web_ws_did_close(int32_t id, int32_t code, int32_t len, int32_t clean) {
  TsWs *w = ws_of(id);
  if (!w) return;
  w->close_code = code;
  w->clean = clean != 0;
  if (w->close_reason) ts_str_drop(w->close_reason);
  w->close_reason = ws_str_utf8(ws_room, len < 0 ? 0 : (size_t)len);
  if (!w->close_reason) w->close_reason = ts_str_new_lit("");
  ws_finish(w);
}

// ----------------------------------------------------- what a program calls

void *ts_ws_connect(TsString *url, TsString *protocols, void *ctx, TsString *servername, int32_t deflate) {
  (void)ctx;
  (void)servername;
  (void)deflate;
  TsWs *w = ts_alloc((int64_t)sizeof(TsWs));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_WS;
  w->state = WS_CONNECTING;
  w->close_code = 1006;
  w->id = ws_next_id++;
  ts_str_dup(url);
  w->url = url;
  const char *p = protocols && (void *)protocols != tsi_null ? tsi_bytes(protocols) : NULL;
  int32_t pn = p ? (int32_t)protocols->len : -1;
  if (tsi_web_ws_open(w->id, tsi_bytes(url), (int32_t)url->len, p, pn) != 0) {
    ts_ws_drop(w);
    tsi_throw_named("SyntaxError",
                    "a WebSocket URL has to be `ws://host[:port][/path]` or the `wss` form");
  }
  // The live list's reference, for as long as the page holds the socket.
  ts_ws_dup(w);
  w->next = ws_live;
  ws_live = w;
  return w;
}

int32_t ts_ws_ready_state(TsWs *w) { return w->state; }

TsString *ts_ws_url(TsWs *w) {
  TsString *s = w->url ? w->url : ts_str_new_lit("");
  ts_str_dup(s);
  return s;
}

TsString *ts_ws_protocol(TsWs *w) {
  if (!w->protocol) return ts_str_new_lit("");
  ts_str_dup(w->protocol);
  return w->protocol;
}

TsString *ts_ws_extensions(TsWs *w) {
  if (!w->extensions) return ts_str_new_lit("");
  ts_str_dup(w->extensions);
  return w->extensions;
}

double ts_ws_buffered(TsWs *w) {
  if (w->state == WS_CLOSED) return 0;
  return tsi_web_ws_buffered(w->id);
}

static void ws_send_guard(TsWs *w) {
  if (w->state == WS_CONNECTING) {
    tsi_throw_named("InvalidStateError",
                    "this WebSocket is still connecting: send from the `open` listener or after it");
  }
}

void ts_ws_send_text(TsWs *w, TsString *s) {
  ws_send_guard(w);
  if (w->state != WS_OPEN) return;
  tsi_web_ws_send(w->id, tsi_bytes(s), (int32_t)s->len, 0);
}

void ts_ws_send_bytes(TsWs *w, TsArray *a) {
  ws_send_guard(w);
  if (w->state != WS_OPEN) return;
  tsi_web_ws_send(w->id, a->data, (int32_t)(a->len * a->elem_size), 1);
}

[[noreturn]] void ts_ws_ping(TsWs *w, TsArray *a) {
  (void)w;
  (void)a;
  tsi_throw_named("InvalidStateError",
                  "a page's WebSocket sends no control frames: the browser answers pings itself");
}

[[noreturn]] void ts_ws_pong(TsWs *w, TsArray *a) {
  (void)w;
  (void)a;
  tsi_throw_named("InvalidStateError",
                  "a page's WebSocket sends no control frames: the browser answers pings itself");
}

// `close`, which a browser takes with 1000 or a code in 3000 to 4999 and
// refuses otherwise with `InvalidAccessError`; the refusal is the page's
// and comes back through the import's answer.
void ts_ws_close(TsWs *w, double code, TsString *reason) {
  if (w->state == WS_CLOSED || w->state == WS_CLOSING) return;
  int32_t c = 1000;
  if (code == code && code >= 1000 && code <= 4999) c = (int32_t)code;
  const char *r = reason && (void *)reason != tsi_null ? tsi_bytes(reason) : NULL;
  int32_t rn = r ? (int32_t)reason->len : -1;
  if (tsi_web_ws_close(w->id, c, r, rn) != 0) {
    tsi_throw_named("InvalidAccessError",
                    "a WebSocket in a page closes with 1000 or a code from 3000 to 4999");
  }
  if (w->state == WS_OPEN) w->state = WS_CLOSING;
}

// The hang-up. A page has no descriptor to drop, so this is the browser's
// own `close`, and the close event says 1005 rather than 1006 where the
// native unit's would say 1006: the code is what the page reports.
void ts_ws_terminate(TsWs *w) {
  if (w->state == WS_CLOSED) return;
  tsi_web_ws_close(w->id, 0, NULL, -1);
  if (w->state == WS_OPEN) w->state = WS_CLOSING;
}

// ---------------------------------------------------------------- the rooms

static int32_t ws_topic_at(TsWs *w, TsString *topic) {
  for (int32_t i = 0; i < w->topic_count; i++) {
    if (ts_str_eq(w->topics[i], topic)) return i;
  }
  return -1;
}

void ts_ws_subscribe(TsWs *w, TsString *topic) {
  if (ws_topic_at(w, topic) >= 0) return;
  if (w->topic_count == w->topic_cap) {
    int32_t next = w->topic_cap ? w->topic_cap * 2 : 4;
    TsString **fresh = realloc(w->topics, (size_t)next * sizeof *fresh);
    if (!fresh) trap("out of memory joining a WebSocket room");
    w->topics = fresh;
    w->topic_cap = next;
  }
  ts_str_dup(topic);
  w->topics[w->topic_count++] = topic;
}

void ts_ws_unsubscribe(TsWs *w, TsString *topic) {
  int32_t at = ws_topic_at(w, topic);
  if (at < 0) return;
  ts_str_drop(w->topics[at]);
  w->topics[at] = w->topics[--w->topic_count];
}

int32_t ts_ws_is_subscribed(TsWs *w, TsString *topic) { return ws_topic_at(w, topic) >= 0; }

// ------------------------------------------------------------ the listeners

void ts_ws_on_open(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWs *)w)->on_open, cb, (int32_t)mode);
}
void ts_ws_on_message(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWs *)w)->on_message, cb, (int32_t)mode);
}
void ts_ws_on_close(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWs *)w)->on_close, cb, (int32_t)mode);
}
void ts_ws_on_error(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWs *)w)->on_error, cb, (int32_t)mode);
}
void ts_ws_add_open(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen_as(&((TsWs *)w)->on_open, cb, (int32_t)mode, TS_SHAPE_EVENT);
}
void ts_ws_add_message(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen_as(&((TsWs *)w)->on_message, cb, (int32_t)mode, TS_SHAPE_EVENT);
}
void ts_ws_add_close(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen_as(&((TsWs *)w)->on_close, cb, (int32_t)mode, TS_SHAPE_EVENT);
}
void ts_ws_add_error(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen_as(&((TsWs *)w)->on_error, cb, (int32_t)mode, TS_SHAPE_EVENT);
}
void *ts_ws_get_open(void *w) {
  return tsi_get_handler(((TsWs *)w)->on_open, TS_SHAPE_EVENT);
}
void *ts_ws_get_message(void *w) {
  return tsi_get_handler(((TsWs *)w)->on_message, TS_SHAPE_EVENT);
}
void *ts_ws_get_close(void *w) {
  return tsi_get_handler(((TsWs *)w)->on_close, TS_SHAPE_EVENT);
}
void *ts_ws_get_error(void *w) {
  return tsi_get_handler(((TsWs *)w)->on_error, TS_SHAPE_EVENT);
}
// A page never fires these, having no control frames to show, and a
// registration is kept rather than refused: a program measuring liveness
// with them natively sees nothing here, as it sees nothing in node.
void ts_ws_on_ping(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWs *)w)->on_ping, cb, (int32_t)mode);
}
void ts_ws_on_pong(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWs *)w)->on_pong, cb, (int32_t)mode);
}

TsString *ts_ws_binary_type(TsWs *w) {
  return ts_str_new_lit(w->binary_type == WS_BINARY_ARRAYBUFFER ? "arraybuffer" : "blob");
}

void ts_ws_set_binary_type(TsWs *w, TsString *v) {
  if (!v) return;
  const char *d = tsi_bytes(v);
  if (v->len == 11 && memcmp(d, "arraybuffer", 11) == 0) {
    w->binary_type = WS_BINARY_ARRAYBUFFER;
  } else if (v->len == 4 && memcmp(d, "blob", 4) == 0) {
    w->binary_type = WS_BINARY_BLOB;
  }
}
