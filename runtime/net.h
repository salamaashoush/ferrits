// What the loop needs from the socket layer.
//
// A descriptor the loop waits on needs an owner, and the owner is a counted
// object: the program holds one reference for as long as its socket is in
// scope, and the poller holds one for as long as the descriptor is registered.
// So a socket dropped with a read outstanding stays alive until the read
// settles, and one whose read has settled and whose program has forgotten it
// closes at once rather than at exit.
#ifndef TS_NET_H
#define TS_NET_H

#include "rt.h"

typedef struct TsPromise TsPromise;

// The counting pair, which is also what `rc.rs` names for a `Socket` and a
// `Listener`. Two types over one object, exactly as `AbortController` and
// `AbortSignal` are: what a listener may be asked and what a socket may be
// asked differ, and nothing at run time tells them apart.
void ts_watch_dup(void *w);
void ts_watch_drop(void *w);

// The options every socket this runtime hands out is given: non-blocking, no
// SIGPIPE when the peer has gone, and no Nagle delay. The HTTP server accepts
// its own connections and wants the same three.
void tsi_socket_prepare(int fd);

// One event, delivered by `pump_once` to the watcher its tag names.
//
// `what` is the `TS_EV_*` set and `err` the errno kqueue reports alongside a
// failure, which epoll does not have and leaves zero. Both are read: a refused
// connection is writable with `EV_EOF` under kqueue and `EPOLLERR` alone under
// epoll, so the only thing both agree on is that something happened and
// `SO_ERROR` is what says what.
//
// A watcher whose descriptor has already gone, or which has nothing waiting in
// the direction the event names, is left alone. That is not defensive: an
// event batch is delivered after every tag in it has been held, so a watcher
// closed by an earlier event in the same batch is still here to be told.
void tsi_watch_event(void *tag, int32_t what, int32_t err);


// Node's three error shapes, which `dgram` and `dns` answer with too rather
// than inventing a fourth. They are not one shape, and that is node's
// inconsistency rather than this one's: `connect ECONNREFUSED 127.0.0.1:1`
// carries the code alone, `listen EADDRINUSE: address already in use
// 127.0.0.1:8080` carries libuv's words as well, and a failed read carries
// neither an address nor a port.
void tsi_reject_sock(TsPromise *p, const char *call, int err);
void tsi_reject_addr(TsPromise *p, const char *call, int err, const char *addr,
                     int32_t port);
void tsi_reject_lookup(TsPromise *p, int gai, const char *host);

#endif
