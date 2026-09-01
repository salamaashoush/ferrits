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
// `src/api/ws.rs` refuses that half by name rather than answering one of the
// three and calling it the other.
#include "async.h"
#include "collections.h"
#include "emitter.h"
#include "except.h"
#include "http.h"
#include "net.h"
#include "rt.h"
#include "text.h"

#include <openssl/rand.h>
#include <openssl/sha.h>

#include <stdlib.h>
#include <string.h>

enum { WS_CONNECTING = 0, WS_OPEN = 1, WS_CLOSING = 2, WS_CLOSED = 3 };

enum {
  WS_CONT = 0x0,
  WS_TEXT = 0x1,
  WS_BINARY = 0x2,
  WS_CLOSE = 0x8,
  WS_PING = 0x9,
  WS_PONG = 0xA,
};

// A frame this runtime will assemble, and a message it will deliver. Both are
// bounds on what arrives from outside the program, which is the only reason
// they exist: without them a peer decides how much memory this process uses.
#define WS_MAX_FRAME (64 * 1024 * 1024)
#define WS_MAX_MESSAGE (64 * 1024 * 1024)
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

typedef struct TsWs {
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

  // What has arrived and not yet been parsed into frames.
  unsigned char *acc;
  size_t acc_len, acc_cap;
  // What is queued to go out and has not been handed to the socket.
  unsigned char *out;
  size_t out_len, out_cap;
  // The one write in flight, which the socket layer allows only one of.
  TsArray *sending;

  // A message being assembled out of a fragmented one. `frag_op` is zero when
  // there is none, which no data opcode is.
  unsigned char *frag;
  size_t frag_len, frag_cap;
  int32_t frag_op;

  // The handshake. A client holds what it expects back; a server holds
  // nothing, having already answered.
  char expect[32];
  unsigned char *pre;
  size_t pre_len;

  TsString *url;
  TsString *protocol;
  // The close handshake: what was sent, what arrived, and whether both ends
  // have said it. A close that this end started still waits for the peer's
  // answer, which is what `WS_CLOSING` is.
  int32_t close_sent;
  int32_t close_code;
  TsString *close_reason;
  int32_t clean;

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
} TsWs;

static void ws_pump(TsWs *w);
static void ws_fail(TsWs *w, uint16_t code, const char *why);
static void ws_finish(TsWs *w);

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
  if (w->url) ts_str_drop(w->url);
  if (w->protocol) ts_str_drop(w->protocol);
  if (w->close_reason) ts_str_drop(w->close_reason);
  free(w->acc);
  free(w->out);
  free(w->frag);
  free(w->pre);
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
  return w;
}

// A growable byte run. `realloc` rather than the runtime allocator for the
// reason `TsBuf` uses it: nothing here is reachable from the program and
// nothing here is counted, so a block that passed through `tsi_bump_k` would
// read as a leak in `examples/leaks/`.
static void ws_reserve(unsigned char **p, size_t *cap, size_t want) {
  if (*cap >= want) return;
  size_t n = *cap ? *cap : 1024;
  while (n < want) n *= 2;
  unsigned char *fresh = realloc(*p, n);
  if (!fresh) trap("out of memory holding a WebSocket frame");
  *p = fresh;
  *cap = n;
}

static void ws_put(unsigned char **p, size_t *len, size_t *cap,
                   const void *src, size_t n) {
  if (!n) return;
  ws_reserve(p, cap, *len + n);
  memcpy(*p + *len, src, n);
  *len += n;
}

// ------------------------------------------------------------ the handshake

static const char B64A[] =
    "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

// Base64 of a fixed run of bytes, which the shared encoder cannot do: that one
// takes a string of octets and this has bytes.
static void ws_base64(const unsigned char *in, size_t n, char *out) {
  size_t o = 0;
  size_t i = 0;
  for (; i + 3 <= n; i += 3) {
    uint32_t v = (uint32_t)in[i] << 16 | (uint32_t)in[i + 1] << 8 | in[i + 2];
    out[o++] = B64A[v >> 18 & 63];
    out[o++] = B64A[v >> 12 & 63];
    out[o++] = B64A[v >> 6 & 63];
    out[o++] = B64A[v & 63];
  }
  size_t rest = n - i;
  if (rest) {
    uint32_t v = (uint32_t)in[i] << 16;
    if (rest == 2) v |= (uint32_t)in[i + 1] << 8;
    out[o++] = B64A[v >> 18 & 63];
    out[o++] = B64A[v >> 12 & 63];
    out[o++] = rest == 2 ? B64A[v >> 6 & 63] : '=';
    out[o++] = '=';
  }
  out[o] = '\0';
}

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
  ws_base64(digest, sizeof digest, out);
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

