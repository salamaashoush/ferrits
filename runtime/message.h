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
  // Which connection a server's request arrived on: 0 for a message nothing
  // carried, 1 plain and 2 over TLS, which is the scheme `Request.url` is
  // made absolute with.
  int32_t scheme;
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
} TsMessage;

// Lets go of the strings `method` and `url` were read as, where the line is
// about to change.
void tsi_msg_forget_line(TsMessage *m);
// Gives back the method and target a message copied, where it owns them.
void tsi_msg_line_free(TsMessage *m);

// What `message.c` lays out and `http.c` reaches for. Everything else about a
// message is in `http.h`, which every other unit reads.
// A chunked body's trailer section, which the decoder leaves unconsumed:
// answers 1 with its length once the whole of it is here, 0 while it is
// not, and -1 where it cannot be one. `tsi_trailers_valid` then says whether
// the section is header lines, an empty one included. Nothing reads the
// fields; they are taken off the connection so the next request is not
// parsed out of them.
int tsi_trailers_scan(const char *buf, size_t len, size_t *section);
int tsi_trailers_valid(const char *buf, size_t len);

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

// `Headers.has`, which a `FormData` part asks of the rows it is building.
int32_t ts_headers_has(TsHeaders *h, TsString *name);

#endif
