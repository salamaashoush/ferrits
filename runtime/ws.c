// WebSockets, RFC 6455, over the socket layer that is already here.
//
// Nothing is vendored for this. The handshake is one SHA-1 and one base64,
// both of which BoringSSL already provides for `node:crypto`; the framing is a
// two-byte header, a length in one of three widths and a four-byte mask. What
// it does need, and what the HTTP server did not have, is an upgrade: a
// request that stops being an HTTP request and hands its descriptor and its
// unread bytes to something else.
//
// A connection is driven the way `runtime/http2.c` drives a session and for
// the same reason: `ts_socket_read` and `ts_socket_write` on a `TsWatch`,
// chained with `tsi_promise_continue`, so there is no second poller and no
// second read loop, and a socket under TLS reads and writes through the table
// it already holds without a line here knowing about it.
//
// **One function names `tls.c`**, `ws_open_tls`, for the reason `ts_fetch` is
// the one in `httpc.c`: the scheme is in the URL and is learned at run time,
// so a program that writes `wss` links the record layer and one that writes
// `ws` does not.
//
// The message event hands the payload as bytes and says whether the frame was
// binary, which is the shape `ws` has had since version 8 and is the one that
// is decidable here: the Web standard's `MessageEvent.data` is
// `string | ArrayBuffer | Blob`, a union this compiler does not have, and
// `crates/ferrits/src/api/ws.rs` refuses that half by name rather than answering one of the
// three and calling it the other.
#include "async.h"
#include "collections.h"
#include "arraybuffer.h"
#include "blob.h"
#include "emitter.h"
#include "event.h"
#include "except.h"
#include "http.h"
#include "net.h"
#include "stream_wrap.h"
#include "zlib.h"
#include "rt.h"
#include "text.h"

#include <openssl/rand.h>
#include <openssl/sha.h>

#include <stdlib.h>
#include <string.h>

enum { WS_CONNECTING = 0, WS_OPEN = 1, WS_CLOSING = 2, WS_CLOSED = 3 };

// What `binaryType` names. Zero is node's default.
enum { WS_BINARY_BLOB = 0, WS_BINARY_ARRAYBUFFER = 1 };

enum {
  WS_CONT = 0x0,
  WS_TEXT = 0x1,
  WS_BINARY = 0x2,
  WS_CLOSE = 0x8,
  WS_PING = 0x9,
  WS_PONG = 0xA,
};

// The bounds a peer is held to, which are the whole reason any of them exist:
// without them the other end decides how much memory this process uses. All
// three are `ws`'s, with `ws`'s defaults, and a `WebSocketServer` may change
// any of them; zero turns one off, which is what `ws` documents.
//
//   `maxPayload` is what one message may be, as one frame or as several.
//   `maxFragments` is how many frames one message may be made of, which
//     bounds a peer that sends a million empty continuations.
//   `maxBufferedChunks` is how many reads may arrive without a whole frame
//     coming out of them, which bounds a peer that dribbles a byte at a time.
#define WS_MAX_PAYLOAD (100 * 1024 * 1024)
#define WS_MAX_FRAGMENTS (16 * 1024)
#define WS_MAX_BUFFERED (256 * 1024)

// How long a close handshake is waited for before the connection is taken
// down, which is `ws`'s `closeTimeout`. Without it a peer that never answers a
// close frame leaves a socket open for the life of the process.
#define WS_CLOSE_TIMEOUT 30000.0
#define WS_READ_CHUNK 65536

// Where a message stops being one frame.
//
// Fragmenting is optional and every conforming peer reassembles, so this is a
// choice rather than a requirement: a message the size of a file goes out in
// pieces the socket can start sending before the last of it has been framed,
// and the continuation path is then exercised by every program that sends one
// rather than only by a peer that happens to fragment. Below the threshold a
// message is one frame, which is what `ws` and node's own client both send.
#define WS_FRAGMENT_ABOVE (128 * 1024)
#define WS_FRAGMENT_SIZE (64 * 1024)

// The one constant RFC 6455 gives the handshake, appended to the client's key
// before the digest.
static const char WS_GUID[] = "258EAFA5-E914-47DA-95CA-C5AB0DC85B11";

typedef struct TsWs TsWs;

// One step of a socket's sequence, held on the socket: see `ws_chain_at`.
typedef struct WsStep {
  TsWs *w;
  TsPromise *p;
} WsStep;

struct TsWs {
  int32_t rc;
  int32_t kind;
  int32_t state;
  // Which direction this end masks. A client masks every frame it sends and a
  // server masks none, and each must refuse the other's: an unmasked frame
  // reaching a server is a protocol violation rather than a leniency.
  int32_t is_client;

  TsWatch *watch;
  TsArray *inbuf;
  int32_t reading;
  int32_t writing;
  // The last step object this socket used, kept for the next one.
  WsStep *spare_step;

  // What has arrived and not yet been parsed into frames.
  unsigned char *acc;
  size_t acc_len, acc_cap;
  // What is queued to go out and has not been handed to the socket.
  //
  // A `TsArray` rather than a byte run, so it goes to `ts_socket_write` as it
  // stands rather than being copied into one first. That copy was a pass over
  // every byte this end sends plus an allocation per write, and `perf` had
  // `ws_pump` at an eighth of a broadcast because of it.
  TsArray *out;
  // The one write in flight, which the socket layer allows only one of, and
  // the buffer it was using, kept for the next write rather than freed: a
  // connection settles at the high-water mark of one batch and allocates
  // nothing after that.
  TsArray *sending;
  TsArray *spare;

  // A message being assembled out of a fragmented one. `frag_op` is zero when
  // there is none, which no data opcode is.
  unsigned char *frag;
  size_t frag_len, frag_cap;
  int32_t frag_op;

  // The rooms this socket has joined, which is what `publish` sends to.
  //
  // A small array of strings rather than a table: a socket is in one or two
  // rooms and a publish walks the server's own list of sockets anyway, so what
  // this has to answer is "is this one of mine", which a handful of compares
  // does faster than a hash.
  TsString **topics;
  int32_t topic_count;
  int32_t topic_cap;

  // permessage-deflate, RFC 7692, where the handshake agreed on it.
  //
  // One raw deflate stream per direction, held open across messages and
  // flushed at the end of each: that is what the extension is, and the four
  // bytes taken off the end of a flush are the empty stored block zlib writes
  // there, which the peer puts back before it inflates. Resetting a stream
  // between messages is what "no context takeover" asks for, and it costs the
  // ratio a long conversation would otherwise gain.
  TsZRaw *deflate;
  TsZRaw *inflate;
  int32_t pmd;
  int32_t pmd_reset_out;
  int32_t pmd_reset_in;
  int32_t pmd_bits_out;
  int32_t pmd_bits_in;
  int64_t pmd_threshold;
  // Whether the message being assembled arrived compressed, which only its
  // first frame says.
  int32_t frag_deflated;

  // The bounds this socket holds its peer to, and the four flags a
  // `WebSocketServer` may set. Every one of them is `ws`'s, and a client
  // socket gets the defaults: `new WebSocket` has no options bag of its own
  // here beyond the record layer's.
  int64_t max_payload;
  int64_t max_fragments;
  int64_t max_buffered;
  // Frames in the message being assembled, and reads since the last whole
  // frame came out. Both reset where the thing they count finishes.
  int64_t fragments;
  int64_t buffered;
  // Whether an incoming ping is answered without the program being asked,
  // which the standard requires of an endpoint and `ws` lets a server turn
  // off; whether a text message that is not valid UTF-8 fails the connection;
  // and whether more than one message may be delivered in a turn.
  int32_t auto_pong;
  int32_t skip_utf8;
  int32_t sync_events;
  // How long the close handshake is waited for, and the timer waiting.
  double close_timeout;
  TsPromise *close_timer;
  // An event waiting for a turn of its own, which is what `sync_events` off
  // means. Nothing is parsed while one is outstanding, so the next message
  // cannot overtake the one that has not been delivered.
  int32_t deferring;

  // The handshake. A client holds what it expects back; a server holds
  // nothing, having already answered.
  char expect[32];
  unsigned char *pre;
  size_t pre_len;

  TsString *url;
  TsString *protocol;
  // What the handshake agreed to speak on top of the framing, as the header
  // value both ends settled on, or the empty string where they agreed nothing.
  TsString *extensions;
  // The close handshake: what was sent, what arrived, and whether both ends
  // have said it. A close that this end started still waits for the peer's
  // answer, which is what `WS_CLOSING` is.
  int32_t close_sent;
  int32_t close_code;
  TsString *close_reason;
  int32_t clean;
  // Set on the end that answered a close and must hang up once its answer is
  // on the wire, which RFC 6455 5.5.1 makes the server's job: "the server MUST
  // close the underlying TCP connection immediately; the client SHOULD wait
  // for the server to close the connection". The answer is queued rather than
  // written, so this is what carries the decision to `ws_write_settled`.
  int32_t close_after_write;

  // Which of `MessageEvent.data`'s two binary shapes this socket hands over,
  // which the standard makes a property of the socket rather than of the
  // message. Node defaults to "blob", read off `new WebSocket(url)` rather
  // than assumed, and zero is that.
  int32_t binary_type;

  TsListener *on_open;
  TsListener *on_message;
  TsListener *on_close;
  TsListener *on_error;
  // The two control frames a program may want to see. An incoming ping is
  // answered here whether or not anything is listening, which is what the
  // standard requires of an endpoint; the listener is told as well, because a
  // program measuring liveness has no other way to know one arrived.
  TsListener *on_ping;
  TsListener *on_pong;

  // The `WebSocketServer` that accepted this socket, and where this socket is
  // on its list of open ones.
  //
  // The server holds a reference to every socket it accepted and the socket
  // holds none back: a count either way would be a cycle neither end could
  // break, and it is the server that decides when a connection is over.
  // `srv_at` is where the link to this one lives, which is what makes leaving
  // the list a pointer write rather than a walk; `runtime/http.c` links its
  // own connections the same way and for the same reason.
  struct TsWsServer *owner;
  struct TsWs *srv_next;
  struct TsWs **srv_at;
};

static void ws_pump(TsWs *w);
static void ws_fail(TsWs *w, uint16_t code, const char *why);
static void ws_finish(TsWs *w);
static void ws_close_arm(TsWs *w);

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
  if (w->watch) ts_watch_drop(w->watch);
  if (w->inbuf) ts_array_drop(w->inbuf);
  if (w->sending) ts_array_drop(w->sending);
  if (w->out) ts_array_drop(w->out);
  if (w->spare) ts_array_drop(w->spare);
  free(w->spare_step);
  if (w->url) ts_str_drop(w->url);
  if (w->protocol) ts_str_drop(w->protocol);
  if (w->extensions) ts_str_drop(w->extensions);
  if (w->close_reason) ts_str_drop(w->close_reason);
  free(w->acc);
  free(w->frag);
  free(w->pre);
  tsi_zraw_free(w->deflate);
  tsi_zraw_free(w->inflate);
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

static TsWs *ws_new(int32_t is_client) {
  TsWs *w = ts_alloc((int64_t)sizeof(TsWs));
  memset(w, 0, sizeof *w);
  w->rc = 1;
  w->kind = TS_OBJ_WS;
  w->state = WS_CONNECTING;
  w->is_client = is_client;
  w->close_code = 1006;
  w->max_payload = WS_MAX_PAYLOAD;
  w->max_fragments = WS_MAX_FRAGMENTS;
  w->max_buffered = WS_MAX_BUFFERED;
  w->auto_pong = 1;
  w->sync_events = 1;
  w->close_timeout = WS_CLOSE_TIMEOUT;
  return w;
}

// A growable byte run. `realloc` rather than the runtime allocator for the
// reason `TsBuf` uses it: nothing here is reachable from the program and
// nothing here is counted, so a block that passed through `tsi_bump_k` would
// read as a leak in `tests/leaks/`.
static void ws_reserve(unsigned char **p, size_t *cap, size_t want) {
  if (*cap >= want) return;
  size_t n = *cap ? *cap : 1024;
  while (n < want) n *= 2;
  unsigned char *fresh = realloc(*p, n);
  if (!fresh) trap("out of memory holding a WebSocket frame");
  *p = fresh;
  *cap = n;
}

// Room for `n` more bytes in what is going out, answered as the pointer to
// write through. The array is made on the first frame, so a socket nobody
// sends on carries no buffer at all.
static unsigned char *ws_out_tip(TsWs *w, size_t n) {
  if (!w->out) w->out = ts_array_new(1, 0, NULL);
  tsi_array_reserve(w->out, w->out->len + (int64_t)n);
  return (unsigned char *)w->out->data + w->out->len;
}

static void ws_out_put(TsWs *w, const void *src, size_t n) {
  if (!n) return;
  unsigned char *dst = ws_out_tip(w, n);
  tsi_copy_small((char *)dst, (const char *)src, n);
  w->out->len += (int64_t)n;
}

static int64_t ws_out_len(const TsWs *w) { return w->out ? w->out->len : 0; }

static void ws_put(unsigned char **p, size_t *len, size_t *cap,
                   const void *src, size_t n) {
  if (!n) return;
  ws_reserve(p, cap, *len + n);
  memcpy(*p + *len, src, n);
  *len += n;
}

// ------------------------------------------------ permessage-deflate (RFC 7692)
//
// The extension is one raw deflate stream per direction held open across
// messages. A message is deflated, flushed, and the four bytes of empty stored
// block a flush ends with are dropped; the peer appends them back before it
// inflates. The first frame of a compressed message carries RSV1 and its
// continuations do not, which is why only the first is asked.
//
// What the two ends negotiate is four parameters, and the ones that matter are
// the two "no context takeover" flags. Keeping the window between messages is
// what makes a chat room compress well, a second "Hello World!" costing a few
// bits rather than a few dozen bytes; turning it off costs that and buys a
// server thirty-two kilobytes fewer per connection.

// What a server decided for a handshake, filled by the hook and read by
// `tsi_ws_adopt` on the next line.
typedef struct WsPmd {
  int32_t on;
  int32_t reset_out;
  int32_t reset_in;
  int32_t bits_out;
  int32_t bits_in;
  int64_t threshold;
} WsPmd;