static void ws_emit_error(TsWs *w, const char *msg) {
  if (!tsi_listening(w->on_error)) return;
  // The error is handed over rather than lent: a listener that keeps it holds
  // the only reference, and dropping it here would be a use after free the
  // moment one did.
  tsi_emit1(&w->on_error, tsi_error_new(msg));
}

// The terminal state, which is where the listener lists go back.
//
// A listener that captured its own socket is a reference from the socket to
// itself, which is what every echo written against this looks like. Releasing
// the lists here rather than waiting for a count that will not fall is the
// same rule `net.Socket` follows and the reason `examples/leaks/` can measure
// one at two sizes.
static void ws_server_forget(struct TsWsServer *s, TsWs *w);

static void ws_finish(TsWs *w) {
  if (w->state == WS_CLOSED) return;
  w->state = WS_CLOSED;
  // A reference for the length of this. Leaving the server's `clients` set
  // releases the one that set held, which may be the last: nothing below would
  // otherwise be reading a live socket.
  ts_ws_dup(w);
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
    tsi_emit_close(&w->on_close, (double)w->close_code, reason);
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
static void ws_frame(TsWs *w, int op, const unsigned char *payload, size_t n,
                     int fin) {
  unsigned char head[14];
  size_t hn = 0;
  head[hn++] = (unsigned char)((fin ? 0x80 : 0) | (op & 0x0F));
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
  ws_put(&w->out, &w->out_len, &w->out_cap, head, hn);
  if (!n) return;
  ws_reserve(&w->out, &w->out_cap, w->out_len + n);
  unsigned char *dst = w->out + w->out_len;
  if (w->is_client) {
    for (size_t i = 0; i < n; i++) dst[i] = (unsigned char)(payload[i] ^ key[i & 3]);
  } else {
    memcpy(dst, payload, n);
  }
  w->out_len += n;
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
static void ws_deliver(TsWs *w, const unsigned char *p, size_t n, int bin) {
  if (!tsi_listening(w->on_message)) return;
  TsArray *bytes = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(bytes->data, p, n);
  tsi_emit_data(&w->on_message, bytes, bin != 0);
  ts_array_drop(bytes);
}

// One frame out of what has arrived, or zero when there is not a whole one
// yet. Answers -1 when the connection has been failed.
static int ws_one_frame(TsWs *w, size_t *used) {
  const unsigned char *p = w->acc;
  size_t n = w->acc_len;
  if (n < 2) return 0;
  int fin = (p[0] & 0x80) != 0;
  int rsv = p[0] & 0x70;
  int op = p[0] & 0x0F;
  int masked = (p[1] & 0x80) != 0;
  uint64_t len = p[1] & 0x7F;
  size_t at = 2;
  // No extension was negotiated, so a reserved bit set is a peer speaking
  // something this end never agreed to.
  if (rsv) {
    ws_fail(w, 1002, "a reserved bit was set and no extension was negotiated");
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
  if (len > WS_MAX_FRAME) {
    ws_fail(w, 1009, "the frame is larger than this runtime will assemble");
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

  unsigned char *body = w->acc + at;
  if (masked) {
    for (uint64_t i = 0; i < len; i++) body[i] = (unsigned char)(body[i] ^ key[i & 3]);
  }
  *used = at + (size_t)len;

  if (control) {
    if (op == WS_PING || op == WS_PONG) {
      // The answer goes first and is not conditional on anything listening:
      // an endpoint owes a pong for every ping it takes.
      if (op == WS_PING) ws_frame(w, WS_PONG, body, (size_t)len, 1);
      TsListener **list = op == WS_PING ? &w->on_ping : &w->on_pong;
      if (tsi_listening(*list)) {
        TsArray *bytes = ts_array_new(1, (int64_t)len, NULL);
        if (len) memcpy(bytes->data, body, (size_t)len);
        tsi_emit1(list, bytes);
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
    // Which end started the handshake decides what happens next, and it is
    // the difference between a close that ends here and one that waits.
    //
    // The end that sent the first close frame closes the connection once the
    // peer's answer arrives; the end that is answering waits for that, because
    // the `close` event is about the *connection* being closed and not about
    // the frame. Node's client does exactly this: it answers, waits, and fires
    // `close` when the socket ends. Firing it on the answer put the two events
    // in the wrong order against every peer.
    int initiated = w->close_sent;
    w->close_code = code;
    if (w->close_reason) ts_str_drop(w->close_reason);
    w->close_reason = reason ? reason : ts_str_new_lit("");
    w->clean = 1;
    // The answer carries the code and no reason, which is what node sends and
    // what the standard allows: a reason is the initiator's to give.
    ws_send_close(w, code == 1005 ? 1000 : code, NULL, 0);
    w->state = WS_CLOSING;
    ws_pump(w);
    if (initiated) ws_finish(w);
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
  } else {
    w->frag_op = op;
    w->frag_len = 0;
  }
  if (w->frag_len + (size_t)len > WS_MAX_MESSAGE) {
    ws_fail(w, 1009, "the message is larger than this runtime will assemble");
    return -1;
  }
  ws_put(&w->frag, &w->frag_len, &w->frag_cap, body, (size_t)len);
  if (!fin) return 1;

  int bin = w->frag_op == WS_BINARY;
  // A text message has to be valid UTF-8, and the standard says a connection
  // carrying one that is not is failed rather than substituted.
  if (!bin) {
    TsString *check = ws_str_utf8((const char *)w->frag, w->frag_len);
    if (!check) {
      ws_fail(w, 1007, "a text message was not valid UTF-8");
      return -1;
    }
    ts_str_drop(check);
  }
  size_t mlen = w->frag_len;
  w->frag_op = 0;
  w->frag_len = 0;
  ws_deliver(w, w->frag, mlen, bin);
  return 1;
}

static void ws_parse(TsWs *w) {
  size_t off = 0;
  while (w->state != WS_CLOSED) {
    size_t used = 0;
    // The parser reads from the front, so what has been consumed is dropped
    // before each frame rather than after the loop: a close inside one of them
    // ends the connection with the rest still here.
    if (off) {
      memmove(w->acc, w->acc + off, w->acc_len - off);
      w->acc_len -= off;
      off = 0;
    }
    int r = ws_one_frame(w, &used);
    if (r <= 0) break;
    off = used;
  }
  if (off) {
    memmove(w->acc, w->acc + off, w->acc_len - off);
    w->acc_len -= off;
  }
}

// ------------------------------------------------------- driving the socket

typedef struct WsStep {
  TsWs *w;
  TsPromise *p;
} WsStep;

static void step_drop(void *p) {
  WsStep *s = p;
  ts_promise_drop(s->p);
  ts_ws_drop(s->w);
  free(s);
}

static void ws_chain(TsWs *w, TsPromise *p, void (*resume)(void *)) {
  WsStep *s = malloc(sizeof *s);
  if (!s) trap("out of memory driving a WebSocket");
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
  ws_parse(w);
  ws_pump(w);
}

static void ws_write_settled(void *p) {
  WsStep *st = p;
  TsWs *w = st->w;
  w->writing = 0;
  if (w->sending) {
    ts_array_drop(w->sending);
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
  ws_pump(w);
}

// One turn: everything queued goes out, and a read is started if there is not
// one outstanding. The socket layer allows one operation per direction, which
// is what the two flags are.
static void ws_pump(TsWs *w) {
  if (w->state == WS_CLOSED || !w->watch) return;
  if (!w->writing && w->out_len) {
    TsArray *a = ts_array_new(1, (int64_t)w->out_len, NULL);
    memcpy(a->data, w->out, w->out_len);
    w->out_len = 0;
    w->sending = a;
    w->writing = 1;
    TsPromise *p = ts_socket_write(w->watch, a);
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
  ws_base64(nonce, sizeof nonce, key);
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
  ws_put(&w->out, &w->out_len, &w->out_cap, head, (size_t)n);
  if (protocols && protocols->len) {
    ws_put(&w->out, &w->out_len, &w->out_cap, "Sec-WebSocket-Protocol: ", 24);
    ws_put(&w->out, &w->out_len, &w->out_cap, tsi_bytes(protocols),
           (size_t)protocols->len);
    ws_put(&w->out, &w->out_len, &w->out_cap, "\r\n", 2);
  }
  ws_put(&w->out, &w->out_len, &w->out_cap, "\r\n", 2);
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
  w->state = WS_OPEN;
  tsi_emit0(&w->on_open);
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
  // second one leaked a watcher a connection, which `examples/leaks/` reads at
  // two sizes and nothing else could see: the socket still worked.
  w->watch = sock;
  if (!w->inbuf) w->inbuf = ts_array_new(1, WS_READ_CHUNK, NULL);
  // The request is already queued; this is the write that sends it and the
  // read that takes the answer.
  if (w->out_len) {
    TsArray *a = ts_array_new(1, (int64_t)w->out_len, NULL);
    memcpy(a->data, w->out, w->out_len);
    w->out_len = 0;
    w->sending = a;
    w->writing = 1;
    TsPromise *wp = ts_socket_write(w->watch, a);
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
TsPromise *ts_tls_connect(TsString *host, double port, void *ctx,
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
  TsPromise *p = ts_tls_connect(hs, (double)port, ctx, name);
  ts_str_drop(hs);
  return p;
}

void *ts_ws_connect(TsString *url, TsString *protocols, void *ctx,
                    TsString *servername) {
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
                   const char *rest, size_t rest_len) {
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
  ws_put(&w->out, &w->out_len, &w->out_cap, head, (size_t)n);
  if (protocol && protocol_len) {
    ws_put(&w->out, &w->out_len, &w->out_cap, "Sec-WebSocket-Protocol: ", 24);
    ws_put(&w->out, &w->out_len, &w->out_cap, protocol, protocol_len);
    ws_put(&w->out, &w->out_len, &w->out_cap, "\r\n", 2);
    w->protocol = ws_str_utf8(protocol, protocol_len);
  }
  ws_put(&w->out, &w->out_len, &w->out_cap, "\r\n", 2);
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
  tsi_emit0(&w->on_open);
  if (w->acc_len) ws_parse(w);
  ws_pump(w);
}

// ------------------------------------------------------------- the surface

int32_t ts_ws_ready_state(TsWs *w) { return w->state; }

TsString *ts_ws_url(TsWs *w) {
  TsString *s = w->url ? w->url : ts_str_new_lit("");
  ts_str_dup(s);
  return s;
}

TsString *ts_ws_protocol(TsWs *w) {
  TsString *s = w->protocol ? w->protocol : ts_str_new_lit("");
  ts_str_dup(s);
  return s;
}

// What is queued here and has not been handed to the socket, which is what
// node calls `bufferedAmount`. The one in flight counts too: a program asking
// whether it is behind means both.
double ts_ws_buffered(TsWs *w) {
  size_t n = w->out_len;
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
  ws_send_message(w, WS_TEXT, (const unsigned char *)tsi_bytes(s), (size_t)s->len);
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
  ws_pump(w);
}

// The listeners, one helper per event, which is what `src/api/event.rs` names.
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
// **It is an `http.Server` with a hook on its upgrade**, not a second accept
// loop. Everything a connection costs is already paid there: the parser, the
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
  w->srv_next = s->conns;
  if (s->conns) s->conns->srv_at = &w->srv_next;
  s->conns = w;
  w->srv_at = &s->conns;
  if (s->clients) {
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
  if (s->http) {
    tsi_http_set_upgrade(s->http, NULL, NULL);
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
  if (s->http) ts_http_drop(s->http);
  if (s->host) ts_str_drop(s->host);
  free(s->path);
  ts_free(s, (int64_t)sizeof(TsWsServer));
}

TS_ELEM_OPS(ts_elem_wssrv, void, ts_ws_server_dup, ts_ws_server_drop);

// `ws`'s `shouldHandle`: the target up to its query, compared with the `path`
// option. Everything is taken where none was written.
static int ws_server_accepts(void *owner, const char *target, size_t len) {
  TsWsServer *s = owner;
  if (s->closed) return 0;
  if (!s->path) return 1;
  const char *q = memchr(target, '?', len);
  size_t n = q ? (size_t)(q - target) : len;
  return n == s->path_len && memcmp(target, s->path, n) == 0;
}

static void ws_server_upgraded(void *owner, TsMessage *req, void *ws) {
  TsWsServer *s = owner;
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

static const TsUpgradeHooks ws_server_hooks = {ws_server_accepts,
                                               ws_server_upgraded};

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

static void ws_server_bound(void *p) {
  WsSrvStep *st = p;
  TsWsServer *s = st->s;
  if (tsi_promise_state(st->p) == 2) {
    // Node's rule for an emitter with nothing listening for `error` is to
    // throw it, and `ws` inherits it: a server on a port already in use has to
    // say so rather than sit there bound to nothing.
    void *err = ts_promise_take_error(st->p);
    if (!tsi_listening(s->on_error)) ts_throw(err, tsi_error_ops);
    // Handed over rather than lent, for the reason `ws_emit_error` gives: a
    // listener that keeps it holds the only reference.
    tsi_emit1(&s->on_error, err);
    return;
  }
  // `ts_promise_take_value` hands over a reference already taken, and the one
  // `ts_http_create_server` made is the one this server owns. Keeping a second
  // is what leaked a watcher per connection the last time it was not read.
  uint64_t v = ts_promise_take_value(st->p);
  void *h;
  memcpy(&h, &v, sizeof h);
  if (h) ts_http_drop(h);
  tsi_emit0(&s->on_listening);
}

// The turn after the constructor, which is what the banner above is about.
static void ws_server_bind(void *p) {
  TsWsServer *s = p;
  if (s->closed) return;
  // The reference the bind's promise settles with, for the reason
  // `ts_http_listen` takes one: this server is holding its own and the promise
  // releases what it was settled with.
  ts_http_dup(s->http);
  TsPromise *bp = tsi_http_bind(s->host, s->port, s->http);
  WsSrvStep *st = malloc(sizeof *st);
  if (!st) trap("out of memory starting a WebSocket server");
  st->s = s;
  ts_ws_server_dup(s);
  st->p = bp;
  ts_promise_dup(bp);
  tsi_promise_continue(bp, ws_server_bound, st, ws_srv_step_drop);
  // The reference this call holds, which is the one `ts_http_listen` gives
  // back at the same point.
  ts_promise_drop(bp);
}

TsWsServer *ts_ws_server_new(TsString *host, double port, TsString *path) {
  TsWsServer *s = ts_alloc((int64_t)sizeof(TsWsServer));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_WSSRV;
  s->http = ts_http_create_server();
  tsi_http_set_upgrade(s->http, s, &ws_server_hooks);
  s->host = host ? host : ts_str_new_lit("127.0.0.1");
  if (host) ts_str_dup(host);
  s->port = port;
  if (path) {
    s->path_len = (size_t)path->len;
    s->path = malloc(s->path_len ? s->path_len : 1);
    if (!s->path) trap("out of memory starting a WebSocket server");
    memcpy(s->path, tsi_bytes(path), s->path_len);
  }
  ts_ws_server_dup(s);
  tsi_defer(ws_server_bind, s, ts_ws_server_drop);
  return s;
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
    for (TsWs *w = s->conns; w; w = w->srv_next) {
      uint64_t *slot = ts_map_insert(s->clients, 0, (TsString *)w);
      *slot = 0;
    }
  }
  ts_map_dup(s->clients);
  return s->clients;
}

void *ts_ws_server_address(TsWsServer *s, const TsElemOps *ops) {
  return ts_http_address_info(s->http, ops);
}

TsPromise *ts_ws_server_close(TsWsServer *s) {
  TsPromise *p = tsi_promise_for_void();
  ws_server_stop(s, 1);
  tsi_promise_settle_void(p);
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
