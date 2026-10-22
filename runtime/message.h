// The objects `message.c` lays out, for the server that fills them in.
//
// `http.h` is what the rest of the runtime sees of a message: the calls, the
// counting pair and the filler's table. This is the half only the two units
// that touch a message's fields share, which is `message.c` and `http.c`, and
// it is a header rather than one file because the server reads what it parsed
// straight into these and a call per field would be the parse again.
#ifndef TS_MESSAGE_H
#define TS_MESSAGE_H

#include "http.h"

#include "async.h"
#include "emitter.h"
#include "rt.h"

// `kept` says which of a row's two byte strings last the whole run, a C
// literal or a string the program wrote as one, and are pointed at rather
// than copied: those are never freed. It means nothing in a list that is not
// `owned`, whose rows all point into a buffer.
enum { HDR_NAME_KEPT = 1, HDR_VALUE_KEPT = 2 };
typedef struct {
  const char *name;
  const char *value;
  int32_t name_len;
  int32_t value_len;
  uint8_t kept;
} HeaderRow;

typedef struct TsHeaders {
  int32_t rc;
  int32_t kind;
  // Whether each row's bytes are this list's own or point into the loop's
  // read buffer. A request's are borrowed until something keeps them.
  int32_t owned;
  int32_t n;
  int32_t cap;
  HeaderRow *rows;
  // The first rows, in the list itself: most messages carry a handful, and a
  // block of rows of their own was an allocation and a release apiece.
  HeaderRow inline_rows[4];
} TsHeaders;

// --------------------------------------------------------------- a message
//
// One layout for both halves. A request carries a method and a target and a
// response carries a status, and nothing else about them differs enough to be
// worth two objects and two counting pairs. The type checker is what keeps
// `res.method` from compiling.

