// The HTTP server, and the two places the rest of the runtime reaches it.
//
// A connection is a counted object the poller holds, exactly as a socket is,
// and the two are told apart by the `kind` in their first eight bytes. That is
// why `deliver` in `async.c` routes an event rather than calling one of them:
// the poller has one kind of tag and there are two kinds of owner.
#ifndef TS_HTTP_H
#define TS_HTTP_H

#include "rt.h"

typedef struct TsHttp TsHttp;
typedef struct TsPromise TsPromise;
typedef struct TsString TsString;

// The counting pair, which `rc.rs` names for a `Server`, and the table a
// promise settling with one is given so that it releases through the right
// destructor.
void ts_http_dup(void *h);
void ts_http_drop(void *h);
extern const TsElemOps ts_elem_http;

// One poller event for a listening socket or a connection.
void tsi_http_event(void *tag, int32_t what, int32_t err);

// Answers rendered and not yet sent, sent now. The loop calls this in the one
// place it matters, immediately before it would sleep: a connection holds the
// answers to a batch so that they leave in one `send` rather than one each,
// and the sleep is the moment that stops being free.
void tsi_http_flush_held(void);

// The bind, which is `net.c`'s: resolving a name is the one part that blocks
// and there is no reason to have two of it. `net.c` calls back into
// `tsi_http_listening` with the descriptor it opened.
TsPromise *tsi_http_bind(TsString *host, double port, void *server);
// The same with the connection queue the program chose, which is `ws`'s
// `backlog` and node's `listen` third argument.
TsPromise *tsi_http_bind_at(TsString *host, double port, void *server,
                            double backlog);
void tsi_http_listening(void *server, int fd, const char *address, int32_t port,
                        TsPromise *opened);

// The node-shaped server, for the one caller that builds one without being a
// program: `runtime/ws.c`'s `WebSocketServer` is an `http.Server` with a hook
// on its upgrade rather than a second accept loop.
TsHttp *ts_http_create_server(void);
TsPromise *ts_http_close(TsHttp *h);
void *ts_http_address_info(TsHttp *h, const TsElemOps *ops);

typedef struct TsMessage TsMessage;

// Who takes a request that stops being one, where it is not a listener.
//
// A `WebSocketServer` hands its `connection` listener its own socket and keeps
// its own set of the open ones, neither of which is a closure this file could
// call, so the boundary is a table rather than an event. `runtime/ws.c` is the
// only caller of `tsi_http_set_upgrade`, and it clears the hook before it lets
// the server go, which is what makes `owner` a borrow rather than a count.
typedef struct TsUpgradeHooks {
  // Whether this handshake is one the owner takes. Answering zero is a 400 and
  // no socket is made for it at all, which is what `ws`'s `path` option and
  // its `verifyClient` both are. The target is borrowed out of the read buffer
  // so a path compare costs nothing; the request is there for an owner that
  // has to look at more than the target.
  int (*accepts)(void *owner, const char *target, size_t len, TsMessage *req);
  // The socket, and the request that asked for it. Both are borrowed: the
  // caller holds a reference on each across the call.
  void (*upgraded)(void *owner, TsMessage *req, void *ws);
  // The bind, for an owner that forwards it. `ws` emits `listening` whether it
  // made the server or was handed one, so this fires from the same place the
  // `listening` event does.
  void (*listening)(void *owner);
  // Which of the subprotocols the client offered the owner takes, written into
  // `out` and its length into `len`. Zero sends no `Sec-WebSocket-Protocol` at
  // all; without a hook the first offered is chosen.
  void (*protocol)(void *owner, TsArray *offered, TsMessage *req, char *out,
                   size_t cap, size_t *len);
  // What the owner agrees of the extensions the client offered, written into
  // `out` as the `Sec-WebSocket-Extensions` value the 101 carries. Zero sends
  // no field, which is what agreeing to none means.
  void (*extensions)(void *owner, const char *offer, size_t n, char *out,
                     size_t cap, size_t *len);
} TsUpgradeHooks;

void tsi_http_set_upgrade(TsHttp *h, void *owner, const TsUpgradeHooks *hooks);

// What a WebSocket handshake asked for and was given: the row its key is in,
// and the protocol and extensions the owner chose, empty where none.
typedef struct TsWsOffer {
  int32_t key_row;
  char proto[256];
  size_t proto_len;
  char ext[256];
  size_t ext_len;
} TsWsOffer;
int tsi_http_ws_check(void *owner, const TsUpgradeHooks *hooks, TsMessage *req, TsWsOffer *o);
const char *tsi_http_ws_key(TsMessage *req, const TsWsOffer *o, size_t *len);
// Who already has them, so a second `WebSocketServer` on one server joins that
// one's chain rather than replacing it. Null where nothing is attached.
void *tsi_http_upgrade_owner(const TsHttp *h);
// This server exists only to be upgraded, so a plain request to it is answered
// 426 rather than 500. `new WebSocketServer({ port })` is the only caller, and
// `ws` gets the same answer by installing a request handler on the server it
// creates.
void tsi_http_upgrade_only(TsHttp *h);

