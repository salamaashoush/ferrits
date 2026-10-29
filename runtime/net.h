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

#include <sys/socket.h>

// A write to a peer that has gone raises SIGPIPE, and the default disposition
// kills the process. Suppressing it per socket rather than by ignoring the
// signal keeps the change to the sockets this runtime opens: a program that
// also writes to a closed pipe behaves exactly as it did. Linux spells it on
// the send and the BSDs on the socket, so both are here and each is a no-op
// where the other one is the answer. WASI has no signals to suppress, and
// wasi-libc, which declares the flag, refuses it on a datagram with
// `EOPNOTSUPP`, so there it is nothing.
#if defined(MSG_NOSIGNAL) && !defined(__wasi__)
#define TS_SEND_FLAGS MSG_NOSIGNAL
#else
#define TS_SEND_FLAGS 0
#endif

typedef struct TsPromise TsPromise;
typedef struct TsWatch TsWatch;

// What one attempt at a record-layer operation answered.
enum {
  TS_TLS_DONE = 0,
  TS_TLS_WANT_READ = 1,
  TS_TLS_WANT_WRITE = 2,
  TS_TLS_FAILED = 3,
};

// How a socket carrying TLS reads and writes, as a table the socket holds
// rather than as calls by name.
//
// By pointer because a name would be a reference from `net.c`, and `tls.c`
// reaches BoringSSL's SSL layer: every program that opened a plain socket
// would link 1.2 MB of it. A socket with no TLS holds a null here and the
// branch is a load and a test.
//
// `read` and `write` each transfer up to `len` bytes and report how it went;
// `n` is the count on `TS_TLS_DONE`, where zero from a read is the peer's
// `close_notify`. `handshake` drives the negotiation to its next stopping
// point. All three name the failure in `msg` rather than through `errno`, an
// alert not being one.
typedef struct TsTlsOps {
  int (*read)(void *tls, void *buf, int64_t len, int64_t *n, const char **msg);
  int (*write)(void *tls, const void *buf, int64_t len, int64_t *n,
               const char **msg);
  int (*handshake)(void *tls, const char **msg);
  // The `close_notify` this side owes, sent if it can go without blocking.
  void (*shutdown)(void *tls);
  void (*release)(void *tls);
  // Decrypted bytes the record layer holds that no read has taken, which the
  // descriptor's readiness says nothing about.
  int (*pending)(void *tls);
} TsTlsOps;

// Puts a socket under TLS. `runtime/tls.c` is the only caller, and the watcher
// takes ownership of `tls`: `close` and the last release both free it through
// the table.
void tsi_watch_set_tls(TsWatch *w, void *tls, const TsTlsOps *ops);
void *tsi_watch_tls(const TsWatch *w);
int tsi_watch_fd(const TsWatch *w);
// A watcher over a descriptor somebody else opened and prepared, which is what
// an upgraded HTTP connection is: the server accepted it, spoke HTTP on it,
// and has finished with it. The watcher takes the descriptor and closes it.
TsWatch *tsi_watch_adopt(int fd);
// A view over a descriptor the caller keeps owning and polling, which is
// node's `req.socket` on an HTTP connection: addresses, options and
// `destroy` work, and reading or writing through it is refused by name. The
// owner says when the connection has gone, which is the view's `close`.
TsWatch *tsi_watch_view(int fd);
void tsi_watch_view_owner(TsWatch *w, void *owner, void (*destroy)(void *owner));
void tsi_watch_view_closed(TsWatch *w);
// A socket a pool keeps between requests, which reads for nothing and still
// has to hear its peer close, as a free socket in node's agent does. Parked,
// it is registered for readability without keeping the loop up, and the
// first event, a FIN or bytes nobody asked for, goes to `gone` instead of
// any operation. A parked socket has none; unparking is what reusing it is.
void tsi_watch_park(TsWatch *w, void (*gone)(void *ctx, TsWatch *w), void *ctx);
void tsi_watch_unpark(TsWatch *w);
// The handshake, as an operation the poller drives. Answers the promise it
// will settle with the socket itself.
TsPromise *tsi_watch_handshake(TsWatch *w);

// The two the TLS layer chains onto: a connect and an accept, each answering
// the plain socket the handshake then runs over.
TsPromise *ts_connect_async(TsString *host, double port);
TsPromise *ts_accept_async(TsWatch *w);
// The byte stream itself, which is where a protocol written over a socket
// reads and writes: `runtime/http2.c` drives a session with these two.
TsPromise *ts_socket_read(TsWatch *w, TsArray *into);
TsPromise *ts_socket_write(TsWatch *w, TsArray *from);
// The protocol ALPN chose, for a caller that has to check before it speaks.
TsString *ts_tls_alpn(TsWatch *w);
TsPromise *ts_tls_accept(TsWatch *listener, void *context);
TsPromise *ts_socket_close(TsWatch *w);
double ts_watch_port(TsWatch *w);

// The record layer for a descriptor whose readiness somebody else owns, which
// is what `runtime/http.c` needs: it accepts its own connections and keeps its
// own registration. Answers null where the connection could not be started.
void *tsi_tls_new(void *context, int fd, const TsTlsOps **ops);
// The client half of the same, for `runtime/pg.c`: postgres asks for TLS with
// one packet of its own before the handshake and speaks its protocol
// underneath, so it owns the descriptor and drives its own readiness.
void *tsi_tls_client(void *context, int fd, TsString *servername,
                     const TsTlsOps **ops);
// The context's counting pair, for a server that holds one for the life of
// its listener.
void ts_tlsctx_dup(void *p);
// A context of the caller's own, which is what `runtime/pg.c` needs: a
// connection string's `sslmode` is not a `tls.connect` options object and
// nothing in this project's surface hands one over.
void *ts_tlsctx_new(TsString *cert, TsString *key, TsString *ca, TsString *alpn,
                    int32_t reject_unauthorized, int32_t server);
void ts_tlsctx_drop(void *p);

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
void tsi_reject_lookup(TsPromise *p, const char *call, int gai, const char *host);

#endif
