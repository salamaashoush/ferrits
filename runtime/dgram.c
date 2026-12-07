// UDP sockets: the same watcher discipline as `net.c`, over a transfer that
// has no partial anything.
//
// The lifetime is `net.c`'s and for the same reason. Two things hold a socket,
// the program while its variable is in scope and the poller while the
// descriptor is registered, so one dropped with a receive outstanding stays
// alive until that receive settles, and one whose receive has settled and
// whose program has forgotten it closes at once rather than at exit.
//
// Three things differ from a stream, and each of them removes work rather than
// adding it.
//
// **A datagram is atomic.** It arrives whole or not at all and it leaves whole
// or not at all, so there is no partial read to reassemble and no `off` to
// resume a write from. `write_try`'s loop in `net.c` has no counterpart here.
//
// **A receive has a sender.** Node builds a `Buffer` and an `rinfo` object for
// every datagram, which is two allocations per packet before the program has
// looked at either. Here the bytes go into the caller's own `Uint8Array` where
// it lies and the sender is left on the socket, so `receive` answers a length
// and allocates nothing at all. One receive may be outstanding at a time, which
// `op_claim` already enforced for streams, so "who sent the last one" is never
// ambiguous.
//
// **A destination is usually already an address.** `sendTo` parses a numeric
// host on the loop thread and calls `sendto` in the same turn: no thread
// hand-off, no `getaddrinfo`, no promise that has to come back. A name still
// goes to the pool, because resolving one blocks. That fast path is what
// `dns.c` is built on, where every destination is a resolver's address and a
// query that went through a thread would be a resolver resolving a name.
#include "dgram.h"

#include "addr.h"
#include "async.h"
#include "collections.h"
#include "emitter.h"
#include "except.h"
#include "fs.h"
#include "net.h"
#include "poll.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

#include <errno.h>
#include <fcntl.h>
#include <net/if.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <unistd.h>

void tsi_udp_events_event(void *tag, int32_t what, int32_t err);

// ---------------------------------------------------------------- the socket

enum { OP_IDLE = 0, OP_RECV, OP_SEND };

typedef struct UdpOp {
  int32_t kind;
  TsPromise *promise;
  TsArray *buf;
  // Where a send is going. Unused by a receive, which learns its address
  // rather than being told one.
  TsSockAddr to;
  socklen_t tolen;
} UdpOp;

// Which events a datagram socket has. The lists and every rule about them are
// `emitter.h`'s; this is the whole of what is a UDP socket's, which is what
// extracting that bought.
typedef struct UdpEvents {
  TsListener *on_message;
  TsListener *on_listening;
  TsListener *on_connect;
  TsListener *on_close;
  TsListener *on_error;
  int32_t closed;
} UdpEvents;

struct TsUdp {
  int32_t rc;
  int32_t kind;
  int fd;
  int32_t interest;
  int32_t family;
  int32_t local_port;
  // The sender of the last datagram that arrived, which is what a program
  // reads instead of being handed an object per packet.
  int32_t sender_port;
  int32_t remote_port;
  int32_t connected;
  int32_t unrefed;
  char local[INET6_ADDRSTRLEN];
  char sender[INET6_ADDRSTRLEN];
  char remote[INET6_ADDRSTRLEN];
  UdpOp rd;
  UdpOp wr;
  // NULL until the program registers its first listener. A side allocation
  // for the reason `net.c` has one: a `dgram/promises` socket never has any.
  UdpEvents *ev;
  // How to release the `rinfo` a `message` listener is handed. The runtime
  // builds that record and hands it over, so it needs the pair the compiler
  // emitted for the shape; a shape's id is interning order and this side can
  // never name one.
  const TsElemOps *rec_ops;
};