// One parameter out of an offer, as the name and the value it was given.
// Answers zero at the end of the element.
static int pmd_param(const char **at, const char *end, const char **name,
                     size_t *nlen, const char **val, size_t *vlen) {
  const char *p = *at;
  while (p < end && (*p == ' ' || *p == '\t' || *p == ';')) p++;
  if (p >= end) return 0;
  const char *ns = p;
  while (p < end && *p != '=' && *p != ';' && *p != ' ' && *p != '\t') p++;
  *name = ns;
  *nlen = (size_t)(p - ns);
  *val = NULL;
  *vlen = 0;
  while (p < end && (*p == ' ' || *p == '\t')) p++;
  if (p < end && *p == '=') {
    p++;
    while (p < end && (*p == ' ' || *p == '\t')) p++;
    int quoted = p < end && *p == '"';
    if (quoted) p++;
    const char *vs = p;
    while (p < end && *p != ';' && (quoted ? *p != '"' : (*p != ' ' && *p != '\t'))) p++;
    *val = vs;
    *vlen = (size_t)(p - vs);
    if (quoted && p < end) p++;
  }
  while (p < end && *p != ';') p++;
  *at = p;
  return 1;
}

static int pmd_is(const char *p, size_t n, const char *want) {
  size_t w = strlen(want);
  return n == w && memcmp(p, want, n) == 0;
}

static int pmd_num(const char *p, size_t n, int fallback) {
  if (!p || !n) return fallback;
  int v = 0;
  for (size_t i = 0; i < n; i++) {
    if (p[i] < '0' || p[i] > '9') return fallback;
    v = v * 10 + (p[i] - '0');
  }
  return v;
}

// The server's half of the negotiation: the first offer of `permessage-deflate`
// this end can accept, and the parameters it answers with.
//
// `ws` walks every element and takes the first it can live with, which is what
// the field's grammar means by a list of alternatives. What decides is the two
// window sizes: a client that asked for a server window smaller than this end
// will use is refused rather than lied to.
static int ws_pmd_negotiate(const char *offer, size_t n, int want_reset_out,
                            int want_reset_in, int bits_out, int bits_in,
                            int64_t threshold, WsPmd *out, char *resp,
                            size_t cap, size_t *resp_len) {
  memset(out, 0, sizeof *out);
  *resp_len = 0;
  const char *p = offer;
  const char *end = offer + n;
  while (p < end) {
    // One element of the list, which is a name and its parameters.
    const char *elem = p;
    while (p < end && *p != ',') p++;
    const char *elem_end = p;
    if (p < end) p++;
    const char *q = elem;
    while (q < elem_end && (*q == ' ' || *q == '\t')) q++;
    const char *ns = q;
    while (q < elem_end && *q != ';' && *q != ' ' && *q != '\t') q++;
    if (!pmd_is(ns, (size_t)(q - ns), "permessage-deflate")) continue;

    int their_reset_out = 0;
    int their_reset_in = 0;
    int their_bits_out = 15;
    int their_bits_in = 0;
    int asked_bits_in = 0;
    int ok = 1;
    const char *at = q;
    const char *name;
    const char *val;
    size_t nlen;
    size_t vlen;
    while (at < elem_end && pmd_param(&at, elem_end, &name, &nlen, &val, &vlen)) {
      if (pmd_is(name, nlen, "server_no_context_takeover")) their_reset_out = 1;
      else if (pmd_is(name, nlen, "client_no_context_takeover")) their_reset_in = 1;
      else if (pmd_is(name, nlen, "server_max_window_bits")) {
        their_bits_out = pmd_num(val, vlen, 15);
      } else if (pmd_is(name, nlen, "client_max_window_bits")) {
        asked_bits_in = 1;
        their_bits_in = pmd_num(val, vlen, 15);
      } else {
        // A parameter this end does not know makes the offer unacceptable,
        // which is what the specification says and what stops a peer thinking
        // something was agreed that was not.
        ok = 0;
      }
      if (at < elem_end && *at == ';') at++;
    }
    if (!ok) continue;
    // A client that bounded the server's window below what this end wants is
    // not answerable: this offer is skipped and the next one tried.
    if (their_bits_out < bits_out) continue;

    out->on = 1;
    out->reset_out = want_reset_out || their_reset_out;
    // The client's window may only be bounded where the client said it
    // understands the parameter at all.
    out->reset_in = want_reset_in || their_reset_in;
    out->bits_out = bits_out < their_bits_out ? bits_out : their_bits_out;
    out->bits_in = asked_bits_in && bits_in && bits_in < their_bits_in
                       ? bits_in
                       : (asked_bits_in ? their_bits_in : 15);
    out->threshold = threshold;

    // The answer, which is the name and only the parameters that were agreed.
    int len = snprintf(resp, cap, "permessage-deflate%s%s",
                       out->reset_out ? "; server_no_context_takeover" : "",
                       out->reset_in ? "; client_no_context_takeover" : "");
    if (len < 0 || (size_t)len >= cap) return 0;
    size_t used = (size_t)len;
    if (out->bits_out < 15) {
      int k = snprintf(resp + used, cap - used, "; server_max_window_bits=%d",
                       out->bits_out);
      if (k < 0 || used + (size_t)k >= cap) return 0;
      used += (size_t)k;
    }
    if (asked_bits_in && out->bits_in < 15) {
      int k = snprintf(resp + used, cap - used, "; client_max_window_bits=%d",
                       out->bits_in);
      if (k < 0 || used + (size_t)k >= cap) return 0;
      used += (size_t)k;
    }
    *resp_len = used;
    return 1;
  }
  return 0;
}

// The four bytes a `Z_SYNC_FLUSH` ends with, which the wire does not carry and
// which a reader puts back before it inflates.
static const unsigned char WS_PMD_TAIL[4] = {0x00, 0x00, 0xFF, 0xFF};

// ------------------------------------------------------------ the handshake


// The answer to a key, which is the whole of what the handshake proves: both
// ends compute it and a client that gets a different one refuses the
// connection. `out` takes 29 bytes.
static void ws_accept_of(const char *key, size_t key_len, char *out) {
  unsigned char buf[128];
  size_t n = key_len < 64 ? key_len : 64;
  memcpy(buf, key, n);
  memcpy(buf + n, WS_GUID, sizeof WS_GUID - 1);
  unsigned char digest[SHA_DIGEST_LENGTH];
  SHA1(buf, n + sizeof WS_GUID - 1, digest);
  tsi_base64_bytes(digest, sizeof digest, out);
}

// ---------------------------------------------------------------- the events

// A string over bytes that arrived from outside the program, or NULL where
// they are not valid UTF-8. The standard says a text message that is not is a
// connection failed rather than a substitution, which is the one place this
// runtime refuses bytes a `TextDecoder` would have replaced.
static TsString *ws_str_utf8(const char *p, size_t n) {
  int64_t u16 = tsi_utf8_measure(p, n);
  if (u16 < 0) return NULL;
  char *out = tsi_bump_k(n + 1, TS_K_STR_DATA);
  if (n) memcpy(out, p, n);
  out[n] = '\0';
  return tsi_str_known(out, (int64_t)n, u16);
}

// --------------------------------------------- the standard event spelling
//
// A listener registered with `addEventListener` or through an `on*` setter
// takes an event object where a `ws`-shaped one takes the same information
// positionally. Both are on the one list, so which of the two a listener is
// travels with it and they run in the order they were registered in;
// `runtime/emitter.c` walks that list and asks here for the object, at most
// once per emit and only where a listener wants one.
//
// So an `on("message")` socket allocates nothing extra, which is what the
// broadcast benchmark measures, and an `onmessage` one allocates one event.
typedef struct WsEvent {
  TsWs *w;
  TsArray *bytes;
  int bin;
  // Held by the emit that is running, which handed the same object to the
  // positional listeners.
  void *error;
} WsEvent;

// The scheme, host and port this socket connected to, which is what node
// fills `MessageEvent.origin` with: everything before the path. A socket a
// server accepted has no URL of its own and answers the empty string, node
// having no server for that to disagree with.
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

