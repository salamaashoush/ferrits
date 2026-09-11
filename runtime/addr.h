// The address grammar, as text.
//
// Separate from `net.c` because none of it touches a descriptor, and a helper
// in a unit that owns the loop is marked `LOOP` and drags the loop in with it.
#ifndef TS_ADDR_H
#define TS_ADDR_H

#include "rt.h"

#include <netinet/in.h>
#include <sys/socket.h>

// 4, 6 or 0, under node's grammar rather than the platform's. `net.isIP` is
// this, and so is the test `dns.lookup` makes before it resolves anything: a
// host that is already an address is answered without a resolver.
int32_t tsi_ip_kind(TsString *s);

double ts_net_is_ip(TsString *s);
int32_t ts_net_is_ipv4(TsString *s);
int32_t ts_net_is_ipv6(TsString *s);

// An address as the socket calls take it, which here is always IPv4 or IPv6.
//
// Not `sockaddr_storage`, which is sized for every family a platform has,
// 128 bytes on Linux, and is read back through a cast to the family it
// holds. The union is the two families this runtime opens, `&addr.sa` is
// what a call takes and `addr.in6` is what a family reads, with no cast in
// either direction.
typedef union TsSockAddr {
  struct sockaddr sa;
  struct sockaddr_in in;
  struct sockaddr_in6 in6;
} TsSockAddr;

// A `sockaddr` as node reports it: the numeric text and the port. `out` takes
// at least INET6_ADDRSTRLEN bytes, and a family this does not know leaves the
// empty string and port zero.
void tsi_addr_text(const TsSockAddr *ss, char *out, size_t n,
                   int32_t *port);

// The other direction, and no name lookup in it: text that is already an
// address becomes a `sockaddr` here on the calling thread. Answers 0 for
// anything `tsi_ip_kind` would answer 0 for, which is what makes it the fast
// path a `send` to a numeric destination takes instead of the thread pool.
int tsi_addr_parse(TsString *host, int32_t port, TsSockAddr *ss,
                   socklen_t *len);

#endif