void ts_udp_dup(void *p) {
  TsUdp *u = p;
  if (!u || u->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (u->rc < 0) rc_fail("dup of a UDP socket whose count is already negative", u);
  if (u->kind != TS_OBJ_UDP)
    rc_fail("dup of a UDP socket with a corrupt kind, probably already freed", u);
#endif
  u->rc++;
}

static void udp_shut(TsUdp *u);
static void udp_events_free(TsUdp *u);
static void udp_events_sync(TsUdp *u);

// What a `message` listener is handed beside the datagram. Node calls it
// `rinfo`, and the fields are in **alphabetical order**, which is the layout
// the compiler gives the shape and is not the order node prints them in;
// `abi-check` compares the two.
typedef struct {
  TsString *address;
  TsString *family;
  double port;
  double size;
} TsRecRemoteInfo;

static TsString *udp_family_of(const char *text);

void ts_udp_drop(void *p) {
  TsUdp *u = p;
  if (!u || u->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (u->rc < 0) rc_fail("drop of a UDP socket whose count is already negative", u);
  if (u->kind != TS_OBJ_UDP)
    rc_fail("drop of a UDP socket with a corrupt kind, probably already freed", u);
#endif
  if (--u->rc > 0) return;
  // A registration holds a reference of its own, so a count that reached zero
  // means the poller has already let go. The descriptor still has to.
  udp_shut(u);
  udp_events_free(u);
  ts_free(u, (int64_t)sizeof(TsUdp));
}

TS_ELEM_OPS(ts_elem_udp, void, ts_udp_dup, ts_udp_drop);

static TsUdp *udp_new(int fd, int family) {
  TsUdp *u = ts_alloc((int64_t)sizeof(TsUdp));
  memset(u, 0, sizeof *u);
  u->rc = 1;
  u->kind = TS_OBJ_UDP;
  u->fd = fd;
  u->family = family;
  return u;
}

// What the poller should hold: whichever directions have an operation waiting,
// and nothing when neither does.
//
// Dropping to zero the moment an operation finishes is not an optimisation.
// The poller is level-triggered, so a descriptor left registered with nothing
// waiting on it reports ready on every pass and spins the loop at full tilt.
// Makes the registration match. Answers zero when the poller refused, in which
// case the interest is still whatever it was.
//
// This can release the poller's reference and so free `u`. Every caller holds
// one of its own: the program holds the receiver, and an event handler runs
// under the reference `deliver` took for the batch. Nothing may touch `u`
// after this returns.
static int udp_watch(TsUdp *u, int was, int want) {
  return u->unrefed ? tsi_loop_watch_weak(u->fd, was, want, u)
                    : tsi_loop_watch(u->fd, was, want, u);
}

static int udp_sync(TsUdp *u) {
  int want = 0;
  if (u->fd >= 0) {
    if (u->rd.kind) want |= TS_POLL_READ;
    if (u->wr.kind) want |= TS_POLL_WRITE;
  }
  int was = u->interest;
  if (want == was) return 1;
  static const TsPollTagOps udp_poll_ops = { ts_udp_dup, ts_udp_drop, tsi_udp_event };
  if (!was && want) tsi_loop_register_tag(TS_OBJ_UDP, &udp_poll_ops);
  if (!udp_watch(u, was, want)) return 0;
  u->interest = (int32_t)want;
  // The poller holds a reference for as long as it holds the descriptor, which
  // is what keeps a socket the program has forgotten alive until whatever it
  // was waiting for has settled.
  if (!was) ts_udp_dup(u);
  else if (!want) ts_udp_drop(u);
  return 1;
}

// Gives the descriptor up.
//
// The registration goes first, because closing a descriptor the poller still
// holds leaves epoll counting one it will never hear from again.
static void udp_shut(TsUdp *u) {
  if (u->fd < 0) return;
  int had = u->interest;
  if (had) {
    udp_watch(u, had, 0);
    u->interest = 0;
  }
  close(u->fd);
  u->fd = -1;
  // Last, because it may be the reference that frees `u`.
  if (had) ts_udp_drop(u);
}

// -------------------------------------------------------------- operations

static const char *op_name(int32_t kind) {
  return kind == OP_RECV ? "recv" : "send";
}

static void op_finish(TsUdp *u, UdpOp *op) {
  if (op->promise) ts_promise_drop(op->promise);
  if (op->buf) ts_array_drop(op->buf);
  op->promise = NULL;
  op->buf = NULL;
  op->kind = OP_IDLE;
  op->tolen = 0;
  udp_sync(u);
}

static void op_fail(TsUdp *u, UdpOp *op, int err) {
  tsi_reject_sock(op->promise, op_name(op->kind), err);
  op_finish(u, op);
}

static void op_wait(TsUdp *u, UdpOp *op) {
  if (udp_sync(u)) return;
  op_fail(u, op, errno ? errno : EIO);
}

static int op_claim(TsUdp *u, UdpOp *op, int32_t kind, TsPromise *p) {
  if (u->fd < 0) {
    tsi_promise_settle_error(p, "socket closed");
    return 0;
  }
  if (op->kind) {
    char msg[128];
    snprintf(msg, sizeof msg,
             "a socket may have one %s waiting at a time, and a %s already is",
             op_name(kind), op_name(op->kind));
    tsi_promise_settle_error(p, msg);
    return 0;
  }
  op->kind = kind;
  op->promise = p;
  ts_promise_dup(p);
  return 1;
}

static void fill_local(TsUdp *u) {
  TsSockAddr ss;
  socklen_t len = sizeof ss;
  memset(&ss, 0, sizeof ss);
  if (getsockname(u->fd, &ss.sa, &len) == 0) {
    tsi_addr_text(&ss, u->local, sizeof u->local, &u->local_port);
  }
}

// ----------------------------------------------------------------- receive

static void recv_try(TsUdp *u) {
  UdpOp *op = &u->rd;
  TsArray *b = op->buf;
  TsSockAddr from;
  socklen_t len = sizeof from;
  ssize_t n;
  do {
    len = sizeof from;
    memset(&from, 0, sizeof from);
    n = recvfrom(u->fd, b->data, (size_t)b->len, 0, &from.sa,
                 &len);
  } while (n < 0 && errno == EINTR);
  if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
    op_wait(u, op);
    return;
  }
  if (n < 0) {
    op_fail(u, op, errno);
    return;
  }
  // A datagram longer than the buffer is truncated and the excess is gone,
  // which is what node does and what the socket API leaves no choice about
  // without asking for the length twice. The answer is what fitted.
  tsi_addr_text(&from, u->sender, sizeof u->sender, &u->sender_port);
  tsi_promise_settle_num(op->promise, (double)n);
  op_finish(u, op);
}

TsPromise *ts_udp_receive(TsUdp *u, TsArray *into) {
  TsPromise *p = tsi_promise_for_num();
  if (!op_claim(u, &u->rd, OP_RECV, p)) return p;
  // A zero-length buffer cannot tell an empty datagram from no datagram, and
  // an empty datagram is a thing UDP has. So this is refused rather than
  // answered wrongly.
  if (into->len <= 0) {
    tsi_promise_settle_error(u->rd.promise,
                             "a receive needs somewhere to put the datagram");
    op_finish(u, &u->rd);
    return p;
  }
  ts_array_dup(into);
  u->rd.buf = into;
  recv_try(u);
  return p;
}

// -------------------------------------------------------------------- send

static void send_try(TsUdp *u) {
  UdpOp *op = &u->wr;
  TsArray *b = op->buf;
  ssize_t n;
  do {
    n = sendto(u->fd, b->data, (size_t)b->len, TS_SEND_FLAGS,
               op->tolen ? &op->to.sa : NULL, op->tolen);
  } while (n < 0 && errno == EINTR);
  if (n < 0 && (errno == EAGAIN || errno == EWOULDBLOCK)) {
    op_wait(u, op);
    return;
  }
  if (n < 0) {
    op_fail(u, op, errno);
    return;
  }
  // A datagram goes whole or not at all, so there is no remainder to resume
  // and `n` is the length that was asked for.
  tsi_promise_settle_num(op->promise, (double)n);
  op_finish(u, op);
}

// The work a name costs, for the one case where the destination is not already
// an address. Everything the pool thread touches is plain memory: the bump
// allocator is a single global with no lock, so a counted value built off the
// loop thread is a race `--rc-check` cannot see.
typedef struct {
  TsWork w;
  TsUdp *u;
  char *host;
  int32_t port;
  TsSockAddr addr;
  socklen_t addrlen;
  int gai;
} SendWork;

static void send_lookup_run(TsWork *ww) {
  SendWork *s = tsi_work_record(SendWork, ww);
  struct addrinfo hints;
  memset(&hints, 0, sizeof hints);
  hints.ai_family = s->u->family;
  hints.ai_socktype = SOCK_DGRAM;
  hints.ai_protocol = IPPROTO_UDP;
  char port[16];
  snprintf(port, sizeof port, "%d", s->port);
  struct addrinfo *res = NULL;
  s->gai = getaddrinfo(s->host, port, &hints, &res);
  if (s->gai == 0) {
    if (res) {
      memcpy(&s->addr, res->ai_addr, res->ai_addrlen);
      s->addrlen = res->ai_addrlen;
    } else {
      s->gai = EAI_NONAME;
    }
  }
  if (res) freeaddrinfo(res);
}

static void send_lookup_done(TsWork *ww) {
  SendWork *s = tsi_work_record(SendWork, ww);
  TsUdp *u = s->u;
  UdpOp *op = &u->wr;
  if (s->gai) {
    tsi_reject_lookup(op->promise, "getaddrinfo", s->gai, s->host);
    op_finish(u, op);
  } else {
    op->to = s->addr;
    op->tolen = s->addrlen;
    send_try(u);
  }
  // The work held the socket so that a program dropping it mid-lookup could
  // not leave the completion writing into freed memory.
  ts_udp_drop(u);
  free(s->host);
  free(s);
}

TsPromise *ts_udp_send(TsUdp *u, TsArray *from, double port, TsString *host) {
  TsPromise *p = tsi_promise_for_num();
  if (!op_claim(u, &u->wr, OP_SEND, p)) return p;
  if (!(port >= 0 && port <= 65535)) {
    tsi_promise_settle_error(u->wr.promise, "a port must be between 0 and 65535");
    op_finish(u, &u->wr);
    return p;
  }
  ts_array_dup(from);
  u->wr.buf = from;

  // The fast path, and the reason this member exists in the shape it does: a
  // destination that is already an address is parsed here and sent in this
  // turn. Node goes through its resolution machinery either way.
  if (tsi_addr_parse(host, (int32_t)port, &u->wr.to, &u->wr.tolen)) {
    send_try(u);
    return p;
  }

  SendWork *s = calloc(1, sizeof *s);
  const char *h = host ? tsi_cstr(host) : "";
  if (!s || !(s->host = strdup(h ? h : ""))) {
    free(s);
    tsi_promise_settle_error(u->wr.promise, "out of memory resolving a name");
    op_finish(u, &u->wr);
    return p;
  }
  s->u = u;
  s->port = (int32_t)port;
  s->w.run = send_lookup_run;
  s->w.done = send_lookup_done;
  ts_udp_dup(u);
  if (!tsi_loop_submit(&s->w)) {
    ts_udp_drop(u);
    free(s->host);
    free(s);
    tsi_promise_settle_error(u->wr.promise, "could not start a name lookup");
    op_finish(u, &u->wr);
  }
  return p;
}

// ----------------------------------------------------------------- closing

TsPromise *ts_udp_close(TsUdp *u) {
  TsPromise *p = tsi_promise_for_void();
  // Whatever was waiting has to settle. A promise nothing can ever settle is a
  // loop with no work and an unfinished await, which exits 13 without a word.
  if (u->rd.kind) op_fail(u, &u->rd, ECANCELED);
  if (u->wr.kind) op_fail(u, &u->wr, ECANCELED);
  udp_shut(u);
  tsi_promise_settle_void(p);
  return p;
}

// ------------------------------------------------------------- the readings

double ts_udp_fd(TsUdp *u) { return (double)u->fd; }
double ts_udp_port(TsUdp *u) { return (double)u->local_port; }
double ts_udp_sender_port(TsUdp *u) { return (double)u->sender_port; }
TsString *ts_udp_address(TsUdp *u) { return ts_str_new_lit(u->local); }
TsString *ts_udp_sender_address(TsUdp *u) { return ts_str_new_lit(u->sender); }

// ------------------------------------------------------------------ options

// Each of these is a `setsockopt` that either takes or does not, and none of
// them can be waited for, so they answer nothing and throw nothing: a kernel
// that refuses one leaves the socket as it was.
void ts_udp_set_broadcast(TsUdp *u, int32_t on) {
#ifdef SO_BROADCAST
  int v = on ? 1 : 0;
  if (u->fd >= 0) setsockopt(u->fd, SOL_SOCKET, SO_BROADCAST, &v, sizeof v);
#else
  // wasi-libc has no such option, and `wasi:sockets` no such flag.
  (void)u;
  (void)on;
#endif
}

void ts_udp_set_ttl(TsUdp *u, double ttl) {
  int v = (int)ttl;
  if (u->fd < 0) return;
  if (u->family == AF_INET6) {
    setsockopt(u->fd, IPPROTO_IPV6, IPV6_UNICAST_HOPS, &v, sizeof v);
  } else {
    setsockopt(u->fd, IPPROTO_IP, IP_TTL, &v, sizeof v);
  }
}

void ts_udp_set_multicast_ttl(TsUdp *u, double ttl) {
  if (u->fd < 0) return;
  if (u->family == AF_INET6) {
    int v = (int)ttl;
    setsockopt(u->fd, IPPROTO_IPV6, IPV6_MULTICAST_HOPS, &v, sizeof v);
  } else {
    // The v4 option is a byte on every platform that has it, and passing an
    // `int` to it fails with EINVAL on the BSDs while quietly working on
    // Linux, which is exactly the kind of difference `just linux` is for.
    unsigned char v = (unsigned char)(int)ttl;
    setsockopt(u->fd, IPPROTO_IP, IP_MULTICAST_TTL, &v, sizeof v);
  }
}

void ts_udp_set_multicast_loopback(TsUdp *u, int32_t on) {
  if (u->fd < 0) return;
  if (u->family == AF_INET6) {
    int v = on ? 1 : 0;
    setsockopt(u->fd, IPPROTO_IPV6, IPV6_MULTICAST_LOOP, &v, sizeof v);
  } else {
    unsigned char v = on ? 1 : 0;
    setsockopt(u->fd, IPPROTO_IP, IP_MULTICAST_LOOP, &v, sizeof v);
  }
}

// Joining a group is the one option that takes an address rather than a
// number, and the two families spell it differently enough that there is no
// shared shape to factor out. An interface of `""` means the default one,
// which is what node's optional second argument leaves it as.
static int32_t membership(TsUdp *u, TsString *group, TsString *iface,
                          int join) {
  if (u->fd < 0) return 0;
  TsSockAddr g, i;
  socklen_t glen = 0, ilen = 0;
  if (!tsi_addr_parse(group, 0, &g, &glen)) return 0;
  int have_iface = iface && iface->len > 0
                   && tsi_addr_parse(iface, 0, &i, &ilen);

  if (g.sa.sa_family == AF_INET6) {
    struct ipv6_mreq m;
    memset(&m, 0, sizeof m);
    m.ipv6mr_multiaddr = g.in6.sin6_addr;
    // The v6 form names an interface by index, and there is no address to
    // index conversion that does not itself enumerate the interfaces, so this
    // takes the default and a program that needs another says so through a
    // member that takes an index when there is one.
    m.ipv6mr_interface = 0;
    int opt = join ? IPV6_JOIN_GROUP : IPV6_LEAVE_GROUP;
    return setsockopt(u->fd, IPPROTO_IPV6, opt, &m, sizeof m) == 0;
  }

  struct ip_mreq m;
  memset(&m, 0, sizeof m);
  m.imr_multiaddr = g.in.sin_addr;
  if (have_iface && i.sa.sa_family == AF_INET) {
    m.imr_interface = i.in.sin_addr;
  } else {
    m.imr_interface.s_addr = htonl(INADDR_ANY);
  }
  int opt = join ? IP_ADD_MEMBERSHIP : IP_DROP_MEMBERSHIP;
  return setsockopt(u->fd, IPPROTO_IP, opt, &m, sizeof m) == 0;
}

int32_t ts_udp_add_membership(TsUdp *u, TsString *group, TsString *iface) {
  return membership(u, group, iface, 1);
}

int32_t ts_udp_drop_membership(TsUdp *u, TsString *group, TsString *iface) {
  return membership(u, group, iface, 0);
}

// ------------------------------------------------------------------ events

void tsi_udp_event(void *tag, int32_t what, int32_t err) {
  TsUdp *u = tag;
  if (u->fd < 0) return;
  // A socket a program drives with listeners is read whenever a datagram
  // arrives; one it drives with promises is read when it asks. The two never
  // share a socket, so this is the whole of the routing.
  if (u->ev) {
    tsi_udp_events_event(tag, what, err);
    return;
  }
  if ((what & TS_EV_ERROR) && err) {
    if (u->rd.kind) op_fail(u, &u->rd, err);
    if (u->fd >= 0 && u->wr.kind) op_fail(u, &u->wr, err);
    return;
  }
  if ((what & TS_EV_WRITE) && u->wr.kind) send_try(u);
  // The socket can be freed by the line above, which is why this asks again
  // rather than testing once at the top: everything here may release the
  // poller's reference in the middle of handling an event.
  if (u->fd >= 0 && (what & (TS_EV_READ | TS_EV_EOF)) && u->rd.kind) {
    recv_try(u);
  }
}

// ------------------------------------------------------------------ binding
//
// The one part that can block is resolving the host, so it goes to the pool
// the way `net.c`'s does. A numeric host, which is what a program that binds
// an interface writes, skips it.

typedef struct {
  TsWork w;
  TsPromise *promise;
  char *host;
  int32_t port;
  int32_t reuse;
  TsSockAddr addr;
  socklen_t addrlen;
  int gai;
} BindWork;

static void bind_free(BindWork *b) {
  free(b->host);
  free(b);
}

static void bind_lookup_run(TsWork *ww) {
  BindWork *b = tsi_work_record(BindWork, ww);
  struct addrinfo hints;
  memset(&hints, 0, sizeof hints);
  hints.ai_family = AF_UNSPEC;
  hints.ai_socktype = SOCK_DGRAM;
  hints.ai_protocol = IPPROTO_UDP;
  hints.ai_flags = AI_PASSIVE;
  char port[16];
  snprintf(port, sizeof port, "%d", b->port);
  struct addrinfo *res = NULL;
  const char *host = b->host[0] ? b->host : NULL;
  b->gai = getaddrinfo(host, port, &hints, &res);
  if (b->gai == 0) {
    if (res) {
      memcpy(&b->addr, res->ai_addr, res->ai_addrlen);
      b->addrlen = res->ai_addrlen;
    } else {
      b->gai = EAI_NONAME;
    }
  }
  if (res) freeaddrinfo(res);
}

// The socket, given an address to put it on. Answers NULL having rejected the
// promise, so the caller has only the success case left to write.
static TsUdp *udp_open(const TsSockAddr *ss, socklen_t len,
                       int32_t reuse, const char *host, int32_t port,
                       TsPromise *p) {
  int fd = socket(ss->sa.sa_family, SOCK_DGRAM, 0);
  if (fd < 0) {
    tsi_reject_addr(p, "socket", errno, host, port);
    return NULL;
  }
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
#ifdef SO_NOSIGPIPE
  setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &(int){1}, sizeof(int));
#endif
  if (reuse) {
    int one = 1;
    // What a multicast group of listeners on one host needs, and the reason it
    // is asked for rather than always on: two processes silently sharing a
    // unicast port is a bug that presents as lost packets.
    setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
#ifdef SO_REUSEPORT
    setsockopt(fd, SOL_SOCKET, SO_REUSEPORT, &one, sizeof one);
#endif
  }
  if (bind(fd, (const struct sockaddr *)ss, len) != 0) {
    int e = errno;
    close(fd);
    tsi_reject_addr(p, "bind", e, host, port);
    return NULL;
  }
  TsUdp *u = udp_new(fd, ss->sa.sa_family);
  // Port zero asks the kernel for one, so what a program reads has to be what
  // it was given rather than what it wrote.
  fill_local(u);
  return u;
}