// Which of `data`'s three a message is: text is a string, and binary is
// whichever of the other two `binaryType` names.
static void *ws_message_event(void *ctx) {
  WsEvent *e = ctx;
  const char *p = e->bytes->data;
  int64_t n = e->bytes->len;
  TsString *origin = ws_origin(e->w);
  int32_t kind = TS_EVDATA_STRING;
  void *data;
  if (!e->bin) {
    TsString *text = ws_str_utf8(p, (size_t)n);
    data = text ? text : ts_str_new_lit("");
  } else if (e->w->binary_type == WS_BINARY_ARRAYBUFFER) {
    kind = TS_EVDATA_BUFFER;
    data = tsi_buffer_of(p, n);
  } else {
    kind = TS_EVDATA_BLOB;
    data = tsi_blob_of(p, n, NULL);
  }
  TsEvent *ev = tsi_message_event(kind, data, origin, NULL);
  // The event took a reference of its own to both, so these are this
  // function's to give back.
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

// `message` is empty, which is node's: undici fills neither it nor the
// `Error` it hands over, and `new WebSocket("ws://127.0.0.1:9/")` answers
// `""` for both against node 26. What this end knows about the failure is in
// the `Error`, which is the same object the `ws` spelling's `error` listener
// is handed and is where a program that wants the reason reads it.
static void *ws_error_event(void *ctx) {
  WsEvent *e = ctx;
  return tsi_error_event(NULL, e->error);
}

static void ws_event_drop(void *ev) { ts_event_drop(ev); }

static void ws_emit_error(TsWs *w, const char *msg) {
  if (!tsi_listening(w->on_error)) return;
  // Lent, as every emitted argument is: a listener that keeps the error takes
  // its own reference, and so does the event built for one that wants it.
  void *err = tsi_error_new(msg);
  WsEvent e = {.w = w, .bytes = NULL, .bin = 0, .error = err};
  tsi_emit1_at(&w->on_error, err, ws_error_event, ws_event_drop,
               tsi_event_phase, &e);
  if (err && tsi_error_ops) tsi_error_ops->drop(err);
}

// The terminal state, which is where the listener lists go back.
//
// A listener that captured its own socket is a reference from the socket to
// itself, which is what every echo written against this looks like. Releasing
// the lists here rather than waiting for a count that will not fall is the
// same rule `net.Socket` follows and the reason `tests/leaks/` can measure
// one at two sizes.
static void ws_server_forget(struct TsWsServer *s, TsWs *w);

static void ws_finish(TsWs *w) {
  if (w->state == WS_CLOSED) return;
  w->state = WS_CLOSED;
  // A reference for the length of this. Leaving the server's `clients` set
  // releases the one that set held, which may be the last: nothing below would
  // otherwise be reading a live socket.
  ts_ws_dup(w);
  if (w->close_timer) {
    tsi_timer_cancel(w->close_timer);
    ts_promise_drop(w->close_timer);
    w->close_timer = NULL;
  }
  if (w->owner) {
    struct TsWsServer *s = w->owner;
    w->owner = NULL;
    ws_server_forget(s, w);
  }
  if (w->watch) {
    TsPromise *p = ts_socket_close(w->watch);
    if (p) ts_promise_drop(p);
  }
  if (tsi_listening(w->on_close)) {
    TsString *reason = w->close_reason ? w->close_reason : ts_str_new_lit("");
    ts_str_dup(reason);
    WsEvent e = {.w = w, .bytes = NULL, .bin = 0, .error = NULL};
    tsi_emit_close_at(&w->on_close, (double)w->close_code, reason,
                      ws_close_event, ws_event_drop, tsi_event_phase, &e);
    ts_str_drop(reason);
    if (!w->close_reason) ts_str_drop(reason);
  }
  tsi_listeners_free(&w->on_open);
  tsi_listeners_free(&w->on_message);
  tsi_listeners_free(&w->on_close);
  tsi_listeners_free(&w->on_error);
  tsi_listeners_free(&w->on_ping);
  tsi_listeners_free(&w->on_pong);
  ts_ws_drop(w);
}

// ---------------------------------------------------------------- the writer

// One frame, appended to what is waiting to go out.
//
// A client masks and a server does not, which is not a preference: RFC 6455
// requires the first and forbids the second, and each end refuses what the
// other must not send.
static void ws_frame_rsv(TsWs *w, int op, const unsigned char *payload,
                         size_t n, int fin, int rsv1) {
  unsigned char head[14];
  size_t hn = 0;
  head[hn++] =
      (unsigned char)((fin ? 0x80 : 0) | (rsv1 ? 0x40 : 0) | (op & 0x0F));
  unsigned char maskbit = w->is_client ? 0x80 : 0;
  if (n < 126) {
    head[hn++] = (unsigned char)(maskbit | n);
  } else if (n <= 0xFFFF) {
    head[hn++] = (unsigned char)(maskbit | 126);
    head[hn++] = (unsigned char)(n >> 8);
    head[hn++] = (unsigned char)(n & 0xFF);
  } else {
    head[hn++] = (unsigned char)(maskbit | 127);
    for (int i = 7; i >= 0; i--) {
      head[hn++] = (unsigned char)(n >> (unsigned)(i * 8) & 0xFF);
    }
  }
  unsigned char key[4] = {0, 0, 0, 0};
  if (w->is_client) {
    if (!RAND_bytes(key, sizeof key)) trap("no random bytes for a WebSocket mask");
    memcpy(head + hn, key, 4);
    hn += 4;
  }
  // One reservation and one copy for the whole frame. Two of each is what this
  // was, and the header half is two to fourteen bytes: a `memcpy` of a length
  // the compiler cannot see is a call into the C library that costs more than
  // the bytes it moves, which is the argument `tsi_copy_small` already makes
  // for strings and is what `perf` found at the top of a broadcast.
  unsigned char *dst = ws_out_tip(w, hn + n);
  tsi_copy_small((char *)dst, (const char *)head, hn);
  dst += hn;
  w->out->len += (int64_t)(hn + n);
  if (!n) return;
  if (w->is_client) {
    for (size_t i = 0; i < n; i++) dst[i] = (unsigned char)(payload[i] ^ key[i & 3]);
  } else {
    tsi_copy_small((char *)dst, (const char *)payload, n);
  }
}

// Everything that is not a compressed message, which is every control frame
// and every continuation.
static void ws_frame(TsWs *w, int op, const unsigned char *payload, size_t n,
                     int fin) {
  ws_frame_rsv(w, op, payload, n, fin, 0);
}

// The header a server puts in front of a payload, written into `head` and
// answered as its length.
//
// A server masks nothing, which is what makes one frame serve a whole room:
// the bytes a broadcast sends are the same for every socket, so they are built
// once here and copied rather than framed again per recipient. A client's
// frame carries a mask that is different every time and cannot be shared.
static size_t ws_head_of(int op, size_t n, unsigned char *head) {
  size_t hn = 0;
  head[hn++] = (unsigned char)(0x80 | (op & 0x0F));
  if (n < 126) {
    head[hn++] = (unsigned char)n;
  } else if (n <= 0xFFFF) {
    head[hn++] = 126;
    head[hn++] = (unsigned char)(n >> 8);
    head[hn++] = (unsigned char)(n & 0xFF);
  } else {
    head[hn++] = 127;
    for (int i = 7; i >= 0; i--) {
      head[hn++] = (unsigned char)(n >> (unsigned)(i * 8) & 0xFF);
    }
  }
  return hn;
}

// The close frame, which carries a code and an optional reason. A code below
// 1000 or in the range the specification reserves for the transport is never
// put on the wire; 1005 and 1006 mean "nothing was sent" and saying them would
// be a lie.
static void ws_send_close(TsWs *w, uint16_t code, const char *reason,
                          size_t rn) {
  if (w->close_sent) return;
  w->close_sent = 1;
  unsigned char body[125];
  size_t n = 0;
  if (code && code != 1005 && code != 1006) {
    body[0] = (unsigned char)(code >> 8);
    body[1] = (unsigned char)(code & 0xFF);
    n = 2;
    if (rn > sizeof body - 2) rn = sizeof body - 2;
    if (rn) memcpy(body + 2, reason, rn);
    n += rn;
  }
  ws_frame(w, WS_CLOSE, body, n, 1);
}

// A protocol violation, which is a close with a code and then nothing more.
static void ws_fail(TsWs *w, uint16_t code, const char *why) {
  if (w->state == WS_CLOSED) return;
  ws_emit_error(w, why);
  ws_send_close(w, code, why, strlen(why));
  w->close_code = code;
  if (w->close_reason) ts_str_drop(w->close_reason);
  w->close_reason = ts_str_new_lit(why);
  w->clean = 0;
  w->state = WS_CLOSING;
  ws_pump(w);
  ws_finish(w);
}

// ---------------------------------------------------------------- the reader

// Delivers one whole message. `bin` is what the standard calls the opcode and
// what `ws` hands a listener beside the payload.
static void ws_parse(TsWs *w);
static void ws_pump(TsWs *w);
static void ws_emit_message(TsWs *w, TsArray *bytes, int bin);

// An event held for a turn of its own, which is what `ws`'s
// `allowSynchronousEvents` turned off asks for. `kind` is which of the three
// it is, because they do not share a listener shape: a message carries the
// bytes and a flag, and a control frame carries the bytes alone.
enum { WS_LATE_MESSAGE = 0, WS_LATE_PING = 1, WS_LATE_PONG = 2 };

typedef struct WsLate {
  TsWs *w;
  TsArray *bytes;
  int32_t kind;
  int32_t bin;
} WsLate;

static void ws_late_drop(void *p) {
  WsLate *l = p;
  ts_array_drop(l->bytes);
  ts_ws_drop(l->w);
  free(l);
}

static void ws_late_run(void *p) {
  WsLate *l = p;
  TsWs *w = l->w;
  w->deferring = 0;
  if (w->state == WS_CLOSED) return;
  if (l->kind == WS_LATE_MESSAGE) {
    ws_emit_message(w, l->bytes, l->bin);
  } else {
    tsi_emit1(l->kind == WS_LATE_PING ? &w->on_ping : &w->on_pong, l->bytes);
  }
  if (w->state == WS_CLOSED) return;
  // Whatever arrived while this was waiting, which nothing was allowed to
  // parse until the event before it had been delivered.
  if (w->acc_len) ws_parse(w);
  ws_pump(w);
}

// The turn an event gets where a program asked for one apiece. `ws` calls it
// `allowSynchronousEvents` and defaults it on, its own note being that off is
// closer to the WHATWG standard and slower: what it costs here is a task and a
// pass through the loop for every message rather than a call.
static void ws_later(TsWs *w, TsArray *bytes, int32_t kind, int32_t bin) {
  WsLate *l = malloc(sizeof *l);
  if (!l) trap("out of memory delivering a WebSocket event");
  l->w = w;
  ts_ws_dup(w);
  l->bytes = bytes;
  ts_array_dup(bytes);
  l->kind = kind;
  l->bin = bin;
  w->deferring = 1;
  tsi_defer(ws_late_run, l, ws_late_drop);
}

// One message to both shapes of listener. The event is built inside the walk
// and only where something is registered for one, so the `ws` spelling costs
// exactly what it did.
static void ws_emit_message(TsWs *w, TsArray *bytes, int bin) {
  WsEvent e = {.w = w, .bytes = bytes, .bin = bin, .error = NULL};
  tsi_emit_data_at(&w->on_message, bytes, bin != 0, ws_message_event,
                   ws_event_drop, tsi_event_phase, &e);
}

static void ws_deliver(TsWs *w, const unsigned char *p, size_t n, int bin) {
  if (!tsi_listening(w->on_message)) return;
  TsArray *bytes = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(bytes->data, p, n);
  if (w->sync_events) ws_emit_message(w, bytes, bin);
  else ws_later(w, bytes, WS_LATE_MESSAGE, bin);
  ts_array_drop(bytes);
}

// One frame out of what has arrived, or zero when there is not a whole one
// yet. Answers -1 when the connection has been failed.
static int ws_one_frame(TsWs *w, size_t off, size_t *used) {
  const unsigned char *p = w->acc + off;
  size_t n = w->acc_len - off;
  if (n < 2) return 0;
  int fin = (p[0] & 0x80) != 0;
  int rsv = p[0] & 0x70;
  int op = p[0] & 0x0F;
  int masked = (p[1] & 0x80) != 0;
  uint64_t len = p[1] & 0x7F;
  size_t at = 2;
  // RSV1 is permessage-deflate's, and only where the handshake agreed on it
  // and only on the first frame of a message. Everything else is a peer
  // speaking something this end never agreed to.
  int deflated = (rsv & 0x40) != 0;
  if ((rsv & 0x30) || (deflated && !w->pmd)) {
    ws_fail(w, 1002, "a reserved bit was set and no extension was negotiated");
    return -1;
  }
  if (deflated && (op == WS_CONT || (op & 0x08))) {
    ws_fail(w, 1002, "a continuation or control frame was marked compressed");
    return -1;
  }
  if (len == 126) {
    if (n < at + 2) return 0;
    len = (uint64_t)p[at] << 8 | p[at + 1];
    at += 2;
    // The standard requires the shortest width that fits, and a peer that uses
    // a longer one is not speaking it.
    if (len < 126) {
      ws_fail(w, 1002, "a frame length was not written in its shortest form");
      return -1;
    }
  } else if (len == 127) {
    if (n < at + 8) return 0;
    len = 0;
    for (size_t i = 0; i < 8; i++) len = len << 8 | p[at + i];
    at += 8;
    if (len <= 0xFFFF) {
      ws_fail(w, 1002, "a frame length was not written in its shortest form");
      return -1;
    }
  }
  if (masked == w->is_client) {
    ws_fail(w, 1002,
            w->is_client ? "a server frame was masked"
                         : "a client frame was not masked");
    return -1;
  }
  if (w->max_payload && len > (uint64_t)w->max_payload) {
    ws_fail(w, 1009, "the frame is larger than this socket will assemble");
    return -1;
  }
  unsigned char key[4] = {0, 0, 0, 0};
  if (masked) {
    if (n < at + 4) return 0;
    memcpy(key, p + at, 4);
    at += 4;
  }
  if (n < at + len) return 0;

  int control = (op & 0x08) != 0;
  // A control frame carries at most 125 bytes and is never fragmented. Both
  // are what lets one be sent between two fragments of a message, which is the
  // case a naive reader gets wrong.
  if (control && (len > 125 || !fin)) {
    ws_fail(w, 1002, "a control frame was fragmented or too long");
    return -1;
  }
  if (op != WS_CONT && op != WS_TEXT && op != WS_BINARY && !control) {
    ws_fail(w, 1002, "the frame carried an opcode this runtime does not know");
    return -1;
  }

  unsigned char *body = w->acc + off + at;
  if (masked) {
    for (uint64_t i = 0; i < len; i++) body[i] = (unsigned char)(body[i] ^ key[i & 3]);
  }
  *used = at + (size_t)len;

  if (control) {
    if (op == WS_PING || op == WS_PONG) {
      // The answer goes first and is not conditional on anything listening:
      // an endpoint owes a pong for every ping it takes.
      // `ws`'s `autoPong`, which is on by default: an endpoint owes a pong
      // for every ping it takes, and a program that turns this off has said it
      // will answer them itself.
      if (op == WS_PING && w->auto_pong) ws_frame(w, WS_PONG, body, (size_t)len, 1);
      TsListener **list = op == WS_PING ? &w->on_ping : &w->on_pong;
      if (tsi_listening(*list)) {
        TsArray *bytes = ts_array_new(1, (int64_t)len, NULL);
        if (len) memcpy(bytes->data, body, (size_t)len);
        if (w->sync_events) {
          tsi_emit1(list, bytes);
        } else {
          ws_later(w, bytes, op == WS_PING ? WS_LATE_PING : WS_LATE_PONG, 0);
        }
        ts_array_drop(bytes);
      }
      return 1;
    }
    // A close. The code and the reason are the peer's, and this end owes it a
    // close of its own before the descriptor goes.
    uint16_t code = 1005;
    TsString *reason = NULL;
    if (len == 1) {
      ws_fail(w, 1002, "a close frame carried one byte, which is half a code");
      return -1;
    }
    if (len >= 2) {
      code = (uint16_t)(body[0] << 8 | body[1]);
      // The codes the standard reserves for the transport are never on the
      // wire, and the ranges outside what it allows are not either.
      int ok = (code >= 1000 && code <= 1003) || (code >= 1007 && code <= 1011)
               || code == 1015 || (code >= 3000 && code <= 4999);
      if (code == 1015) ok = 0;
      if (!ok) {
        ws_fail(w, 1002, "a close frame carried a code the standard reserves");
        return -1;
      }
      reason = ws_str_utf8((const char *)body + 2, (size_t)len - 2);
      if (!reason) {
        ws_fail(w, 1007, "a close reason was not valid UTF-8");
        return -1;
      }
    }
    // Both directions have now said close, and which end hangs up is not
    // which end asked. RFC 6455 5.5.1: "the server MUST close the underlying
    // TCP connection immediately; the client SHOULD wait for the server to
    // close the connection." So the direction decides it and nothing else
    // does.
    //
    // This used to turn on who started the handshake, which is the rule for a
    // *client* applied to both ends. Against node's own `WebSocket`, which
    // waits, that left the connection with nobody to hang it up: the client
    // sat in `CLOSING` until `closeTimeout` expired thirty seconds later.
    // Nothing in this repository could see it, both ends here being this
    // implementation and one of them always giving up first.
    //
    // The `close` event is about the *connection* closing and not about the
    // frame, which is why the waiting end fires it from the read that ends
    // rather than from the answer that arrives.
    w->close_code = code;
    if (w->close_reason) ts_str_drop(w->close_reason);
    w->close_reason = reason ? reason : ts_str_new_lit("");
    w->clean = 1;
    // The answer carries the code and no reason, which is what node sends and
    // what the standard allows: a reason is the initiator's to give.
    ws_send_close(w, code == 1005 ? 1000 : code, NULL, 0);
    w->state = WS_CLOSING;
    if (w->is_client) {
      // The peer's hang-up is what ends this, and a peer that never sends one
      // is what `closeTimeout` is for. Armed here as well as in `close`,
      // because the end that answered never went through `close` at all.
      ws_close_arm(w);
    } else {
      w->close_after_write = 1;
    }
    ws_pump(w);
    if (w->close_after_write && !w->writing) ws_finish(w);
    return 1;
  }

  // A data frame. `0` continues the message that is open and anything else
  // starts one, and getting either wrong is what the two checks below are.
  if (op == WS_CONT) {
    if (!w->frag_op) {
      ws_fail(w, 1002, "a continuation frame arrived with no message open");
      return -1;
    }
  } else if (w->frag_op) {
    ws_fail(w, 1002, "a data frame arrived while a message was still open");
    return -1;
  } else if (fin && !deflated) {
    // A whole message in one frame and not compressed, which is what every
    // message under the fragmenting threshold is where the handshake agreed
    // no extension, and so is nearly all of them. It is delivered
    // where it lies rather than copied into the assembly buffer first: that
    // copy bought nothing, the reader below allocates its own array anyway.
    // The check is a pass over the bytes and nothing else. Asking
    // `ws_str_utf8` was allocating a string and copying the message into it
    // purely to find out whether it decoded, and then dropping it: `perf` had
    // that at an eighth of a broadcast between the measure and the allocator.
    if (!w->skip_utf8 && op == WS_TEXT
        && tsi_utf8_measure((const char *)body, (size_t)len) < 0) {
      ws_fail(w, 1007, "a text message was not valid UTF-8");
      return -1;
    }
    ws_deliver(w, body, (size_t)len, op == WS_BINARY);
    return 1;
  } else {
    w->frag_op = op;
    w->frag_len = 0;
    w->frag_deflated = deflated;
  }
  if (w->max_payload && w->frag_len + (size_t)len > (size_t)w->max_payload) {
    ws_fail(w, 1009, "the message is larger than this socket will assemble");
    return -1;
  }
  // Frames rather than bytes, which is the other way a peer can make this
  // process work without sending much: a million empty continuations cost
  // nothing to send and are a million passes through the parser.
  if (w->max_fragments && ++w->fragments > w->max_fragments) {
    ws_fail(w, 1008, "too many message fragments");
    return -1;
  }
  ws_put(&w->frag, &w->frag_len, &w->frag_cap, body, (size_t)len);
  if (!fin) return 1;

  int bin = w->frag_op == WS_BINARY;
  const unsigned char *msg = w->frag;
  size_t mlen = w->frag_len;

  // permessage-deflate on the way in. The four bytes of empty stored block the
  // sender took off the end go back on, and the bound is what a peer can make
  // this process allocate: a kilobyte of zeroes is a few dozen bytes on the
  // wire and whatever the sender chose once inflated.
  if (w->frag_deflated) {
    if (!w->inflate) {
      w->inflate = tsi_zraw_new(0, TSI_ZWRAP_RAW, w->pmd_bits_in);
      if (!w->inflate) trap("out of memory inflating a WebSocket message");
    }
    ws_put(&w->frag, &w->frag_len, &w->frag_cap, WS_PMD_TAIL, 4);
    const unsigned char *out = NULL;
    size_t out_len = 0;
    char err[160];
    if (!tsi_zraw_run(w->inflate, w->frag, w->frag_len,
                      (size_t)w->max_payload, TSI_ZFLUSH_SYNC, &out, &out_len, err,
                      sizeof err)) {
      ws_fail(w, 1009, err);
      return -1;
    }
    if (w->pmd_reset_in) tsi_zraw_reset(w->inflate);
    msg = out;
    mlen = out_len;
  }

  // A text message has to be valid UTF-8, and the standard says a connection
  // carrying one that is not is failed rather than substituted. `ws`'s
  // `skipUTF8Validation` is what turns that off, and its own documentation
  // says to set it only where the peer is trusted: what it buys is a pass over
  // every text message that is not made.
  if (!bin && !w->skip_utf8 && tsi_utf8_measure((const char *)msg, mlen) < 0) {
    ws_fail(w, 1007, "a text message was not valid UTF-8");
    return -1;
  }
  w->frag_op = 0;
  w->frag_len = 0;
  w->fragments = 0;
  w->frag_deflated = 0;
  ws_deliver(w, msg, mlen, bin);
  return 1;
}

// Every whole frame in what has arrived, and then one compaction.
//
// The compaction used to happen before each frame rather than after the loop,
// which made a read carrying `k` frames do `k` moves of everything still
// unparsed: quadratic in the frames per read, and a chat room broadcasting to
// thirty-two clients puts thirty-two of them in one read. `perf` had 83% of
// the server in `memcpy` and this was most of it. The reader takes an offset
// instead, and what is left moves once.
//
// The invariant that comment was protecting still holds: whatever a frame's
// handler did, including ending the connection, the bytes after it are still
// here and are compacted to the front on the way out, so the next call to this
// starts where this one stopped.
static void ws_parse(TsWs *w) {
  size_t off = 0;
  while (w->state != WS_CLOSED && !w->deferring) {
    size_t used = 0;
    int r = ws_one_frame(w, off, &used);
    if (r <= 0) break;
    off += used;
  }
  if (off) {
    w->acc_len -= off;
    if (w->acc_len) memmove(w->acc, w->acc + off, w->acc_len);
  }
}

// ------------------------------------------------------- driving the socket

// One step of the socket's own sequence, and where it comes from.
//
// The object itself is kept for the next one rather than freed. A socket has
// at most a read and a write outstanding, so one spare covers the steady state
// and the allocator is not on the path of a message at all; at twenty million
// a second that `malloc` and `free` pair is measurable.
//
// The order at the end is load-bearing. The step goes back on the socket
// *before* the socket's own reference is released, because that release may be
// the last one and `ts_ws_drop` is what frees the spare.
static void step_drop(void *p) {
  WsStep *s = p;
  TsWs *w = s->w;
  ts_promise_drop(s->p);
  s->p = NULL;
  s->w = NULL;
  if (w->spare_step) free(s);
  else w->spare_step = s;
  ts_ws_drop(w);
}

static void ws_chain(TsWs *w, TsPromise *p, void (*resume)(void *)) {
  WsStep *s = w->spare_step;
  if (s) {
    w->spare_step = NULL;
  } else {
    s = malloc(sizeof *s);
    if (!s) trap("out of memory driving a WebSocket");
  }
  s->w = w;
  ts_ws_dup(w);
  s->p = p;
  ts_promise_dup(p);
  tsi_promise_continue(p, resume, s, step_drop);
}

static void ws_read_settled(void *p) {
  WsStep *st = p;
  TsWs *w = st->w;
  w->reading = 0;
  if (tsi_promise_state(st->p) == 2 || w->state == WS_CLOSED) {
    if (w->state != WS_CLOSED) {
      w->clean = 0;
      w->close_code = 1006;
      ws_finish(w);
    }
    return;
  }
  uint64_t v = ts_promise_take_value(st->p);
  double got = 0;
  memcpy(&got, &v, sizeof got);
  if (got <= 0) {
    // The peer went without a close frame, which is what 1006 means and is the
    // one code a program can see that was never on the wire.
    if (!w->clean) w->close_code = 1006;
    ws_finish(w);
    return;
  }
  ws_put(&w->acc, &w->acc_len, &w->acc_cap, w->inbuf->data, (size_t)got);
  // Reads that arrived without a whole frame coming out of them, which is
  // `ws`'s `maxBufferedChunks` counted where this parser can see it: `ws`
  // holds a list of unparsed buffers and bounds its length, and this holds one
  // byte run and bounds how many reads went into it without producing a frame.
  // Same peer, same bound, same 1008.
  size_t before = w->acc_len;
  ws_parse(w);
  if (w->state != WS_CLOSED) {
    if (w->acc_len < before) {
      w->buffered = 0;
    } else if (w->max_buffered && ++w->buffered > w->max_buffered) {
      ws_fail(w, 1008, "too many buffered chunks");
      return;
    }
  }
  ws_pump(w);
}

static void ws_write_settled(void *p) {
  WsStep *st = p;
  TsWs *w = st->w;
  w->writing = 0;
  if (w->sending) {
    // The socket has given its reference back, so this is the only one left
    // and the buffer is kept for the next write rather than freed.
    if (w->sending->rc == 1 && !w->spare) {
      w->sending->len = 0;
      w->spare = w->sending;
    } else {
      ts_array_drop(w->sending);
    }
    w->sending = NULL;
  }
  if (tsi_promise_state(st->p) == 2) {
    w->clean = 0;
    w->close_code = 1006;
    ws_finish(w);
    return;
  }
  // A close that has gone out is not the end of the connection. The closing
  // handshake ends when the *peer's* close frame arrives, and what a program
  // is told is the code and the reason that came back rather than the ones it
  // sent: node's client reports the received pair and answers with a code and
  // no reason, so an end that reported its own would disagree with every peer
  // that echoes only the code. Finishing here was that bug.
  //
  // The one end that does finish here is a server whose answer has just gone
  // out: both directions have said close, and the hang-up is its own.
  if (w->close_after_write && !ws_out_len(w)) {
    ws_finish(w);
    return;
  }
  ws_pump(w);
}

// One turn: everything queued goes out, and a read is started if there is not
// one outstanding. The socket layer allows one operation per direction, which
// is what the two flags are.
static void ws_pump(TsWs *w) {
  if (w->state == WS_CLOSED || !w->watch) return;
  if (!w->writing && ws_out_len(w)) {
    // Handed over rather than copied. The buffer this was filling becomes the
    // one in flight, and the next frame goes into the one the last write gave
    // back.
    w->sending = w->out;
    w->out = w->spare;
    w->spare = NULL;
    if (w->out) w->out->len = 0;
    w->writing = 1;
    TsPromise *p = ts_socket_write(w->watch, w->sending);
    ws_chain(w, p, ws_write_settled);
    ts_promise_drop(p);
  }
  if (!w->reading && w->state != WS_CLOSED) {
    if (!w->inbuf) w->inbuf = ts_array_new(1, WS_READ_CHUNK, NULL);
    w->reading = 1;
    TsPromise *p = ts_socket_read(w->watch, w->inbuf);
    ws_chain(w, p, ws_read_settled);
    ts_promise_drop(p);
  }
}

// -------------------------------------------------------------- the client

// `ws://host:port/path`, split by hand.
//
// `ada` parses these and is not reached: it is 4.7 seconds of build and half a
// megabyte linked, and what a WebSocket needs of a URL is a host, a port and a
// target. A scheme that is neither `ws` nor `wss` is refused by name, which is
// what node does with anything else here.
typedef struct WsUrl {
  int secure;
  char host[256];
  int port;
  char target[1024];
} WsUrl;

static int ws_split(TsString *url, WsUrl *out) {
  const char *d = tsi_bytes(url);
  size_t n = (size_t)url->len;
  size_t i = 0;
  if (n >= 6 && memcmp(d, "wss://", 6) == 0) {
    out->secure = 1;
    out->port = 443;
    i = 6;
  } else if (n >= 5 && memcmp(d, "ws://", 5) == 0) {
    out->secure = 0;
    out->port = 80;
    i = 5;
  } else {
    return 0;
  }
  size_t hs = i;
  while (i < n && d[i] != '/' && d[i] != ':' && d[i] != '?' && d[i] != '#') i++;
  size_t hn = i - hs;
  if (!hn || hn >= sizeof out->host) return 0;
  memcpy(out->host, d + hs, hn);
  out->host[hn] = '\0';
  if (i < n && d[i] == ':') {
    i++;
    int port = 0;
    size_t digits = 0;
    while (i < n && d[i] >= '0' && d[i] <= '9') {
      port = port * 10 + (d[i] - '0');
      if (port > 65535) return 0;
      digits++;
      i++;
    }
    if (!digits) return 0;
    out->port = port;
  }
  size_t left = n - i;
  // The fragment is never sent, which is true of every scheme.
  for (size_t k = i; k < n; k++) {
    if (d[k] == '#') {
      left = k - i;
      break;
    }
  }
  if (!left) {
    memcpy(out->target, "/", 2);
    return 1;
  }
  if (left >= sizeof out->target) return 0;
  memcpy(out->target, d + i, left);
  out->target[left] = '\0';
  if (out->target[0] != '/') return 0;
  return 1;
}

// The upgrade request, which is a fixed six fields rather than the general
// writer in `httpc.c`. It is written here on purpose: an upgraded connection
// must never go back to that file's pool, and a request that is answered with
// a 101 has no body to read, which is the whole of what the pool and the
// response reader are for.
static void ws_write_handshake(TsWs *w, const WsUrl *u, TsString *protocols) {
  unsigned char nonce[16];
  if (!RAND_bytes(nonce, sizeof nonce)) trap("no random bytes for a WebSocket key");
  char key[32];
  tsi_base64_bytes(nonce, sizeof nonce, key);
  ws_accept_of(key, strlen(key), w->expect);

  char head[2048];
  int n = snprintf(head, sizeof head,
                   "GET %s HTTP/1.1\r\n"
                   "Host: %s%s%d\r\n"
                   "Upgrade: websocket\r\n"
                   "Connection: Upgrade\r\n"
                   "Sec-WebSocket-Key: %s\r\n"
                   "Sec-WebSocket-Version: 13\r\n",
                   u->target, u->host,
                   (u->secure ? u->port == 443 : u->port == 80) ? "" : ":",
                   (u->secure ? u->port == 443 : u->port == 80) ? 0 : u->port,
                   key);
  if (n < 0 || (size_t)n >= sizeof head) trap("a WebSocket handshake is too long");
  ws_out_put(w, head, (size_t)n);
  if (protocols && protocols->len) {
    ws_out_put(w, "Sec-WebSocket-Protocol: ", 24);
    ws_out_put(w, tsi_bytes(protocols),
           (size_t)protocols->len);
    ws_out_put(w, "\r\n", 2);
  }
  // permessage-deflate, where the program asked for it. `client_max_window_bits`
  // with no value is how a client says it understands the parameter at all,
  // which is what lets a server bound the window it has to keep: `ws` offers
  // exactly this and a server that answers without it has declined to.
  if (w->pmd) {
    ws_out_put(w, "Sec-WebSocket-Extensions: permessage-deflate; "
                  "client_max_window_bits\r\n", 70);
  }
  ws_out_put(w, "\r\n", 2);
}

// A header's value in a response, folded for the name and returned as a slice.
static const char *ws_header(const char *head, size_t n, const char *name,
                             size_t *out_len) {
  size_t nn = strlen(name);
  size_t i = 0;
  // Past the status line.
  while (i < n && head[i] != '\n') i++;
  if (i < n) i++;
  while (i < n) {
    size_t start = i;
    while (i < n && head[i] != '\n') i++;
    size_t end = i;
    if (end > start && head[end - 1] == '\r') end--;
    if (end == start) break;
    const char *colon = memchr(head + start, ':', end - start);
    if (colon) {
      size_t len = (size_t)(colon - (head + start));
      if (len == nn) {
        size_t k = 0;
        while (k < nn && (head[start + k] | 32) == (name[k] | 32)) k++;
        if (k == nn) {
          const char *v = colon + 1;
          const char *ve = head + end;
          while (v < ve && (*v == ' ' || *v == '\t')) v++;
          while (ve > v && (ve[-1] == ' ' || ve[-1] == '\t')) ve--;
          *out_len = (size_t)(ve - v);
          return v;
        }
      }
    }
    if (i < n) i++;
  }
  *out_len = 0;
  return NULL;
}

// The response, which is either a 101 with the right accept key or a failure.
// Answers 1 when the handshake completed, 0 when more bytes are needed, and -1
// when the connection has been failed.
static int ws_check_response(TsWs *w, size_t *used) {
  const char *d = (const char *)w->acc;
  size_t n = w->acc_len;
  const char *end = NULL;
  for (size_t i = 0; i + 3 < n; i++) {
    if (d[i] == '\r' && d[i + 1] == '\n' && d[i + 2] == '\r' && d[i + 3] == '\n') {
      end = d + i + 4;
      break;
    }
  }
  if (!end) {
    if (n > 65536) {
      ws_fail(w, 1002, "the server's handshake response has no end of headers");
      return -1;
    }
    return 0;
  }
  size_t head_len = (size_t)(end - d);
  *used = head_len;
  if (head_len < 12 || memcmp(d, "HTTP/1.1 101", 12) != 0) {
    ws_emit_error(w, "the server did not answer 101 Switching Protocols");
    w->close_code = 1006;
    w->clean = 0;
    ws_finish(w);
    return -1;
  }
  size_t vn = 0;
  const char *v = ws_header(d, head_len, "sec-websocket-accept", &vn);
  size_t want = strlen(w->expect);
  if (!v || vn != want || memcmp(v, w->expect, want) != 0) {
    ws_emit_error(w, "the server's Sec-WebSocket-Accept did not match the key");
    w->close_code = 1006;
    w->clean = 0;
    ws_finish(w);
    return -1;
  }
  const char *proto = ws_header(d, head_len, "sec-websocket-protocol", &vn);
  if (proto && vn) {
    if (w->protocol) ts_str_drop(w->protocol);
    w->protocol = ws_str_utf8(proto, vn);
    if (!w->protocol) w->protocol = ts_str_new_lit("");
  }
  // What the server agreed to, which is what decides whether this end
  // compresses at all. A server that answered nothing has declined the offer,
  // and a client that kept compressing after that would be sending frames the
  // peer must fail the connection over.
  const char *ext = ws_header(d, head_len, "sec-websocket-extensions", &vn);
  if (w->pmd) {
    w->pmd = 0;
    if (ext && vn) {
      // The two directions are named from the server's side, so what this end
      // resets is the *client* half of the pair.
      const char *at = ext;
      const char *ee = ext + vn;
      const char *name;
      const char *val;
      size_t nlen;
      size_t vlen;
      const char *q = at;
      while (q < ee && *q != ';' && *q != ' ' && *q != '\t') q++;
      if (pmd_is(at, (size_t)(q - at), "permessage-deflate")) {
        w->pmd = 1;
        w->pmd_bits_out = 15;
        w->pmd_bits_in = 15;
        at = q;
        while (at < ee && pmd_param(&at, ee, &name, &nlen, &val, &vlen)) {
          if (pmd_is(name, nlen, "server_no_context_takeover")) w->pmd_reset_in = 1;
          else if (pmd_is(name, nlen, "client_no_context_takeover")) w->pmd_reset_out = 1;
          else if (pmd_is(name, nlen, "server_max_window_bits")) {
            w->pmd_bits_in = pmd_num(val, vlen, 15);
          } else if (pmd_is(name, nlen, "client_max_window_bits")) {
            w->pmd_bits_out = pmd_num(val, vlen, 15);
          } else {
            // A parameter this end did not offer is a server answering
            // something that was never on the table.
            w->pmd = 0;
            break;
          }
          if (at < ee && *at == ';') at++;
        }
      }
      if (w->pmd) {
        if (w->extensions) ts_str_drop(w->extensions);
        w->extensions = ws_str_utf8(ext, vn);
      }
    }
  } else if (ext && vn) {
    ws_emit_error(w, "the server answered an extension that was never offered");
    w->close_code = 1006;
    w->clean = 0;
    ws_finish(w);
    return -1;
  }
  w->state = WS_OPEN;
  WsEvent open = {.w = w, .bytes = NULL, .bin = 0, .error = NULL};
  tsi_emit0_at(&w->on_open, ws_open_event, ws_event_drop, tsi_event_phase,
               &open);
  return 1;
}

// The client's read loop before the handshake has finished, which is the one
// place the bytes are not frames.
static void ws_client_read_settled(void *p) {
  WsStep *st = p;
  TsWs *w = st->w;
  w->reading = 0;
  if (tsi_promise_state(st->p) == 2 || w->state == WS_CLOSED) {
    if (w->state != WS_CLOSED) {
      w->close_code = 1006;
      w->clean = 0;
      ws_emit_error(w, "the connection closed during the handshake");
      ws_finish(w);
    }
    return;
  }
  uint64_t v = ts_promise_take_value(st->p);
  double got = 0;
  memcpy(&got, &v, sizeof got);
  if (got <= 0) {
    w->close_code = 1006;
    w->clean = 0;
    ws_emit_error(w, "the server closed before answering the handshake");
    ws_finish(w);
    return;
  }
  ws_put(&w->acc, &w->acc_len, &w->acc_cap, w->inbuf->data, (size_t)got);
  size_t used = 0;
  int r = ws_check_response(w, &used);
  if (r < 0) return;
  if (r == 0) {
    // More of the response. The read is started again here rather than by
    // `ws_pump`, which would parse what is left as frames.
    w->reading = 1;
    TsPromise *rp = ts_socket_read(w->watch, w->inbuf);
    ws_chain(w, rp, ws_client_read_settled);
    ts_promise_drop(rp);
    return;
  }
  // Whatever came after the headers is already the first frames.
  memmove(w->acc, w->acc + used, w->acc_len - used);
  w->acc_len -= used;
  ws_parse(w);
  ws_pump(w);
}

static void ws_connected(void *p) {
  WsStep *st = p;
  TsWs *w = st->w;
  if (tsi_promise_state(st->p) == 2) {
    w->close_code = 1006;
    w->clean = 0;
    ws_emit_error(w, "the connection could not be opened");
    ws_finish(w);
    return;
  }
  uint64_t v = ts_promise_take_value(st->p);
  void *sock;
  memcpy(&sock, &v, sizeof sock);
  if (!sock) {
    w->close_code = 1006;
    w->clean = 0;
    ws_emit_error(w, "the connection could not be opened");
    ws_finish(w);
    return;
  }
  // `ts_promise_take_value` hands over a reference already taken, so this is
  // the socket's owner from here and there is nothing more to count. Taking a
  // second one leaked a watcher a connection, which `tests/leaks/` reads at
  // two sizes and nothing else could see: the socket still worked.
  w->watch = sock;
  if (!w->inbuf) w->inbuf = ts_array_new(1, WS_READ_CHUNK, NULL);
  // The request is already queued; this is the write that sends it and the
  // read that takes the answer.
  if (ws_out_len(w)) {
    w->sending = w->out;
    w->out = w->spare;
    w->spare = NULL;
    if (w->out) w->out->len = 0;
    w->writing = 1;
    TsPromise *wp = ts_socket_write(w->watch, w->sending);
    ws_chain(w, wp, ws_write_settled);
    ts_promise_drop(wp);
  }
  w->reading = 1;
  TsPromise *rp = ts_socket_read(w->watch, w->inbuf);
  ws_chain(w, rp, ws_client_read_settled);
  ts_promise_drop(rp);
}

// The plain connector. `ws://` opens an ordinary socket and nothing here
// reaches the record layer.
static TsPromise *ws_open_plain(const char *host, int port, TsString *h) {
  (void)h;
  TsString *hs = ts_str_new_lit(host);
  TsPromise *p = ts_connect_async(hs, (double)port);
  ts_str_drop(hs);
  return p;
}

// **The one function in this file that names anything in `tls.c`.**
//
// `wss://` is a record layer over the same socket, and the scheme is in the
// URL, so which of the two a program links is decided by what it writes rather
// than by this file. `ts_fetch` is the same exception in `httpc.c` and for the
// same reason.
void *ts_tlsctx_new(TsString *cert, TsString *key, TsString *ca, TsString *alpn,
                    int32_t reject_unauthorized, int32_t is_server);
TsPromise *tsi_tls_connect(TsString *host, double port, void *ctx,
                           TsString *servername);

static void *ws_tls_ctx;

static TsPromise *ws_open_tls(const char *host, int port, void *ctx,
                              TsString *servername) {
  if (!ctx) {
    // The default, which verifies against the platform's roots and is made
    // once: a program opening many sockets to the same place pays for one.
    if (!ws_tls_ctx) {
      ws_tls_ctx = ts_tlsctx_new(NULL, NULL, NULL, NULL, 1, 0);
      if (!ws_tls_ctx) return NULL;
    }
    ctx = ws_tls_ctx;
  }
  TsString *hs = ts_str_new_lit(host);
  TsString *name = servername ? servername : hs;
  TsPromise *p = tsi_tls_connect(hs, (double)port, ctx, name);
  ts_str_drop(hs);
  return p;
}

void *ts_ws_connect(TsString *url, TsString *protocols, void *ctx,
                    TsString *servername, int32_t deflate) {
  WsUrl u;
  memset(&u, 0, sizeof u);
  if (!ws_split(url, &u)) {
    tsi_throw_named(
        "SyntaxError",
        "a WebSocket URL has to be `ws://host[:port][/path]` or the `wss` form");
  }
  TsWs *w = ws_new(1);
  ts_str_dup(url);
  w->url = url;
  // `ws`'s `perMessageDeflate` on a client, which is what decides whether the
  // handshake offers the extension at all. The parameters the server answers
  // with are what settles the rest.
  w->pmd = deflate != 0;
  w->pmd_threshold = 1024;
  ws_write_handshake(w, &u, protocols);
  TsPromise *p = u.secure ? ws_open_tls(u.host, u.port, ctx, servername)
                          : ws_open_plain(u.host, u.port, url);
  if (!p) {
    w->close_code = 1006;
    ws_finish(w);
    return w;
  }
  ws_chain(w, p, ws_connected);
  ts_promise_drop(p);
  return w;
}

// -------------------------------------------------------------- the server

// A connection the HTTP server has finished with, handed over with whatever it
// read past the request. The descriptor, the record layer and the leftover
// bytes all move; nothing is copied twice and nothing is read again.
//
// The 101 is written here rather than by `http.c` because the accept key is
// this file's arithmetic, and because a server that answered the upgrade and
// then failed to hand the descriptor over would leave a client waiting on a
// connection nobody owns.
void *tsi_ws_adopt(int fd, void *tls, const TsTlsOps *ops, const char *key,
                   size_t key_len, const char *protocol, size_t protocol_len,
                   const char *ext, size_t ext_len, const char *rest,
                   size_t rest_len) {
  TsWs *w = ws_new(0);
  w->watch = tsi_watch_adopt(fd);
  if (tls && ops) tsi_watch_set_tls(w->watch, tls, ops);
  char accept[32];
  ws_accept_of(key, key_len, accept);
  char head[512];
  int n = snprintf(head, sizeof head,
                   "HTTP/1.1 101 Switching Protocols\r\n"
                   "Upgrade: websocket\r\n"
                   "Connection: Upgrade\r\n"
                   "Sec-WebSocket-Accept: %s\r\n",
                   accept);
  if (n < 0 || (size_t)n >= sizeof head) trap("a WebSocket handshake is too long");
  ws_out_put(w, head, (size_t)n);
  if (protocol && protocol_len) {
    ws_out_put(w, "Sec-WebSocket-Protocol: ", 24);
    ws_out_put(w, protocol, protocol_len);
    ws_out_put(w, "\r\n", 2);
    w->protocol = ws_str_utf8(protocol, protocol_len);
  }
  if (ext && ext_len) {
    ws_out_put(w, "Sec-WebSocket-Extensions: ", 26);
    ws_out_put(w, ext, ext_len);
    ws_out_put(w, "\r\n", 2);
    w->extensions = ws_str_utf8(ext, ext_len);
  }
  ws_out_put(w, "\r\n", 2);
  if (rest_len) ws_put(&w->acc, &w->acc_len, &w->acc_cap, rest, rest_len);
  w->state = WS_OPEN;
  w->url = ts_str_new_lit("");
  return w;
}

// The turn after the program has been handed the socket, so that a listener it
// registers on the line after `upgrade` is already there when the first frame
// arrives.
void tsi_ws_start(void *p) {
  TsWs *w = p;
  if (w->state == WS_CLOSED) return;
  WsEvent open = {.w = w, .bytes = NULL, .bin = 0, .error = NULL};
  tsi_emit0_at(&w->on_open, ws_open_event, ws_event_drop, tsi_event_phase,
               &open);
  if (w->acc_len) ws_parse(w);
  ws_pump(w);
}

// ------------------------------------------------------------- the surface

int32_t ts_ws_ready_state(TsWs *w) { return w->state; }

TsString *ts_ws_url(TsWs *w) {
  if (!w->url) return ts_str_new_lit("");
  ts_str_dup(w->url);
  return w->url;
}

TsString *ts_ws_protocol(TsWs *w) {
  if (!w->protocol) return ts_str_new_lit("");
  ts_str_dup(w->protocol);
  return w->protocol;
}

// What the handshake agreed to speak on top of the framing, which is the
// `Sec-WebSocket-Extensions` value both ends settled on and is the empty
// string where they settled nothing. Today that is `permessage-deflate` with
// its parameters, or nothing.
TsString *ts_ws_extensions(TsWs *w) {
  TsString *s = w->extensions ? w->extensions : ts_str_new_lit("");
  ts_str_dup(s);
  return s;
}

// What is queued here and has not been handed to the socket, which is what
// node calls `bufferedAmount`. The one in flight counts too: a program asking
// whether it is behind means both.
double ts_ws_buffered(TsWs *w) {
  size_t n = (size_t)ws_out_len(w);
  if (w->sending) n += (size_t)w->sending->len;
  return (double)n;
}

static void ws_send_guard(TsWs *w) {
  if (w->state == WS_CONNECTING) {
    tsi_throw_named("InvalidStateError",
                    "this WebSocket is still connecting: send from the `open` "
                    "listener or after it");
  }
}

// One message, as one frame or as a first frame and its continuations. The
// opcode is on the first only and the FIN bit on the last only, which is the
// whole of what fragmenting is.
static void ws_send_message(TsWs *w, int op, const unsigned char *p, size_t n) {
  // permessage-deflate, where the handshake agreed on it and the message is
  // worth compressing. `ws`'s `threshold` is what decides the second, and it
  // only applies where the window is being reset: a stream that keeps its
  // context compresses a short message to a few bits and the test would be
  // refusing the case the extension is best at.
  if (w->pmd && (!w->pmd_reset_out || (int64_t)n >= w->pmd_threshold)) {
    if (!w->deflate) {
      w->deflate = tsi_zraw_new(1, TSI_ZWRAP_RAW, w->pmd_bits_out);
      if (!w->deflate) trap("out of memory compressing a WebSocket message");
    }
    const unsigned char *out = NULL;
    size_t out_len = 0;
    char err[160];
    if (tsi_zraw_run(w->deflate, p, n, 0, TSI_ZFLUSH_SYNC, &out, &out_len, err,
                     sizeof err)) {
      // The empty stored block a flush ends with, which the wire does not
      // carry. A message that deflated to nothing but that block is the empty
      // one, and its payload is the single zero byte the specification says.
      if (out_len >= 4 && !memcmp(out + out_len - 4, WS_PMD_TAIL, 4)) out_len -= 4;
      static const unsigned char empty = 0x00;
      if (!out_len) {
        out = &empty;
        out_len = 1;
      }
      // One frame. Fragmenting a compressed message means a flush per
      // fragment, which is most of what the extension saves.
      ws_frame_rsv(w, op, out, out_len, 1, 1);
      if (w->pmd_reset_out) tsi_zraw_reset(w->deflate);
      return;
    }
    // A compressor that failed is not a reason to lose the message: it goes
    // out uncompressed, which every peer can read.
  }
  if (n <= WS_FRAGMENT_ABOVE) {
    ws_frame(w, op, p, n, 1);
    return;
  }
  size_t at = 0;
  int first = 1;
  while (at < n) {
    size_t take = n - at < WS_FRAGMENT_SIZE ? n - at : WS_FRAGMENT_SIZE;
    int last = at + take == n;
    ws_frame(w, first ? op : WS_CONT, p + at, take, last);
    first = 0;
    at += take;
  }
}

void ts_ws_send_text(TsWs *w, TsString *s) {
  ws_send_guard(w);
  if (w->state != WS_OPEN) return;
  ws_send_message(w, WS_TEXT, (const unsigned char *)tsi_utf8(s), (size_t)s->len);
  ws_pump(w);
}

void ts_ws_send_bytes(TsWs *w, TsArray *a) {
  ws_send_guard(w);
  if (w->state != WS_OPEN) return;
  ws_send_message(w, WS_BINARY, (const unsigned char *)a->data,
                  (size_t)(a->len * a->elem_size));
  ws_pump(w);
}

void ts_ws_ping(TsWs *w, TsArray *a) {
  if (w->state != WS_OPEN) return;
  size_t n = a ? (size_t)(a->len * a->elem_size) : 0;
  if (n > 125) n = 125;
  ws_frame(w, WS_PING, a ? (const unsigned char *)a->data : NULL, n, 1);
  ws_pump(w);
}

void ts_ws_pong(TsWs *w, TsArray *a) {
  if (w->state != WS_OPEN) return;
  size_t n = a ? (size_t)(a->len * a->elem_size) : 0;
  if (n > 125) n = 125;
  ws_frame(w, WS_PONG, a ? (const unsigned char *)a->data : NULL, n, 1);
  ws_pump(w);
}

typedef struct WsCloseWait {
  TsWs *w;
  TsPromise *p;
} WsCloseWait;

static void ws_close_wait_drop(void *p) {
  WsCloseWait *c = p;
  ts_promise_drop(c->p);
  ts_ws_drop(c->w);
  free(c);
}

// The close handshake did not finish. `ws` calls this `closeTimeout` and
// defaults it to thirty seconds: without it a peer that never answers a close
// frame leaves a socket registered for the life of the process, which is the
// one way a program that closes everything still does not exit.
static void ws_close_expired(void *p) {
  WsCloseWait *c = p;
  TsWs *w = c->w;
  if (w->close_timer) {
    ts_promise_drop(w->close_timer);
    w->close_timer = NULL;
  }
  if (w->state != WS_CLOSING) return;
  w->clean = 0;
  ws_finish(w);
}

static void ws_close_arm(TsWs *w) {
  if (w->close_timer || !(w->close_timeout > 0)) return;
  TsPromise *t = ts_timer(w->close_timeout);
  w->close_timer = t;
  WsCloseWait *c = malloc(sizeof *c);
  if (!c) trap("out of memory closing a WebSocket");
  c->w = w;
  ts_ws_dup(w);
  c->p = t;
  ts_promise_dup(t);
  tsi_promise_continue(t, ws_close_expired, c, ws_close_wait_drop);
}

void ts_ws_close(TsWs *w, double code, TsString *reason) {
  if (w->state == WS_CLOSED || w->state == WS_CLOSING) return;
  uint16_t c = 1000;
  if (code == code && code >= 1000 && code <= 4999) c = (uint16_t)code;
  const char *r = reason ? tsi_bytes(reason) : NULL;
  size_t rn = reason ? (size_t)reason->len : 0;
  if (w->state == WS_CONNECTING) {
    // Nothing was ever open, so there is nothing to say and nothing to wait
    // for. Node answers 1006 for this and so does this.
    w->close_code = 1006;
    w->clean = 0;
    ws_finish(w);
    return;
  }
  ws_send_close(w, c, r, rn);
  w->close_code = c;
  if (w->close_reason) ts_str_drop(w->close_reason);
  w->close_reason = reason ? reason : ts_str_new_lit("");
  if (reason) ts_str_dup(reason);
  w->clean = 1;
  w->state = WS_CLOSING;
  ws_close_arm(w);
  ws_pump(w);
}

// The hang-up, which is `ws`'s `terminate` and is the other half of `close`.
//
// `close` starts a handshake and waits for the peer to answer it; this closes
// the connection now. The peer sees the socket go rather than a close frame,
// which is 1006, and so does this end: there was no code on the wire either
// way. It is what a server does to a client that has stopped answering pings,
// which is the pattern `ws`'s own documentation opens with.
void ts_ws_terminate(TsWs *w) {
  if (w->state == WS_CLOSED) return;
  w->close_code = 1006;
  w->clean = 0;
  if (w->close_reason) {
    ts_str_drop(w->close_reason);
    w->close_reason = NULL;
  }
  ws_finish(w);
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

int32_t ts_ws_is_subscribed(TsWs *w, TsString *topic) {
  return ws_topic_at(w, topic) >= 0;
}

// The listeners, one helper per event, which is what `crates/ferrits/src/api/event.rs` names.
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
// The standard's spelling of the same four. One helper per event as the
// positional ones are, differing only in the shape the listener is registered
// under; `TS_LISTEN_SET` is what an `on*` setter passes, which replaces the
// last assignment in place rather than adding a second listener.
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

// `binaryType`, which decides which of `MessageEvent.data`'s two binary
// shapes this socket hands over. A value that is neither name is ignored,
// which is what node does rather than throwing: measured, not read.
TsString *ts_ws_binary_type(TsWs *w) {
  return ts_str_new_lit(w->binary_type == WS_BINARY_ARRAYBUFFER ? "arraybuffer"
                                                                : "blob");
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

void ts_ws_on_ping(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWs *)w)->on_ping, cb, (int32_t)mode);
}
void ts_ws_on_pong(void *w, void *cb, double mode, const TsElemOps *ops) {
  (void)ops;
  tsi_listen(&((TsWs *)w)->on_pong, cb, (int32_t)mode);
}