typedef struct TsStream TsStream;
typedef struct TsHeaders TsHeaders;

// Which of the four a waiting reader is, so that a body still arriving settles
// as the one that asked for it. One slot per message, because a body may be
// read once and there is never a second question outstanding.
enum {
  TS_BODY_AS_TEXT = 0,
  TS_BODY_AS_BYTES = 1,
  TS_BODY_AS_JSON = 2,
  TS_BODY_AS_BUFFER = 3,
  TS_BODY_AS_BLOB = 4,
  TS_BODY_AS_FORM = 5,
};

// Who is still filling a body, as a table the message holds rather than as
// calls by name.
//
// A server connection and a client request both fill a message a program
// already has, and what the message asks either of them is the same two
// questions: park a promise for the whole body, or hand over a stream for the
// pieces. It is a table for the reason `TsTlsOps` is one: `http.c` is on every
// program's path and `httpc.c` is not, so naming one from the other would put
// the client into every program that runs a server.
typedef struct TsBodyOps {
  void (*await_body)(void *owner, TsMessage *m, TsPromise *p, int32_t as);
  TsStream *(*body_stream)(void *owner, TsMessage *m);
  // `res.destroy()` on node's client surface: the rest of the body is not
  // wanted and the connection goes. NULL where a filler has no such notion.
  void (*destroy)(void *owner, TsMessage *m);
} TsBodyOps;

// What a built `Request` carries for the `fetch` that sends it: the
// redirect mode, 1 to follow, 0 to hand back and 2 to fail, and its signal.
int32_t tsi_msg_redirect_mode(const TsMessage *m);
struct TsSignal *tsi_msg_signal(const TsMessage *m);

// A filler, which the message holds borrowed: the filler outlives the body it
// is filling and clears this when there is no more. `NULL` ops means the body
// is whole, which is every message nothing is still writing to.
void tsi_msg_set_filler(TsMessage *m, void *owner, const TsBodyOps *ops);

// A reader that asked before the bytes were here, and the two ways it ends.
// Any filler drives these: the promise belongs to the message whose body it is
// waiting for, so there is one slot and one settle whichever side filled it.
void tsi_msg_park_body(TsMessage *m, TsPromise *p, int32_t as);
void tsi_msg_body_settled(TsMessage *m);
void tsi_msg_body_failed(TsMessage *m, const char *why);
void tsi_msg_body_rejected(TsMessage *m, void *err);

// Bytes of a body that is still arriving, and the end of it, for a filler with
// no buffer of its own. The push answers whether the consumer wants more,
// which is the backpressure a filler that can stop reading acts on.
int32_t tsi_msg_body_push(TsMessage *m, const char *p, int64_t n);
void tsi_msg_body_done(TsMessage *m);
// The body to whatever registered for it with `on("data")` and `on("end")`,
// which is how node's own surface reads one. A listener registers and returns,
// and this is what runs after that.
void tsi_msg_deliver_body(TsMessage *m, int close_after);
void tsi_msg_drop_body(TsMessage *m);
void tsi_msg_trim_body(TsMessage *m, int64_t len);
// The stream a filler is feeding, which it makes and the message keeps. NULL
// until the program asks for `res.body`.
TsStream *tsi_msg_stream(const TsMessage *m);
void tsi_msg_set_stream(TsMessage *m, TsStream *s);

// A `Response` built by something other than a handler, which is what an HTTP
// client answers with. `runtime/http2.c` is the caller: the object, its
// headers and its body all belong to this file, and a second implementation of
// them would be a second `Response` that `text()` and `json()` did not know
// about.
//
// `set_header` copies both slices. `take_body` takes ownership of `bytes`,
// which must have come from `malloc`; passing null leaves the response with no
// body at all, which is what a 204 has.
TsMessage *tsi_msg_new_response(int32_t status);
void tsi_msg_set_header(TsMessage *m, const char *name, size_t nlen,
                        const char *value, size_t vlen);
// The same with `kept` from `HeaderRow`, for bytes that last the whole run.
void tsi_msg_set_header_kept(TsMessage *m, const char *name, size_t nlen,
                             const char *value, size_t vlen, uint8_t kept);
void tsi_msg_take_body(TsMessage *m, char *bytes, int64_t len);
// The same as `set_header` where a repeated name has to join rather than
// repeat, which is what a response read off a wire needs: `Headers.get` reads
// one value per name and the field grammar says a repeat means a comma.
void tsi_msg_append_header(TsMessage *m, const char *name, size_t nlen,
                           const char *value, size_t vlen);