static void bind_done(TsWork *ww) {
  BindWork *b = tsi_work_record(BindWork, ww);
  TsPromise *p = b->promise;
  if (b->gai) {
    tsi_reject_lookup(p, "getaddrinfo", b->gai, b->host);
  } else {
    TsUdp *u = udp_open(&b->addr, b->addrlen, b->reuse, b->host, b->port, p);
    if (u) tsi_promise_settle_ptr(p, u);
  }
  ts_promise_drop(p);
  bind_free(b);
}

TsPromise *ts_udp_bind(TsString *host, double port, int32_t reuse) {
  TsPromise *p = tsi_promise_for(&ts_elem_udp);
  if (!(port >= 0 && port <= 65535)) {
    tsi_promise_settle_error(p, "a port must be between 0 and 65535");
    return p;
  }
  const char *h = host ? tsi_cstr(host) : "";
  if (!h) h = "";

  // A numeric host needs no resolver, and binding one is the common case: a
  // program writes `0.0.0.0` or `127.0.0.1` or the address of the interface it
  // means. This settles in the calling turn.
  TsSockAddr ss;
  socklen_t len = 0;
  if (host && tsi_addr_parse(host, (int32_t)port, &ss, &len)) {
    TsUdp *u = udp_open(&ss, len, reuse, h, (int32_t)port, p);
    if (u) tsi_promise_settle_ptr(p, u);
    return p;
  }

  BindWork *b = calloc(1, sizeof *b);
  if (!b || !(b->host = strdup(h))) {
    free(b);
    tsi_promise_settle_error(p, "out of memory binding a socket");
    return p;
  }
  b->promise = p;
  ts_promise_dup(p);
  b->port = (int32_t)port;
  b->reuse = reuse;
  b->w.run = bind_lookup_run;
  b->w.done = bind_done;
  if (!tsi_loop_submit(&b->w)) {
    tsi_promise_settle_error(p, "could not start a name lookup");
    ts_promise_drop(p);
    bind_free(b);
  }
  return p;
}