// ------------------------------------------------------- the WebSocket server
//
// `new WebSocketServer({ port })`, which is the `ws` package's shape and the
// one nearly every WebSocket program in node is written against. Node has no
// server of its own, so there is no node behaviour to match here; `ws` is what
// a program expects, and its own source is what the rules below were read off
// rather than its documentation.
//
// **It is `runtime/http.c`'s server with a hook on its upgrade**, not a
// second accept loop. Everything a connection costs is already paid there: the parser, the
// request object, the descriptor handover and the record layer. What this adds
// is three things and no more.
//
//   which targets it takes, which is `ws`'s `path` option and is a `memcmp`
//     against the target where it lies in the loop's read buffer. A request
//     for another target is answered 400 before a socket is made for it.
//   the open sockets, which is one pointer on each of them and one on the
//     server. `wss.clients` is a `Set` built out of that list the first time a
//     program asks for one and kept up to date afterwards, so a server that
//     never reads it pays for nothing: `ws`'s `clientTracking` option is
//     refused for exactly that reason, there being nothing left to turn off.
//   a `connection` listener handed `(socket, request)`, which is `ws`'s order
//     and the reverse of the `upgrade` event's.
//
// **The bind is a turn later than the constructor.** `ws` creates a server and
// calls `listen` on it, and node's `listen` is always asynchronous, so
// `wss.on("listening", ...)` on the line after the constructor is registered
// before anything fires. A bind for a numeric host finishes inside the call
// here, so without the deferral that listener, and every `connection` listener
// with it, would be registered after the event it was waiting for.