extern const TsElemOps ts_elem_msg;
void ts_msg_dup(void *p);
void ts_msg_drop(void *p);
void ts_msg_set_status(TsMessage *m, double code);
// The status of a message read off a wire, which is the peer's own and is
// held to the range alone: what a constructor's init may say is not asked.
void tsi_msg_set_wire_status(TsMessage *m, int32_t code);
// The method and the target on a request this file made, replaced in place.
// An HTTP/2 request learns both from pseudo-headers rather than from a start
// line, and they arrive after the object does.
void tsi_msg_set_line(TsMessage *m, const char *method, const char *url);
// The reason phrase the wire carried, and whether a redirect was followed to
// get here. Neither can be derived from the status: node answers the empty
// string for a code it has no phrase for, and `redirected` is the only thing
// about a chain that survives it.
void tsi_msg_set_status_text(TsMessage *m, const char *text, size_t len);
// The reason phrase for a status, which is node's `http.STATUS_CODES` and is
// one table because a server writes it on the status line and a client reads
// it back: two of them would disagree, and did.
const char *tsi_status_text(int32_t code);
void tsi_msg_set_redirected(TsMessage *m);
// `Response.type`: 0 `default`, 1 `basic`, 2 `error`. A client sets the second
// on everything it fetches.
void tsi_msg_set_type(TsMessage *m, int32_t which);
void tsi_msg_set_version(TsMessage *m, int32_t minor);
// The method and the target of a message somebody else made, which is what an
// HTTP client needs of a `Request` it was handed rather than an init.
TsString *ts_msg_method(TsMessage *m);
TsString *ts_msg_url(TsMessage *m);
TsHeaders *ts_msg_headers(TsMessage *m);

// A `Request` built by something other than the HTTP/1.1 parser, which is what
// an HTTP/2 server hands its handler. The method and the target are copied.
TsMessage *tsi_msg_new_request(const char *method, size_t mlen, const char *url,
                               size_t ulen);
// And what a `Response` holds, for a caller that has to put it on a wire this
// file does not write. `tsi_msg_body` answers the bytes and their length, or
// null where the response has neither a string body nor a byte one; a body
// that is a stream answers null too and `tsi_msg_streamed` says which of the
// two it was.
int32_t tsi_msg_status(const TsMessage *m);
int32_t tsi_msg_header_count(const TsMessage *m);
void tsi_msg_header_at(const TsMessage *m, int32_t i, const char **name,
                       size_t *nlen, const char **value, size_t *vlen);
const char *tsi_msg_body(const TsMessage *m, size_t *len);

// What a thread `serve({ workers })` started joins: what the first thread
// bound the socket as, and, once it has reached its `serve` call, the server
// it answers on and the queue the first thread hands it connections through.
// Set on the thread before its entry runs, and taken by that call.
typedef struct TsServeJoin {
  int32_t wanted;
  int32_t ready;
  int32_t port;
  char address[64];
  void *server;
  void *queue;
} TsServeJoin;
extern _Thread_local TsServeJoin *tsi_serve_join;
void *tsi_worker_serving(void (*entry)(void), void (*end)(void), const TsServeJoin *join);
struct TsWork;
int32_t tsi_worker_hand(void *w, struct TsWork *work, void **server);
void tsi_serve_joined(TsServeJoin *join, void *server, void *queue);
[[noreturn]] void tsi_serve_forever(void);
void *ts_worker_terminate(void *p);
void ts_worker_drop(void *p);
struct TsStream *tsi_msg_take_stream(TsMessage *m);
int32_t tsi_msg_streamed(const TsMessage *m);

// A `Headers` read row by row, which is what a client writing a request line
// by line needs and what `get` cannot answer: a name may repeat, and the order
// is the one the program appended in.
void ts_headers_dup(void *h);
// A copy rather than a second name for one set, which is what filling a header
// list from an init is.
TsHeaders *ts_headers_copy(TsHeaders *from);
void ts_headers_drop(void *h);
// An empty header list and one row into it, for a caller building a request
// the program did not write: `runtime/eventsource.c` sends `Accept` and
// `Last-Event-ID` of its own.
TsHeaders *ts_headers_new(void);
void ts_headers_set(TsHeaders *h, TsString *name, TsString *value);
// A body still arriving, as the stream that is filling. Null where the message
// has no body at all.
void *ts_msg_body_stream(TsMessage *m);
// A `Response` over a stream, which is what an event stream is.
TsMessage *ts_response_new_stream(TsStream *body);
// A `Request` a caller builds whole and the `fetch` of it, for the WASI
// host's `wasi:http/client`, which sends a component's request through the
// runtime's own client: `runtime/wasi3_send.c`. A `Response` over bytes and
// its status, for the same host answering a component's response to the
// program: `runtime/wasi3_http.c`.
TsMessage *ts_request_new(TsString *url, TsString *method, TsHeaders *headers, TsString *body_str, TsArray *body_bytes,
                          int32_t form);
TsPromise *ts_fetch_request(TsMessage *req, int32_t follow, void *signal);
TsMessage *ts_response_new_bytes(TsArray *body);
TsPromise *ts_msg_bytes(TsMessage *m);
void ts_headers_append(TsHeaders *h, TsString *name, TsString *value);
int32_t tsi_headers_count(const TsHeaders *h);
void tsi_headers_at(const TsHeaders *h, int32_t i, const char **name,
                    size_t *nlen, const char **value, size_t *vlen);

#endif