// ------------------------------------------------------------ the listeners
//
// `node:dgram`'s own surface, which is an adapter over everything above rather
// than a second socket layer. Every rule about the lists is `emitter.h`'s, so
// what is here is which events a datagram socket has and when each fires.
//
// The cycle a self-capturing listener makes is handled the way `net.c` handles
// it and for the same reason: the listeners go when the socket reaches its
// terminal state rather than when its count falls, so the closures let go of
// it then.

static void udp_events_free(TsUdp *u) {
  if (!u->ev) return;
  UdpEvents *e = u->ev;
  u->ev = NULL;
  tsi_listeners_free(&e->on_message);
  tsi_listeners_free(&e->on_listening);
  tsi_listeners_free(&e->on_connect);
  tsi_listeners_free(&e->on_close);
  tsi_listeners_free(&e->on_error);
  free(e);
}

static UdpEvents *udp_events_of(TsUdp *u) {
  if (!u->ev) {
    u->ev = calloc(1, sizeof(UdpEvents));
    if (!u->ev) trap("out of memory registering a listener");
  }
  return u->ev;
}

// Registered while anything is listening for a message, and not otherwise: the
// poller is level-triggered and a descriptor nobody is reading spins the loop.
static void udp_events_sync(TsUdp *u) {
  if (!u->ev || u->fd < 0) return;
  int want = tsi_listening(u->ev->on_message) ? TS_POLL_READ : 0;
  if (want == u->interest) return;
  static const TsPollTagOps udp_ev_poll_ops = { ts_udp_dup, ts_udp_drop, tsi_udp_event };
  if (!u->interest && want) tsi_loop_register_tag(TS_OBJ_UDP, &udp_ev_poll_ops);
  if (!udp_watch(u, u->interest, want)) return;
  int was = u->interest;
  u->interest = (int32_t)want;
  if (!was) ts_udp_dup(u);
  else if (!want) ts_udp_drop(u);
}