typedef struct TsWsServer TsWsServer;

struct TsWsServer {
  int32_t rc;
  int32_t kind;
  // The server underneath, which this owns. Its upgrade hook points back here
  // and is cleared before the reference is given back.
  TsHttp *http;
  // Where to bind, held until the turn the bind happens on.
  TsString *host;
  double port;
  // The target this server answers on, as bytes rather than as a string: a
  // request's target is a slice of the loop's read buffer, so the compare
  // allocates nothing at all. Null takes every target, which is what `ws` does
  // without a `path`.
  char *path;
  size_t path_len;
  // Whether this made the server underneath. One handed over with `{ server }`
  // belongs to the program: `wss.close()` stops taking upgrades on it and
  // leaves the server itself listening, which is what `ws` does and is the
  // only sensible answer when an HTTP application is serving pages on it.
  int32_t owns_http;
  // The other servers attached to the same HTTP server, and which of them
  // is taking the handshake being answered.
  //
  // This is what `ws` uses `noServer` and `handleUpgrade` for: one HTTP server
  // routed to several WebSocket servers by path. Written out as an attachment
  // apiece it needs no `Duplex` to pass around, which is the thing this
  // upgrade path does not have. The head of the chain is what `TsHttp` holds,
  // and `taking` is set by `accepts` and read by `upgraded`, which
  // `try_upgrade` calls back to back with nothing between that could reenter.
  //
  // Counted, because the chain is what keeps a server alive that the program
  // attached and then let go of: `ws` does the same, an attached server being
  // reachable from the HTTP server's listener list.
  TsWsServer *attach_next;
  TsWsServer *taking;
  // The queue of connections the kernel holds before this accepts them, and
  // whether `wss.clients` is a set a program can see.
  double backlog;
  int32_t tracking;
  // `ws`'s `perMessageDeflate`, as the parameters a handshake is answered
  // with. `pmd_on` off refuses the extension outright, which is `ws`'s default
  // and is why a program has to ask for it.
  int32_t pmd_on;
  int32_t pmd_reset_out;
  int32_t pmd_reset_in;
  int32_t pmd_bits_out;
  int32_t pmd_bits_in;
  int64_t pmd_threshold;
  // What the last handshake agreed, read by `upgraded` on the next line.
  WsPmd pmd_taken;
  // Which of the subprotocols a client offered this server takes, which is
  // `ws`'s `handleProtocols`. Answering the empty string sends no
  // `Sec-WebSocket-Protocol` at all, which is what returning `false` does
  // there; without one the first offered is chosen, which is what `ws` does.
  void *protocols;
  // What a socket accepted here is held to, all of them `ws`'s and passed on
  // unchanged.
  int64_t max_fragments;
  int64_t max_buffered;
  int32_t auto_pong;
  int32_t skip_utf8;
  int32_t sync_events;
  double close_timeout;
  // The gate a handshake passes before there is a socket, which is `ws`'s
  // `verifyClient`. Held as the closure object rather than as a copy of its
  // fields, for the reason `TsHttp` holds a handler that way: keeping it means
  // keeping a reference.
  void *verify;
  // What a socket accepted here will assemble, which is `ws`'s `maxPayload`.
  int64_t max_payload;
  // The room's own compressor, for a `publish` whose subscribers reset their
  // window after every message and so all deflate the same input the same way.
  TsZRaw *pub_deflate;
  int32_t pub_bits;
  // The open sockets, oldest last, and the `Set` a program sees them through.
  // The list is always kept and the set is made on the first `wss.clients`.
  TsWs *conns;
  TsMap *clients;
  int32_t closed;
  TsListener *on_connection;
  TsListener *on_listening;
  TsListener *on_close;
  TsListener *on_error;
};

