// UDP sockets: a descriptor the loop watches, owned the way a stream socket is.
//
// The lifetime discipline is `net.c`'s and for the same reason: two things
// hold a socket, the program while its variable is in scope and the poller
// while the descriptor is registered, so one dropped with a receive
// outstanding stays alive until that receive settles.
//
// What differs from a stream is the shape of a transfer. A datagram arrives
// whole or not at all, so there is no partial read to reassemble and no
// partial write to resume; and it arrives from somewhere, so a receive has a
// sender to report as well as a length.
#ifndef TS_DGRAM_H
#define TS_DGRAM_H

#include "rt.h"

typedef struct TsUdp TsUdp;

// The counting pair, which `rc.rs` names for a `UdpSocket`.
void ts_udp_dup(void *u);
void ts_udp_drop(void *u);
extern const TsElemOps ts_elem_udp;

// One poller event for a UDP socket, routed here by its kind.
void tsi_udp_event(void *tag, int32_t what, int32_t err);

#endif