static void udp_finish(TsUdp *u) {
  if (!u->ev || u->ev->closed) return;
  u->ev->closed = 1;
  TsListener *cb = u->ev->on_close;
  u->ev->on_close = NULL;
  udp_shut(u);
  tsi_emit0(&cb);
  tsi_listeners_free(&cb);
  udp_events_free(u);
}

// A datagram arrived. Node hands the listener a `Buffer` and an `rinfo` object
// per packet; a `Buffer` is a `Uint8Array` subclass and is not built, so this
// hands over the `Uint8Array`. The sender is read off the socket, which is
// what `dgram/promises` does and what saves the second allocation.
static void udp_events_read(TsUdp *u) {
  static char *buf;
  static const size_t cap = 64 * 1024;
  if (!buf) {
    buf = malloc(cap);
    if (!buf) trap("out of memory reading a socket");
  }
  for (;;) {
    TsSockAddr from;
    socklen_t len = sizeof from;
    ssize_t n;
    do {
      len = sizeof from;
      memset(&from, 0, sizeof from);
      n = recvfrom(u->fd, buf, cap, 0, &from.sa, &len);
    } while (n < 0 && errno == EINTR);
    if (n < 0) {
      if (errno == EAGAIN || errno == EWOULDBLOCK) return;
      if (u->ev && tsi_listening(u->ev->on_error)) {
        tsi_emit_error(&u->ev->on_error, tsi_error_new("recv failed"));
      }
      udp_finish(u);
      return;
    }
    tsi_addr_text(&from, u->sender, sizeof u->sender, &u->sender_port);
    TsArray *msg = ts_array_new(1, n, NULL);
    if (n) memcpy(msg->data, buf, (size_t)n);
    // Node builds both of these per datagram and so does this: a listener owns
    // what it was handed and may keep it, which is what the shape requires.
    // `dgram/promises` is the surface that costs neither.
    TsRecRemoteInfo *info = ts_alloc((int64_t)sizeof(TsRecRemoteInfo));
    info->address = ts_str_new_lit(u->sender);
    info->family = udp_family_of(u->sender);
    info->port = (double)u->sender_port;
    info->size = (double)n;
    void *args[2] = { msg, info };
    tsi_emit(&u->ev->on_message, args, 2);
    ts_array_drop(msg);
    if (u->rec_ops) u->rec_ops->drop(info);
    if (u->fd < 0 || !u->ev) return;
  }
}

void tsi_udp_events_event(void *tag, int32_t what, int32_t err) {
  TsUdp *u = tag;
  if (u->fd < 0 || !u->ev) return;
  if ((what & TS_EV_ERROR) && err) {
    if (tsi_listening(u->ev->on_error)) {
      tsi_emit_error(&u->ev->on_error, tsi_error_new("socket error"));
    }
    udp_finish(u);
    return;
  }
  if (what & (TS_EV_READ | TS_EV_EOF)) udp_events_read(u);
  if (u->fd >= 0) udp_events_sync(u);
}