void ts_ws_server_dup(void *p) {
  TsWsServer *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
  s->rc++;
}

// A socket joining the list, which is what accepting one is.
static void ws_server_track(TsWsServer *s, TsWs *w) {
  ts_ws_dup(w);
  w->owner = s;
  // Everything a `WebSocketServer`'s options say about a socket, passed on
  // where the socket is accepted rather than read back through the server:
  // a socket outlives the attachment in the one case that matters, which is a
  // server closed while a connection it made is still open.
  w->max_payload = s->max_payload;
  w->max_fragments = s->max_fragments;
  w->max_buffered = s->max_buffered;
  w->auto_pong = s->auto_pong;
  w->skip_utf8 = s->skip_utf8;
  w->sync_events = s->sync_events;
  w->close_timeout = s->close_timeout;
  if (s->pmd_taken.on) {
    w->pmd = 1;
    w->pmd_reset_out = s->pmd_taken.reset_out;
    w->pmd_reset_in = s->pmd_taken.reset_in;
    w->pmd_bits_out = s->pmd_taken.bits_out;
    w->pmd_bits_in = s->pmd_taken.bits_in;
    w->pmd_threshold = s->pmd_taken.threshold;
  }
  w->srv_next = s->conns;
  if (s->conns) s->conns->srv_at = &w->srv_next;
  s->conns = w;
  w->srv_at = &s->conns;
  // The visible set, where the program asked for one. `ws`'s `clientTracking`
  // turned off leaves `wss.clients` empty rather than absent: the property is
  // a `Set` in `ws`'s own type declarations, so a program written against them
  // reads `.size` either way, and the list this server closes through is the
  // pointer chain above and costs nothing.
  if (s->tracking && s->clients) {
    // Keyed by the pointer, which is what a `Set` of objects is here and what
    // the standard says two objects are equal by. The slot carries no value: a
    // set answers whether the key is there.
    uint64_t *slot = ts_map_insert(s->clients, 0, (TsString *)w);
    *slot = 0;
  }
}