typedef struct TsMessage {
  int32_t rc;
  int32_t kind;
  int32_t status;
  // Whether `method` and `url` point at bytes this owns.
  int32_t owned;
  // Of an owned line, which half points at bytes something else keeps: a
  // method the standard's list spells, and a URL that is `url_str`'s own.
  int32_t line_kept;
  const char *method;
  const char *url;
  int32_t method_len;
  int32_t url_len;
  // The strings `method` and `url` were last read as, kept so each read is
  // a count rather than a copy: a router reads both on every request.
  struct TsString *method_str;
  struct TsString *url_str;
  // `Request.url` made absolute, built the first time it is read.
  struct TsString *abs_url;
  // A body, in whichever of its two forms. A response built from a string
  // holds the string; a request holds the bytes that arrived, borrowed from
  // wherever they are sitting until something keeps the request. That is a
  // second ownership flag rather than the one above because the two are
  // decided at different moments: a request whose body straddles two reads has
  // its method and target copied while its body is still on its way.
  TsString *body;
  const char *raw;
  int64_t raw_len;
  int32_t raw_owned;
  // Room past `raw_len`, for a body this message is accumulating itself. Only
  // a filler with no buffer of its own uses it: the server hands over the
  // connection's buffer whole, and a client has nowhere else to put the bytes.
  int64_t raw_cap;
  // Whether the whole message has arrived, which is `req.complete`.
  //
  // Not "nothing is filling it": node's is false inside a handler even for a
  // body that came with the head, because it is set when the stream ends and
  // the stream ends after the handler has had its turn to listen. So this is
  // set where the `end` event fires, which is the same moment.
  int32_t complete;
  // Whether the body has been read. A body is a stream in the standard and
  // reading one disturbs it, so the second `text()` or `bytes()` answers a
  // rejected promise rather than the bytes again. A message with no body at
  // all is never disturbed, which is why `new Response().text()` may be called
  // twice and `new Response("").text()` may not.
  int32_t body_used;
  // `req.body`, made on the first read of it and the same object after. A
  // request nobody streams never has one.
  TsStream *stream;
  // Who is still filling this body, borrowed and cleared the moment the body
  // is complete. It is what `text()` needs to answer a promise that settles
  // later rather than a wrong answer now, and what `body` needs to hand the
  // stream a source. A message whose body arrived whole never has one, which
  // is every request a client sent in one go.
  //
  // A table rather than a `TsHttp *` because there are two fillers and only
  // one of them is in this file: `http.h` carries why that matters.
  void *filler;
  const TsBodyOps *fill_ops;
  // What a `text()`, `bytes()`, `json()` or `arrayBuffer()` that asked before
  // the bytes were here is waiting on, and which of the four it was.
  TsPromise *body_promise;
  int32_t body_promise_as;
  // What a parked `formData()` builds its answer with: the entry union's
  // counting pair and the two tags, which are the program's own.
  const TsElemOps *form_values;
  int32_t form_string_tag;
  int32_t form_file_tag;
  TsHeaders *headers;
  // The node-shaped response, which is a `ServerResponse` rather than a
  // `Response`: the handler is handed one to fill in and finishes it later.
  // NULL for every message `serve` makes, which is all of them until a program
  // calls `createServer`.
  struct SrvRes *srv;
  // The reason phrase a response carried, or NULL for the status's own. A
  // client reads it off the wire and `new Response(b, { statusText })` writes
  // one; both are observable and neither can be derived from the status, node
  // answering the empty string for a code it has no phrase for.
  char *status_text;
  // Whether a redirect was followed to get here, which is `Response.redirected`
  // and the one thing about the chain that survives it.
  int32_t redirected;
  // The minor version of HTTP/1 this message was, which is the `1` in
  // `httpVersion`'s "1.1" and is `0` for a peer that spoke 1.0. A message the
  // program built has none and answers node's default.
  int32_t http_minor;
  // `Response.type`, as the three this can be: 0 `default`, which is a
  // response the program built, 1 `basic`, which is one a client fetched, and
  // 2 `error`, which is `Response.error()`. The other two the standard names,
  // `cors` and `opaque`, are a browser's answer to a cross-origin policy that
  // has no meaning outside one.
  int32_t msg_type;
  // Node's `req.socket`: a view over the connection this arrived on, which
  // the server builds when a program first asks and closes with the
  // connection, and which the client hands its response. Counted through the
  // pair beside it, because `net.c` is not this file's to name. NULL until
  // asked for, and for a message nothing carried.
  void *socket;
  void (*socket_drop)(void *);
  // The connection a server's message belongs to while that connection is
  // open, borrowed: `conn_ops->socket` builds the view above and `forget` is
  // how a message that is going stops being one the connection will tell.
  // `http.c` clears it when the connection closes, walking `conn_next`.
  void *conn;
  const struct TsConnOps *conn_ops;
  struct TsMessage *conn_next;
  // A built `Request`'s own settings, which `fetch(request)` reads where the
  // call gave none: `redirect` as the client's mode, the signal, and the
  // words the standard's other fields hold, each as its index into the list
  // `request_words` in `message.c` spells.
  int32_t redirect_mode;
  TsSignal *signal;
  int8_t cache, credentials, mode, referrer_policy, priority;
  int32_t keepalive;
  // A request whose body is a stream an init gave it, and whether that init
  // said `duplex: "half"`, which node requires beside one.
  int32_t stream_init;
  int32_t duplex_half;
  TsString *referrer;
  TsString *integrity;
  // What `req.on("data")` and `req.on("end")` registered.
  //
  // Node's `IncomingMessage` is a stream and a program reads its body by
  // listening for the bytes. The bytes are already here by the time a handler
  // runs, `serve` having buffered them, so what these are for is the shape
  // rather than the plumbing: a listener registers and then returns, and the
  // body is handed over after that.
  TsListener *on_data;
  TsListener *on_end;
  // The rest of node's two message surfaces. A request's `close` follows
  // its `end`, and `aborted` and `error` come first where the connection
  // went before the body had; a response's `finish` is its bytes leaving
  // and `close` follows, or comes alone where the connection went first.
  TsListener *on_close;
  TsListener *on_finish;
  TsListener *on_error;
  TsListener *on_aborted;
  // Whether `close` has been delivered, which happens once.
  int32_t closed;
  // Whether the connection went before the body had, which is `aborted`.
  int32_t was_aborted;
  // The trailers a chunked body ended with, owned rows, or NULL where the
  // body carried none or was not chunked.
  TsHeaders *trailers;
} TsMessage;

// Lets go of the strings `method` and `url` were read as, where the line is
// about to change.
void tsi_msg_forget_line(TsMessage *m);
// Gives back the method and target a message copied, where it owns them.
void tsi_msg_line_free(TsMessage *m);

