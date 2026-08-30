// The stub resolver: DNS on the wire, over the loop's own poller.
//
// Node reaches c-ares for this, which brings a socket layer and a processing
// model of its own that would have to be driven from ours. The wire format is
// a header, a question and a run of records, and the whole of what `resolve*`
// needs from it is here instead. What that buys is not only the dependency: a
// query is one datagram on one socket the poller already knows how to wait on,
// and the answer is parsed straight into the array a program reads, with no
// intermediate list of structs to walk and free.
//
// This is not `lookup`. `lookup` is `getaddrinfo` and answers what the machine
// is configured to believe, which includes `/etc/hosts` and whatever else
// nsswitch names; `resolve*` asks the configured nameservers and nothing else.
// Node draws the same line and programs depend on which side they are on.
#ifndef TS_DNS_H
#define TS_DNS_H

#include "rt.h"

// The counting pair for a query in flight, which the poller holds a reference
// through exactly as it does for a socket.
void tsi_dnsq_dup(void *q);
void tsi_dnsq_drop(void *q);

// One poller event for a query's socket, routed here by its kind.
void tsi_dns_event(void *tag, int32_t what, int32_t err);


#endif