// A socket leaving it, which `ws_finish` calls on its way to the terminal
// state. The caller holds a reference across this, because the one released
// here may be the last.
static void ws_server_forget(struct TsWsServer *s, TsWs *w) {
  if (!w->srv_at) return;
  *w->srv_at = w->srv_next;
  if (w->srv_next) w->srv_next->srv_at = w->srv_at;
  w->srv_at = NULL;
  w->srv_next = NULL;
  if (s->clients) ts_map_delete(s->clients, 0, (TsString *)w);
  ts_ws_drop(w);
}

// The terminal state, which is where the listener lists go back.
//
// A listener that captured the server it is registered on is a reference from
// the server to itself, which is what `wss.on("connection", () => wss.clients)`
// is and what every broadcast written against this looks like. The lists are
// released here rather than when a count falls, exactly as a socket's are in
// `ws_finish`, and that is the whole of what breaks the cycle.
//
// Closing the server closes the sockets it has open, which is the decision
// `ts_http_close` already made one layer down: `await wss.close()` meaning the
// server is done is worth more than it meaning the server will be done
// eventually, and a program that wants the close handshake first has
// `wss.clients` to walk. `ws` leaves them open and its programs walk that set
// by hand for exactly this.
//
// `tell` is what separates the two callers, and it is not a nicety. A program
// that asked for this gets its listeners run; a server whose last reference
// went does not, because running one would hand a value at zero to a closure
// that may take a reference to it, and what comes back from that is a server
// resurrected a line before it is freed. `ts_http_drop` draws the same line:
// `http_shut` releases and `http_events_free` frees, and neither emits.
static void ws_server_stop(TsWsServer *s, int tell) {
  if (s->closed) return;
  s->closed = 1;
  while (s->conns) {
    TsWs *w = s->conns;
    // A reference of our own for the length of it: leaving the list is what
    // releases the server's, and that may be the last one.
    ts_ws_dup(w);
    if (tell) {
      // 1001 is "going away", which is what a server stopping under an open
      // connection is. The peer sees the connection close rather than a close
      // frame, exactly as an in-flight request does through `ts_http_close`.
      w->close_code = 1001;
      w->clean = 0;
      ws_finish(w);
    } else {
      TsWsServer *owner = w->owner;
      w->owner = NULL;
      ws_server_forget(owner, w);
    }
    ts_ws_drop(w);
  }
  if (s->clients) {
    ts_map_drop(s->clients);
    s->clients = NULL;
  }
  // Only a server this made is closed. One handed over with `{ server }` is
  // the program's, and an HTTP application serving pages on it has not asked
  // to stop doing that. The hook itself is cleared by `ts_ws_server_close`,
  // which is the only caller that can give its reference back.
  if (s->http && s->owns_http) {
    TsPromise *p = ts_http_close(s->http);
    if (p) ts_promise_drop(p);
  }
  if (tell) tsi_emit0(&s->on_close);
  tsi_listeners_free(&s->on_connection);
  tsi_listeners_free(&s->on_listening);
  tsi_listeners_free(&s->on_close);
  tsi_listeners_free(&s->on_error);
}

void ts_ws_server_drop(void *p) {
  TsWsServer *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
  if (--s->rc > 0) return;
  ws_server_stop(s, 0);
  tsi_zraw_free(s->pub_deflate);
  if (s->attach_next) ts_ws_server_drop(s->attach_next);
  if (s->http) ts_http_drop(s->http);
  if (s->verify) ts_closure_drop(s->verify);
  if (s->protocols) ts_closure_drop(s->protocols);
  if (s->host) ts_str_drop(s->host);
  free(s->path);
  ts_free(s, (int64_t)sizeof(TsWsServer));
}

TS_ELEM_OPS(ts_elem_wssrv, void, ts_ws_server_dup, ts_ws_server_drop);

// Whether this handshake is one this server takes, which is two questions.
//
// `ws`'s `shouldHandle` is the first: the target up to its query, compared
// with the `path` option, and everything taken where none was written. It runs
// against the target where it lies in the loop's read buffer, so a server with
// a path pays a `memcmp` and no allocation for a request it refuses.
//
// `verifyClient` is the second and is where authentication goes: the request
// is the one the handshake arrived on, so a cookie, an `authorization` field
// or a query parameter are all readable, and answering false is a 400 before
// there is a socket. `ws` passes `{ origin, secure, req }` and takes either a
// boolean or a callback; this passes the request, which is where the other two
// are read from, and takes the boolean. A callback that may answer later is a
// second shape and is refused by name.
static int ws_server_takes(TsWsServer *s, const char *target, size_t len,
                           TsMessage *req) {
  if (s->closed) return 0;
  if (s->path) {
    const char *q = memchr(target, '?', len);
    size_t n = q ? (size_t)(q - target) : len;
    if (n != s->path_len || memcmp(target, s->path, n) != 0) return 0;
  }
  if (!s->verify) return 1;
  TsClosureRef *c = s->verify;
  ts_msg_dup(req);
  bool ok = ((bool (*)(void *, void *, int64_t))c->code)(c->env, req, 1);
  ts_msg_drop(req);
  return ok;
}

static int ws_server_accepts(void *owner, const char *target, size_t len,
                             TsMessage *req) {
  TsWsServer *head = owner;
  head->taking = NULL;
  // In attachment order, and the first that takes it wins. A program that
  // attaches two servers with the same path has written the second one out of
  // reach, which is what `ws` does with two `handleUpgrade` calls in an `if`.
  for (TsWsServer *s = head; s; s = s->attach_next) {
    if (!ws_server_takes(s, target, len, req)) continue;
    head->taking = s;
    return 1;
  }
  return 0;
}

static void ws_server_upgraded(void *owner, TsMessage *req, void *ws) {
  TsWsServer *head = owner;
  TsWsServer *s = head->taking ? head->taking : head;
  head->taking = NULL;
  TsWs *w = ws;
  // On the list before anything is told, which is `ws`'s order: it adds the
  // socket and registers its own `close` listener before it emits
  // `connection`, so `wss.clients` holds this one while the listener is
  // running and has let go of it by the time the socket's own `close`
  // listener does.
  ws_server_track(s, w);
  void *args[2];
  args[0] = w;
  args[1] = req;
  tsi_emit(&s->on_connection, args, 2);
}

// Which of the subprotocols the client offered this server takes, which is
// `ws`'s `handleProtocols`. The offered list is handed over as an array of
// strings rather than as a `Set`, a set of strings being the same thing a
// program iterates and one fewer allocation; answering the empty string sends
// no `Sec-WebSocket-Protocol` at all, which is what returning `false` does
// there.
static void ws_server_protocol(void *owner, TsArray *offered, TsMessage *req,
                               char *out, size_t cap, size_t *len) {
  TsWsServer *head = owner;
  TsWsServer *s = head->taking ? head->taking : head;
  *len = 0;
  // `ws`'s rule with no `handleProtocols`: the first the client offered.
  if (!s->protocols) {
    if (offered->len > 0) {
      TsString *first = ts_load_ptr(offered->data);
      size_t n = (size_t)first->len;
      if (n > 0 && n < cap) {
        memcpy(out, tsi_bytes(first), n);
        *len = n;
      }
    }
    return;
  }
  TsClosureRef *c = s->protocols;
  ts_array_dup(offered);
  ts_msg_dup(req);
  TsString *chosen = ((TsString * (*)(void *, void *, void *, int64_t)) c->code)(
      c->env, offered, req, 2);
  ts_msg_drop(req);
  ts_array_drop(offered);
  if (!chosen) return;
  size_t n = (size_t)chosen->len;
  if (n > 0 && n < cap) {
    memcpy(out, tsi_bytes(chosen), n);
    *len = n;
  }
  ts_str_drop(chosen);
}


// The bind, forwarded. `ws` emits `listening` whether it made the server or
// was handed one, and this is where a server it made reports.
static void ws_server_listening(void *owner) {
  tsi_emit0(&((TsWsServer *)owner)->on_listening);
}

// What this server agrees to speak on top of the framing, which today is
// `permessage-deflate` or nothing.
static void ws_server_extensions(void *owner, const char *offer, size_t n,
                                 char *out, size_t cap, size_t *len) {
  TsWsServer *head = owner;
  TsWsServer *s = head->taking ? head->taking : head;
  *len = 0;
  memset(&s->pmd_taken, 0, sizeof s->pmd_taken);
  if (!s->pmd_on) return;
  ws_pmd_negotiate(offer, n, s->pmd_reset_out, s->pmd_reset_in, s->pmd_bits_out,
                   s->pmd_bits_in, s->pmd_threshold, &s->pmd_taken, out, cap,
                   len);
}

static const TsUpgradeHooks ws_server_hooks = {
    ws_server_accepts, ws_server_upgraded, ws_server_listening,
    ws_server_protocol, ws_server_extensions};

typedef struct WsSrvStep {
  TsWsServer *s;
  TsPromise *p;
} WsSrvStep;

static void ws_srv_step_drop(void *p) {
  WsSrvStep *st = p;
  ts_promise_drop(st->p);
  ts_ws_server_drop(st->s);
  free(st);
}

// The bind, where it failed. A bind that worked has already reported through
// `ws_server_listening`, which `tsi_http_listening` calls once the socket is
// bound, so there is nothing to do here for one.
static void ws_server_bound(void *p) {
  WsSrvStep *st = p;
  TsWsServer *s = st->s;
  if (tsi_promise_state(st->p) != 2) return;
  // Node's rule for an emitter with nothing listening for `error` is to throw
  // it, and `ws` inherits it: a server on a port already in use has to say so
  // rather than sit there bound to nothing.
  void *err = ts_promise_take_error(st->p);
  if (!tsi_listening(s->on_error)) ts_throw(err, tsi_error_ops);
  tsi_emit_error(&s->on_error, err);
}

// The turn after the constructor, which is what the banner above is about.
static void ws_server_bind(void *p) {
  TsWsServer *s = p;
  if (s->closed) return;
  // The reference the bind's promise settles with: this server is holding its
  // own and the promise releases what it was settled with.
  ts_http_dup(s->http);
  TsPromise *bp = tsi_http_bind_at(s->host, s->port, s->http, s->backlog);
  WsSrvStep *st = malloc(sizeof *st);
  if (!st) trap("out of memory starting a WebSocket server");
  st->s = s;
  ts_ws_server_dup(s);
  st->p = bp;
  ts_promise_dup(bp);
  tsi_promise_continue(bp, ws_server_bound, st, ws_srv_step_drop);
  // The reference this call holds.
  ts_promise_drop(bp);
}

// The whole of `ws`'s option bag as one argument list, which is what both
// constructors settle before either binds anything.
//
// A double per number and a pointer per closure rather than a struct the
// compiler would have to lay out: `abi-check` holds a helper's argument list
// against the table that declares it, and a struct passed by value would be a
// layout two files agree on by hand. Zero means "what `ws` defaults to" for
// each of the counts, which is not the same as `ws`'s own zero: there, zero
// turns a bound off. `crates/ferrits/src/build/lower/ws.rs` is where that distinction is
// made, because the compiler can see whether the program wrote one.
typedef struct WsServerOpts {
  TsString *path;
  void *verify;
  void *protocols;
  double max_payload;
  double max_fragments;
  double max_buffered;
  double close_timeout;
  double backlog;
  double pmd_threshold;
  int32_t tracking;
  int32_t auto_pong;
  int32_t skip_utf8;
  int32_t sync_events;
  int32_t pmd_on;
  int32_t pmd_reset_out;
  int32_t pmd_reset_in;
  int32_t pmd_bits_out;
  int32_t pmd_bits_in;
} WsServerOpts;

static TsWsServer *ws_server_alloc(const WsServerOpts *o) {
  TsWsServer *s = ts_alloc((int64_t)sizeof(TsWsServer));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_WSSRV;
  s->max_payload = (int64_t)o->max_payload;
  s->max_fragments = (int64_t)o->max_fragments;
  s->max_buffered = (int64_t)o->max_buffered;
  s->close_timeout = o->close_timeout;
  s->backlog = o->backlog;
  s->tracking = o->tracking;
  s->auto_pong = o->auto_pong;
  s->skip_utf8 = o->skip_utf8;
  s->sync_events = o->sync_events;
  s->pmd_on = o->pmd_on;
  s->pmd_reset_out = o->pmd_reset_out;
  s->pmd_reset_in = o->pmd_reset_in;
  s->pmd_bits_out = o->pmd_bits_out;
  s->pmd_bits_in = o->pmd_bits_in;
  s->pmd_threshold = (int64_t)o->pmd_threshold;
  if (o->path) {
    s->path_len = (size_t)o->path->len;
    s->path = malloc(s->path_len ? s->path_len : 1);
    if (!s->path) trap("out of memory starting a WebSocket server");
    memcpy(s->path, tsi_bytes(o->path), s->path_len);
  }
  if (o->verify) {
    ts_obj_dup(o->verify);
    s->verify = o->verify;
  }
  if (o->protocols) {
    ts_obj_dup(o->protocols);
    s->protocols = o->protocols;
  }
  return s;
}