#define TS_UDP_ON(fn, slot)                                        \
  void fn(TsUdp *u, void *cb, double mode, const TsElemOps *ops) {                       \
    if (u->rd.kind || u->wr.kind) {                                \
      tsi_throw_message(                                           \
          "a socket with an operation outstanding cannot also "    \
          "have listeners: it is one shape or the other");         \
    }                                                              \
    u->rec_ops = ops ? ops : u->rec_ops;                           \
    tsi_listen(&udp_events_of(u)->slot, cb, (int32_t)mode);        \
    udp_events_sync(u);                                            \
  }

TS_UDP_ON(ts_udp_on_message, on_message)
TS_UDP_ON(ts_udp_on_listening, on_listening)
TS_UDP_ON(ts_udp_on_connect, on_connect)
TS_UDP_ON(ts_udp_on_close, on_close)
TS_UDP_ON(ts_udp_on_error, on_error)

// ------------------------------------------- createSocket, bind, send, address

typedef struct {
  TsString *address;
  TsString *family;
  double port;
} TsRecAddressInfo;

static TsString *udp_family_of(const char *text) {
  return ts_str_new_lit(strchr(text, ':') ? "IPv6" : "IPv4");
}

// `dgram.createSocket("udp4" | "udp6")`. The socket exists before it is bound,
// which is node's shape: `bind` is a separate call and reports through the
// `listening` event.
TsUdp *ts_dgram_create(TsString *type) {
  const char *t = type ? tsi_cstr(type) : "udp4";
  int family = AF_INET;
  if (t && strcmp(t, "udp6") == 0) family = AF_INET6;
  else if (t && strcmp(t, "udp4") != 0) {
    tsi_throw_message("a dgram socket is `udp4` or `udp6`");
  }
  int fd = socket(family, SOCK_DGRAM, 0);
  if (fd < 0) tsi_throw_message("could not open a datagram socket");
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
#ifdef SO_NOSIGPIPE
  int one = 1;
  setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
#endif
  return udp_new(fd, family);
}

// `socket.bind([port][, address])`, which binds the descriptor the socket
// already has rather than opening one, and reports through `listening`.
//
// Node's default address is every interface, not loopback: `bind()` with no
// argument answers the network. That is node's choice and this is node's
// surface, so it is node's default; `dgram/promises` is where the safer one
// lives, because that name is ours to decide.
TsPromise *ts_udp_bind_to(TsUdp *u, TsString *host, double port, int32_t reuse) {
  TsPromise *p = tsi_promise_for_void();
  if (u->fd < 0) {
    tsi_promise_settle_error(p, "socket closed");
    return p;
  }
  if (!(port >= 0 && port <= 65535)) {
    tsi_promise_settle_error(p, "a port must be between 0 and 65535");
    return p;
  }
  if (reuse) {
    int one = 1;
    setsockopt(u->fd, SOL_SOCKET, SO_REUSEADDR, &one, sizeof one);
#ifdef SO_REUSEPORT
    setsockopt(u->fd, SOL_SOCKET, SO_REUSEPORT, &one, sizeof one);
#endif
  }
  TsSockAddr ss;
  socklen_t len = 0;
  memset(&ss, 0, sizeof ss);
  const char *h = host ? tsi_cstr(host) : "";
  if (h && h[0] && tsi_addr_parse(host, (int32_t)port, &ss, &len)) {
    // Already an address, so nothing to resolve.
  } else if (u->family == AF_INET6) {
    struct sockaddr_in6 *a = &ss.in6;
    a->sin6_family = AF_INET6;
    a->sin6_addr = in6addr_any;
    a->sin6_port = htons((uint16_t)port);
    len = sizeof *a;
  } else {
    struct sockaddr_in *a = &ss.in;
    a->sin_family = AF_INET;
    a->sin_addr.s_addr = htonl(INADDR_ANY);
    a->sin_port = htons((uint16_t)port);
    len = sizeof *a;
  }
  if (bind(u->fd, &ss.sa, len) != 0) {
    tsi_reject_addr(p, "bind", errno, h ? h : "", (int32_t)port);
    if (u->ev && tsi_listening(u->ev->on_error)) {
      tsi_emit_error(&u->ev->on_error, tsi_error_new("bind failed"));
    }
    return p;
  }
  fill_local(u);
  udp_events_sync(u);
  tsi_promise_settle_void(p);
  if (u->ev && tsi_listening(u->ev->on_listening)) {
    tsi_emit0(&u->ev->on_listening);
  }
  return p;
}

// `socket.send(msg[, port[, address]])`. On a connected socket, `port` and
// `address` may be omitted and `send()` delivers to the connected peer.
int32_t ts_udp_send_to(TsUdp *u, TsArray *msg, double port, TsString *host) {
  if (u->fd < 0) return 0;
  const int omit_dest = (!host || host->len == 0) && port == 0;
  ssize_t n;
  if (omit_dest && u->connected) {
    do {
      n = send(u->fd, msg->data, (size_t)msg->len, TS_SEND_FLAGS);
    } while (n < 0 && errno == EINTR);
  } else {
    TsSockAddr to;
    socklen_t len = 0;
    if (!tsi_addr_parse(host, (int32_t)port, &to, &len)) {
      if (u->ev && tsi_listening(u->ev->on_error)) {
        tsi_emit_error(&u->ev->on_error, tsi_error_new("send needs a numeric address"));
      }
      return 0;
    }
    do {
      n = sendto(u->fd, msg->data, (size_t)msg->len, TS_SEND_FLAGS,
                 &to.sa, len);
    } while (n < 0 && errno == EINTR);
  }
  if (n < 0) {
    if (u->ev && tsi_listening(u->ev->on_error)) {
      tsi_emit_error(&u->ev->on_error, tsi_error_new("send failed"));
    }
    return 0;
  }
  return 1;
}

