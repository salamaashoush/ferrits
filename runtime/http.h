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
void tsi_http_listening(void *server, int fd, const char *address, int32_t port,
                        TsPromise *opened);

typedef struct TsMessage TsMessage;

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
// The method and the target on a request this file made, replaced in place.
// An HTTP/2 request learns both from pseudo-headers rather than from a start
// line, and they arrive after the object does.
void tsi_msg_set_line(TsMessage *m, const char *method, const char *url);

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
int32_t tsi_msg_streamed(const TsMessage *m);

// A `Headers` read row by row, which is what a client writing a request line
// by line needs and what `get` cannot answer: a name may repeat, and the order
// is the one the program appended in.
typedef struct TsHeaders TsHeaders;
void ts_headers_dup(void *h);
void ts_headers_drop(void *h);
int32_t tsi_headers_count(const TsHeaders *h);
void tsi_headers_at(const TsHeaders *h, int32_t i, const char **name,
                    size_t *nlen, const char **value, size_t *vlen);

#endif
