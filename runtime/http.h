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

#endif