void *ts_udp_address_info(TsUdp *u, const TsElemOps *ops) {
  (void)ops;
  TsRecAddressInfo *r = ts_alloc((int64_t)sizeof(TsRecAddressInfo));
  r->address = ts_str_new_lit(u->local);
  r->family = udp_family_of(u->local);
  r->port = (double)u->local_port;
  return r;
}

static int udp_connect_impl(TsUdp *u, double port, TsString *host, char *err_out, size_t err_cap) {
  if (u->fd < 0) {
    snprintf(err_out, err_cap, "socket closed");
    return 0;
  }
  if (u->connected) {
    snprintf(err_out, err_cap, "Socket is already connected");
    return 0;
  }
  if (!(port > 0 && port <= 65535)) {
    snprintf(err_out, err_cap, "Port should be > 0 and < 65536");
    return 0;
  }
  TsSockAddr ss;
  socklen_t len = 0;
  memset(&ss, 0, sizeof ss);
  const char *h = (host && host->len > 0) ? tsi_cstr(host)
                                          : (u->family == AF_INET6 ? "::1" : "127.0.0.1");
  TsString *eff = (host && host->len > 0) ? host : ts_str_new_lit(h);
  int parsed = tsi_addr_parse(eff, (int32_t)port, &ss, &len);
  if (eff != host) ts_str_drop(eff);
  if (!parsed) {
    struct addrinfo hints, *res = NULL;
    memset(&hints, 0, sizeof hints);
    hints.ai_family = u->family;
    hints.ai_socktype = SOCK_DGRAM;
    hints.ai_protocol = IPPROTO_UDP;
    char pbuf[16];
    snprintf(pbuf, sizeof pbuf, "%d", (int)port);
    if (getaddrinfo(h, pbuf, &hints, &res) != 0 || !res) {
      if (res) freeaddrinfo(res);
      snprintf(err_out, err_cap, "connect failed to resolve host");
      return 0;
    }
    memcpy(&ss, res->ai_addr, res->ai_addrlen);
    len = res->ai_addrlen;
    freeaddrinfo(res);
  }
  if (connect(u->fd, &ss.sa, len) != 0) {
    snprintf(err_out, err_cap, "connect failed: %s", strerror(errno));
    return 0;
  }
  u->connected = 1;
  tsi_addr_text(&ss, u->remote, sizeof u->remote, &u->remote_port);
  fill_local(u);
  udp_events_sync(u);
  if (u->ev && tsi_listening(u->ev->on_connect)) {
    tsi_emit0(&u->ev->on_connect);
  }
  return 1;
}

TsPromise *ts_udp_connect(TsUdp *u, double port, TsString *host) {
  TsPromise *p = tsi_promise_for_void();
  char err[128];
  if (!udp_connect_impl(u, port, host, err, sizeof err)) {
    tsi_promise_settle_error(p, err);
    return p;
  }
  tsi_promise_settle_void(p);
  return p;
}

void ts_udp_connect_sync(TsUdp *u, double port, TsString *host) {
  char err[128];
  if (!udp_connect_impl(u, port, host, err, sizeof err)) {
    tsi_throw_message(err);
  }
}

void ts_udp_bind_sync(TsUdp *u, TsString *host, double port) {
  if (u->fd < 0) tsi_throw_message("socket closed");
  if (!(port >= 0 && port <= 65535)) tsi_throw_message("a port must be between 0 and 65535");
  TsSockAddr ss;
  socklen_t len = 0;
  memset(&ss, 0, sizeof ss);
  const char *h = host ? tsi_cstr(host) : "";
  if (h && h[0] && tsi_addr_parse(host, (int32_t)port, &ss, &len)) {
    // Parsed directly.
  } else if (u->family == AF_INET6) {
    struct sockaddr_in6 *a = &ss.in6;
    a->sin6_family = AF_INET6;
    a->sin6_addr = in6addr_any;
    a->sin6_port = htons((uint16_t)port);
    len = sizeof *a;
  } else {
    struct sockaddr_in *a = &ss.in;
    a->sin_family = AF_INET;
    a->sin_addr.s_addr = htonl(INADDR_ANY);
    a->sin_port = htons((uint16_t)port);
    len = sizeof *a;
  }
  if (bind(u->fd, &ss.sa, len) != 0) {
    tsi_throw_message("bind failed");
  }
  fill_local(u);
  udp_events_sync(u);
  if (u->ev && tsi_listening(u->ev->on_listening)) {
    tsi_emit0(&u->ev->on_listening);
  }
}

void ts_udp_disconnect(TsUdp *u) {
  if (u->fd < 0 || !u->connected) {
    tsi_throw_message("Not connected");
  }
  struct sockaddr sa;
  memset(&sa, 0, sizeof sa);
  sa.sa_family = AF_UNSPEC;
  (void)connect(u->fd, &sa, sizeof sa);
  u->connected = 0;
  u->remote[0] = '\0';
  u->remote_port = 0;
}

void *ts_udp_remote_address_info(TsUdp *u, const TsElemOps *ops) {
  (void)ops;
  if (u->fd < 0 || !u->connected) {
    tsi_throw_message("Not connected");
  }
  TsRecAddressInfo *r = ts_alloc((int64_t)sizeof(TsRecAddressInfo));
  r->address = ts_str_new_lit(u->remote);
  r->family = udp_family_of(u->remote);
  r->port = (double)u->remote_port;
  return r;
}

double ts_udp_get_recv_buf(TsUdp *u) {
  if (u->fd < 0) tsi_throw_message("socket closed");
  int val = 0;
  socklen_t len = sizeof val;
  if (getsockopt(u->fd, SOL_SOCKET, SO_RCVBUF, &val, &len) != 0) {
    tsi_throw_message("getsockopt SO_RCVBUF failed");
  }
  return (double)val;
}

void ts_udp_set_recv_buf(TsUdp *u, double size) {
  if (u->fd < 0) tsi_throw_message("socket closed");
  if (!(size >= 1 && size <= 2147483647.0)) {
    tsi_throw_named("RangeError", "Invalid buffer size");
  }
  int val = (int)size;
  if (setsockopt(u->fd, SOL_SOCKET, SO_RCVBUF, &val, sizeof val) != 0) {
    tsi_throw_message("setsockopt SO_RCVBUF failed");
  }
}

