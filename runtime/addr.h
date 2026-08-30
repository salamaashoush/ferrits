// The address grammar, as text.
//
// Separate from `net.c` because none of it touches a descriptor, and a helper
// in a unit that owns the loop is marked `LOOP` and drags the loop in with it.
#ifndef TS_ADDR_H
#define TS_ADDR_H

#include "rt.h"

#include <sys/socket.h>

// 4, 6 or 0, under node's grammar rather than the platform's. `net.isIP` is
// this, and so is the test `dns.lookup` makes before it resolves anything: a
// host that is already an address is answered without a resolver.
int32_t tsi_ip_kind(TsString *s);

double ts_net_is_ip(TsString *s);
int32_t ts_net_is_ipv4(TsString *s);
int32_t ts_net_is_ipv6(TsString *s);

// A `sockaddr` as node reports it: the numeric text and the port. `out` takes
// at least INET6_ADDRSTRLEN bytes, and a family this does not know leaves the
// empty string and port zero.
void tsi_addr_text(const struct sockaddr_storage *ss, char *out, size_t n,
                   int32_t *port);

// The other direction, and no name lookup in it: text that is already an
// address becomes a `sockaddr` here on the calling thread. Answers 0 for
// anything `tsi_ip_kind` would answer 0 for, which is what makes it the fast
// path a `send` to a numeric destination takes instead of the thread pool.
int tsi_addr_parse(TsString *host, int32_t port, struct sockaddr_storage *ss,
                   socklen_t *len);

#endif