TsWsServer *ts_ws_server_new(TsString *host, double port, TsString *path,
                             void *verify, void *protocols, double max_payload,
                             double max_fragments, double max_buffered,
                             double close_timeout, double backlog,
                             double pmd_threshold, int32_t tracking,
                             int32_t auto_pong, int32_t skip_utf8,
                             int32_t sync_events, int32_t pmd_on,
                             int32_t pmd_reset_out, int32_t pmd_reset_in,
                             int32_t pmd_bits_out, int32_t pmd_bits_in) {
  WsServerOpts o = {path,          verify,        protocols,     max_payload,
                    max_fragments, max_buffered,  close_timeout, backlog,
                    pmd_threshold, tracking,      auto_pong,     skip_utf8,
                    sync_events,   pmd_on,        pmd_reset_out, pmd_reset_in,
                    pmd_bits_out,  pmd_bits_in};
  TsWsServer *s = ws_server_alloc(&o);
  s->http = tsi_http_server_new();
  s->owns_http = 1;
  // The reference the listening server holds back.
  //
  // A `WebSocketServer` is kept alive by the loop while it is taking upgrades,
  // exactly as a listening server is by the poller. Without this, a
  // program whose listeners do not capture it lets go of the last reference at
  // the end of its top-level scope and the port stops answering: every example
  // written so far read `wss.address()` inside a listener, which captured it
  // and hid this.
  //
  // It is a cycle, the server holding the listener and the listener holding
  // the server, and `ts_ws_server_close` is the terminal state that breaks it.
  // That is the same answer `ws_finish` is for a socket and what a program
  // that never closes its server gets in node: a process that stays up.
  ts_ws_server_dup(s);
  tsi_http_set_upgrade(s->http, s, &ws_server_hooks);
  tsi_http_upgrade_only(s->http);
  s->host = host ? host : ts_str_new_lit("127.0.0.1");
  if (host) ts_str_dup(host);
  s->port = port;
  ts_ws_server_dup(s);
  tsi_defer(ws_server_bind, s, ts_ws_server_drop);
  return s;
}

// `new WebSocketServer({ server })`, which is how an HTTP application and a
// WebSocket route share one port and is the shape most deployments have.
//
// Nothing is bound here: the server was handed over already listening or about
// to be, and all this does is take its upgrades. That is also why `close()`
// leaves it alone, and why `listening` still arrives: the hook fires once
// the server is bound.
//
// Several may attach to one server, which is what `ws` reaches `noServer` and
// `handleUpgrade` for: the chain is walked in attachment order and the first
// whose `path` and `verifyClient` take the handshake gets it.
TsWsServer *ts_ws_server_attach(TsHttp *http, TsString *path, void *verify,
                                void *protocols, double max_payload,
                                double max_fragments, double max_buffered,
                                double close_timeout, double pmd_threshold,
                                int32_t tracking, int32_t auto_pong,
                                int32_t skip_utf8, int32_t sync_events,
                                int32_t pmd_on, int32_t pmd_reset_out,
                                int32_t pmd_reset_in, int32_t pmd_bits_out,
                                int32_t pmd_bits_in) {
  WsServerOpts o = {path,          verify,        protocols,     max_payload,
                    max_fragments, max_buffered,  close_timeout, 0,
                    pmd_threshold, tracking,      auto_pong,     skip_utf8,
                    sync_events,   pmd_on,        pmd_reset_out, pmd_reset_in,
                    pmd_bits_out,  pmd_bits_in};
  TsWsServer *s = ws_server_alloc(&o);
  ts_http_dup(http);
  s->http = http;
  TsWsServer *head = tsi_http_upgrade_owner(http);
  if (head) {
    // Onto the end of the chain, so the order a program attached in is the
    // order a handshake is offered to them. The chain is what keeps one alive
    // that the program attached and then let go of.
    while (head->attach_next) head = head->attach_next;
    ts_ws_server_dup(s);
    head->attach_next = s;
  } else {
    ts_ws_server_dup(s);
    tsi_http_set_upgrade(http, s, &ws_server_hooks);
  }
  return s;
}

// `new WebSocketServer({ server })` over a TypeScript `http.Server` or
// `https.Server`, and `{ noServer: true }`: a server that binds nothing and is
// handed each upgrade by `accept`. More than one over a server is a chain, as
// `attach`'s are, walked in the order they were made.
TsWsServer *ts_ws_server_detached(TsString *path, void *verify, void *protocols, double max_payload,
                                  double max_fragments, double max_buffered, double close_timeout,
                                  double pmd_threshold, int32_t tracking, int32_t auto_pong, int32_t skip_utf8,
                                  int32_t sync_events, int32_t pmd_on, int32_t pmd_reset_out,
                                  int32_t pmd_reset_in, int32_t pmd_bits_out, int32_t pmd_bits_in) {
  WsServerOpts o = {path,          verify,        protocols,     max_payload,
                    max_fragments, max_buffered,  close_timeout, 0,
                    pmd_threshold, tracking,      auto_pong,     skip_utf8,
                    sync_events,   pmd_on,        pmd_reset_out, pmd_reset_in,
                    pmd_bits_out,  pmd_bits_in};
  return ws_server_alloc(&o);
}

void ts_ws_server_chain(TsWsServer *head, TsWsServer *next) {
  if (head == next) return;
  while (head->attach_next) head = head->attach_next;
  ts_ws_server_dup(next);
  head->attach_next = next;
}

// An upgrade a TypeScript server read: the request line and headers as the
// parser gave them, the socket's handle, and the bytes read past the request.
// The handshake is `http.c`'s own check, so both kinds of server take and
// refuse the same requests; answers 1 with the handle's descriptor and
// record layer now the socket's, 400 where the request is refused, and 0
// where it asked for no WebSocket at all.
double ts_ws_server_accept(TsWsServer *head, TsStreamWrap *h, TsString *method, TsString *url, TsArray *raw,
                           TsArray *rest) {
  const char *m = ts_str_flatten(method);
  const char *u = ts_str_flatten(url);
  TsMessage *req = tsi_msg_new_request(m, (size_t)method->len, u, (size_t)url->len);
  for (int64_t i = 0; i + 1 < raw->len; i += 2) {
    TsString *name = ts_load_ptr(raw->data + i * (int64_t)sizeof(void *));
    TsString *value = ts_load_ptr(raw->data + (i + 1) * (int64_t)sizeof(void *));
    tsi_msg_append_header(req, ts_str_flatten(name), (size_t)name->len, ts_str_flatten(value), (size_t)value->len);
  }
  TsWsOffer o;
  int checked = tsi_http_ws_check(head, &ws_server_hooks, req, &o);
  if (checked != 1) {
    ts_msg_drop(req);
    return checked;
  }
  int fd = -1;
  void *tls = NULL;
  const TsTlsOps *ops = NULL;
  if (!tsi_stream_wrap_hand_over(h, &fd, &tls, &ops)) {
    ts_msg_drop(req);
    return 400;
  }
  size_t key_len = 0;
  const char *key = tsi_http_ws_key(req, &o, &key_len);
  void *ws = tsi_ws_adopt(fd, tls, ops, key, key_len, o.proto_len ? o.proto : NULL,
                          o.proto_len, o.ext_len ? o.ext : NULL, o.ext_len, rest->data, (size_t)rest->len);
  ws_server_upgraded(head, req, ws);
  ts_msg_drop(req);
  tsi_ws_start(ws);
  ts_ws_drop(ws);
  return 1;
}

// The set itself rather than a copy of it, which is what `ws` answers and what
// a program iterating it to broadcast expects: a socket that closes while the
// program holds this is gone from it.
//
// Built here rather than in the constructor. A server that broadcasts through
// a list of its own never asks, and the list above is what the runtime uses,
// so nothing that does not read this pays a hash for a connection.
TsMap *ts_ws_server_clients(TsWsServer *s) {
  if (!s->clients) {
    s->clients = ts_map_new(2, &ts_elem_ws, NULL);
    if (s->tracking) {
      for (TsWs *w = s->conns; w; w = w->srv_next) {
        uint64_t *slot = ts_map_insert(s->clients, 0, (TsString *)w);
        *slot = 0;
      }
    }
  }
  ts_map_dup(s->clients);
  return s->clients;
}

// `wss.shouldHandle(req)`, which is the path compare on its own: a program
// routing upgrades by hand asks it, and it is the same test the server runs
// before it answers a handshake.
int32_t ts_ws_server_should_handle(TsWsServer *s, TsMessage *req) {
  if (!s->path) return 1;
  TsString *url = ts_msg_url(req);
  const char *p = tsi_bytes(url);
  size_t len = (size_t)url->len;
  const char *q = memchr(p, '?', len);
  size_t n = q ? (size_t)(q - p) : len;
  int32_t ok = n == s->path_len && memcmp(p, s->path, n) == 0;
  ts_str_drop(url);
  return ok;
}

// One message to a room, framed once.
//
// This is what the whole surface is for. `wss.clients.forEach(c => c.send(m))`
// is what a `ws` program writes and it frames the message once per socket:
// a header, a length and a copy of the payload apiece. A room of a thousand
// builds the same bytes a thousand times, and `perf` had `ws_frame` at a
// quarter of a broadcast because of exactly that.
//
// A server masks nothing, so the frame is identical for every recipient: it is
// built once and appended to each socket's queue. Only a socket that
// negotiated `permessage-deflate` is framed for itself, because its window is
// its own and two sockets do not share one.
//
// **Compression is where framing once actually pays.** Copying a twenty-byte
// payload per socket is what it is; deflating it per socket is not. A room
// whose sockets reset their window after every message starts each one from
// the same state, so the same input deflates to the same bytes for all of
// them, and one pass serves the room. zlib-ng deflates at 84 MB/s here and
// copies at gigabytes, so this is the difference between a broadcast that
// scales with the room and one that does not.
//
// A socket that *keeps* its window is framed for itself, because what it
// compresses against is everything it has already been sent, which is its own.
//
// Answers how many it reached, which is what a program logs and is the only
// thing `send` in a loop could tell it.
static double ws_server_publish(TsWsServer *s, TsString *topic, int op,
                                const unsigned char *p, size_t n) {
  unsigned char head[14];
  size_t hn = ws_head_of(op, n, head);
  // The room's own compressed copy, made at most once and only where a socket
  // that can share it turns up.
  const unsigned char *shared = NULL;
  size_t shared_len = 0;
  size_t shared_hn = 0;
  unsigned char shared_head[14];
  int shared_bits = 0;
  double sent = 0;
  for (TsWs *w = s->conns; w; w = w->srv_next) {
    if (w->state != WS_OPEN) continue;
    if (topic && !ts_ws_is_subscribed(w, topic)) continue;
    sent++;
    if (w->pmd) {
      // A window kept across messages is this socket's own history, so what it
      // compresses to is not what anything else would.
      int shareable = w->pmd_reset_out
                      && (!w->pmd_threshold || (int64_t)n >= w->pmd_threshold);
      if (!shareable) {
        ws_send_message(w, op, p, n);
        continue;
      }
      if (!shared || shared_bits != w->pmd_bits_out) {
        if (!s->pub_deflate || s->pub_bits != w->pmd_bits_out) {
          tsi_zraw_free(s->pub_deflate);
          s->pub_deflate = tsi_zraw_new(1, TSI_ZWRAP_RAW, w->pmd_bits_out);
          s->pub_bits = w->pmd_bits_out;
          if (!s->pub_deflate) {
            ws_send_message(w, op, p, n);
            continue;
          }
        }
        const unsigned char *out = NULL;
        size_t out_len = 0;
        char err[160];
        if (!tsi_zraw_run(s->pub_deflate, p, n, 0, TSI_ZFLUSH_SYNC, &out,
                          &out_len, err, sizeof err)) {
          ws_send_message(w, op, p, n);
          continue;
        }
        tsi_zraw_reset(s->pub_deflate);
        if (out_len >= 4 && !memcmp(out + out_len - 4, WS_PMD_TAIL, 4)) out_len -= 4;
        if (!out_len) out_len = 1;
        shared = out;
        shared_len = out_len;
        shared_bits = w->pmd_bits_out;
        shared_hn = ws_head_of(op, shared_len, shared_head);
        shared_head[0] |= 0x40;
      }
      unsigned char *dst = ws_out_tip(w, shared_hn + shared_len);
      tsi_copy_small((char *)dst, (const char *)shared_head, shared_hn);
      memcpy(dst + shared_hn, shared, shared_len);
      w->out->len += (int64_t)(shared_hn + shared_len);
      ws_pump(w);
      continue;
    }
    unsigned char *dst = ws_out_tip(w, hn + n);
    tsi_copy_small((char *)dst, (const char *)head, hn);
    if (n) memcpy(dst + hn, p, n);
    w->out->len += (int64_t)(hn + n);
    ws_pump(w);
  }
  return sent;
}

double ts_ws_server_publish_text(TsWsServer *s, TsString *topic, TsString *m) {
  return ws_server_publish(s, topic, WS_TEXT, (const unsigned char *)tsi_utf8(m),
                           (size_t)m->len);
}

double ts_ws_server_publish_bytes(TsWsServer *s, TsString *topic, TsArray *m) {
  return ws_server_publish(s, topic, WS_BINARY, (const unsigned char *)m->data,
                           (size_t)(m->len * m->elem_size));
}

void *ts_ws_server_address(TsWsServer *s, const TsElemOps *ops) {
  (void)ops;
  return tsi_http_address_info(s->http);
}

TsPromise *ts_ws_server_close(TsWsServer *s) {
  TsPromise *p = tsi_promise_for_void();
  // The reference the listening server held back, given back here rather than
  // when a count falls: the two hold each other and this is the terminal state
  // that breaks it. A server further down an attachment chain is held by the
  // one in front of it instead, and goes when that one does.
  int hooked = s->http && tsi_http_upgrade_owner(s->http) == s;
  if (hooked) tsi_http_set_upgrade(s->http, NULL, NULL);
  ws_server_stop(s, 1);
  tsi_promise_settle_void(p);
  // Possibly the last one, so nothing below may read `s`.
  if (hooked) ts_ws_server_drop(s);
  return p;
}

#define TS_WSSRV_ON(fn, slot)                                          \
  void fn(void *p, void *cb, double mode, const TsElemOps *ops) {      \
    (void)ops;                                                         \
    tsi_listen(&((TsWsServer *)p)->slot, cb, (int32_t)mode);           \
  }

TS_WSSRV_ON(ts_ws_server_on_connection, on_connection)
TS_WSSRV_ON(ts_ws_server_on_listening, on_listening)
TS_WSSRV_ON(ts_ws_server_on_close, on_close)
TS_WSSRV_ON(ts_ws_server_on_error, on_error)