double ts_udp_get_send_buf(TsUdp *u) {
  if (u->fd < 0) tsi_throw_message("socket closed");
  int val = 0;
  socklen_t len = sizeof val;
  if (getsockopt(u->fd, SOL_SOCKET, SO_SNDBUF, &val, &len) != 0) {
    tsi_throw_message("getsockopt SO_SNDBUF failed");
  }
  return (double)val;
}

void ts_udp_set_send_buf(TsUdp *u, double size) {
  if (u->fd < 0) tsi_throw_message("socket closed");
  if (!(size >= 1 && size <= 2147483647.0)) {
    tsi_throw_named("RangeError", "Invalid buffer size");
  }
  int val = (int)size;
  if (setsockopt(u->fd, SOL_SOCKET, SO_SNDBUF, &val, sizeof val) != 0) {
    tsi_throw_message("setsockopt SO_SNDBUF failed");
  }
}

double ts_udp_get_send_queue_size(TsUdp *u) {
  if (u->wr.kind == OP_SEND && u->wr.buf) return (double)u->wr.buf->len;
  return 0.0;
}

double ts_udp_get_send_queue_count(TsUdp *u) {
  return u->wr.kind == OP_SEND ? 1.0 : 0.0;
}

void *ts_udp_ref(TsUdp *u) {
  if (u->unrefed) {
    if (u->fd >= 0 && u->interest) {
      tsi_loop_watch_weak(u->fd, u->interest, 0, u);
      tsi_loop_watch(u->fd, 0, u->interest, u);
    }
    u->unrefed = 0;
  }
  ts_udp_dup(u);
  return u;
}

void *ts_udp_unref(TsUdp *u) {
  if (!u->unrefed) {
    if (u->fd >= 0 && u->interest) {
      tsi_loop_watch(u->fd, u->interest, 0, u);
      tsi_loop_watch_weak(u->fd, 0, u->interest, u);
    }
    u->unrefed = 1;
  }
  ts_udp_dup(u);
  return u;
}

void ts_udp_set_multicast_interface(TsUdp *u, TsString *iface) {
  if (u->fd < 0) tsi_throw_message("socket closed");
  const char *s = iface ? tsi_cstr(iface) : "";
  if (u->family == AF_INET6) {
    unsigned int idx = 0;
    if (s && s[0]) {
      const char *pct = strchr(s, '%');
      idx = if_nametoindex(pct ? pct + 1 : s);
    }
    if (setsockopt(u->fd, IPPROTO_IPV6, IPV6_MULTICAST_IF, &idx, sizeof idx) != 0) {
      tsi_throw_message("setsockopt IPV6_MULTICAST_IF failed");
    }
    return;
  }
  struct in_addr addr;
  memset(&addr, 0, sizeof addr);
  if (s && s[0]) {
    TsSockAddr parsed;
    socklen_t plen = 0;
    if (!tsi_addr_parse(iface, 0, &parsed, &plen) || parsed.sa.sa_family != AF_INET) {
      tsi_throw_message("Invalid IPv4 multicast interface");
    }
    addr = parsed.in.sin_addr;
  } else {
    addr.s_addr = htonl(INADDR_ANY);
  }
  if (setsockopt(u->fd, IPPROTO_IP, IP_MULTICAST_IF, &addr, sizeof addr) != 0) {
    tsi_throw_message("setsockopt IP_MULTICAST_IF failed");
  }
}

static void udp_ssm(TsUdp *u, TsString *source, TsString *group, TsString *iface, int join) {
  if (u->fd < 0) tsi_throw_message("socket closed");
  TsSockAddr src, grp, ifa;
  socklen_t slen = 0, glen = 0, ilen = 0;
  if (!tsi_addr_parse(source, 0, &src, &slen) || !tsi_addr_parse(group, 0, &grp, &glen)) {
    tsi_throw_message("Invalid source or group address");
  }
  if (grp.sa.sa_family == AF_INET && src.sa.sa_family == AF_INET) {
#ifdef IP_ADD_SOURCE_MEMBERSHIP
    struct ip_mreq_source m;
    memset(&m, 0, sizeof m);
    m.imr_multiaddr = grp.in.sin_addr;
    m.imr_sourceaddr = src.in.sin_addr;
    if (iface && iface->len > 0 && tsi_addr_parse(iface, 0, &ifa, &ilen) && ifa.sa.sa_family == AF_INET) {
      m.imr_interface = ifa.in.sin_addr;
    } else {
      m.imr_interface.s_addr = htonl(INADDR_ANY);
    }
    int opt = join ? IP_ADD_SOURCE_MEMBERSHIP : IP_DROP_SOURCE_MEMBERSHIP;
    if (setsockopt(u->fd, IPPROTO_IP, opt, &m, sizeof m) != 0) {
      tsi_throw_message(join ? "addSourceSpecificMembership failed" : "dropSourceSpecificMembership failed");
    }
    return;
#endif
  }
#ifdef MCAST_JOIN_SOURCE_GROUP
  struct group_source_req gsr;
  memset(&gsr, 0, sizeof gsr);
  if (iface && iface->len > 0) {
    const char *s = tsi_cstr(iface);
    const char *pct = strchr(s, '%');
    gsr.gsr_interface = if_nametoindex(pct ? pct + 1 : s);
  }
  memcpy(&gsr.gsr_group, &grp, glen);
  memcpy(&gsr.gsr_source, &src, slen);
  int level = grp.sa.sa_family == AF_INET6 ? IPPROTO_IPV6 : IPPROTO_IP;
  int opt = join ? MCAST_JOIN_SOURCE_GROUP : MCAST_LEAVE_SOURCE_GROUP;
  if (setsockopt(u->fd, level, opt, &gsr, sizeof gsr) != 0) {
    tsi_throw_message(join ? "addSourceSpecificMembership failed" : "dropSourceSpecificMembership failed");
  }
#else
  tsi_throw_message("Source-specific multicast is not supported on this platform");
#endif
}

void ts_udp_add_ssm(TsUdp *u, TsString *source, TsString *group, TsString *iface) {
  udp_ssm(u, source, group, iface, 1);
}

void ts_udp_drop_ssm(TsUdp *u, TsString *source, TsString *group, TsString *iface) {
  udp_ssm(u, source, group, iface, 0);
}