// What a message asks of the connection it arrived on. `socket` answers the
// view `req.socket` is, one reference; `forget` unlinks a message that is
// being freed.
typedef struct TsConnOps {
  void *(*socket)(void *conn, TsMessage *m);
  void (*forget)(void *conn, TsMessage *m);
  // `destroy` on either message, which on a server is the connection.
  void (*destroy)(void *conn, TsMessage *m);
  // Whether the connection has a record layer under it, which is the scheme
  // a request's absolute URL is written with.
  int32_t (*secure)(void *conn);
} TsConnOps;

// What a `ServerResponse` is over a `Response`: somewhere to accumulate the
// body, and the promise `end` settles.
//
// The promise is why this is an adapter rather than a second server. A handler
// answering a promise is a path `serve` already has, with the parking, the
// ordering and the batching already written; `createServer` builds one, hands
// the program a response object, and lets `end` settle it. Everything after
// that is the code that was already there.
typedef struct SrvRes {
  char *out;
  int64_t len;
  int64_t cap;
  TsPromise *done;
  int32_t ended;
  // Whether anything has committed the head, which is what `headersSent`
  // answers. Node sets it when the head goes on the wire, which is at
  // `writeHead` or at the first `write`; nothing goes out here before `end`,
  // so what this records is the same decision at the same moment rather than
  // the send.
  int32_t head_sent;
  // Whether `write` was called before `end`.
  //
  // Node's framing follows from when the head has to go out. `end(body)` alone
  // knows the length, so it sends a `content-length`; a `write` before it does
  // not, so the head is already gone by the time the length is known and the
  // body has to be chunked.
  int32_t chunked;
  // What has been written since the first `write` of this tick. Node corks
  // the message at that write and uncorks it from the tick queue, and every
  // chunk written while it is corked, `end`'s own included, goes out as one:
  // `write("a"); end("b")` is the chunk `ab`. `corked` is whether the uncork
  // is queued, and a reference to the message goes with it.
  char *pend;
  int64_t pend_len;
  int64_t pend_cap;
  int32_t corked;
  // The request this answers, one reference, for `res.req`.
  TsMessage *req;
  // Node writes `Date` unless `sendDate` was turned off.
  int32_t no_date;
  // Informational responses written ahead of the real one, rendered as
  // they were given and sent in front of it.
  char *early;
  size_t early_len;
  // Trailers for a chunked body, written after its last chunk.
  TsHeaders *trailers;
  // What `end(callback)` and `write(chunk, callback)` were given, run in
  // order before `finish` as node runs them.
  TsListener *end_callbacks;
  // The bytes have left, which is true inside those callbacks already.
  int32_t finished;
} SrvRes;

// What `message.c` lays out and `http.c` reaches for. Everything else about a
// message is in `http.h`, which every other unit reads.
// A chunked body's trailer section, which the decoder leaves unconsumed:
// answers 1 with its length once the whole of it is here, 0 while it is
// not, and -1 where it cannot be one. `tsi_msg_take_trailers` then reads it
// into the message, empty section included.
int tsi_trailers_scan(const char *buf, size_t len, size_t *section);
int tsi_msg_take_trailers(TsMessage *m, const char *buf, size_t len);

// The terminal events, delivered by whichever unit owns the connection:
// `close` once, and the abort sequence for a request cut short.
void tsi_msg_closed(TsMessage *m);
void tsi_msg_aborted(TsMessage *m);

TsHeaders *tsi_headers_new(int32_t owned);
void tsi_headers_clear(TsHeaders *h);
void tsi_headers_borrow(TsHeaders *h, const char *n, size_t nn, const char *v,
                        size_t vn);
int32_t tsi_headers_find(TsHeaders *h, const char *name, size_t n);
int tsi_header_fold_eq(const char *p, int32_t n, const char *want, size_t wn);
int tsi_header_name_is(const HeaderRow *r, const char *want, size_t n);
TsString *tsi_header_name_of(const HeaderRow *r);
TsString *tsi_msg_str_of(const char *p, size_t n);
TsMessage *tsi_msg_new(void);
void tsi_msg_detach(TsMessage *m);

// Three of the `Headers` surface, which `ServerResponse`'s own header calls
// are over: node's `getHeader`, `hasHeader` and `removeHeader` are the same
// question asked of the same set.
void *ts_headers_get(TsHeaders *h, TsString *name);
int32_t ts_headers_has(TsHeaders *h, TsString *name);
void ts_headers_delete(TsHeaders *h, TsString *name);

#endif
