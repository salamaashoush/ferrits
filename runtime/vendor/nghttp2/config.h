// What nghttp2's library half asks `config.h` about, answered for a POSIX
// platform rather than generated.
//
// Four defines, which is the whole of what `lib/` reads: the two headers that
// declare `htonl`, and the clock `nghttp2_time.c` reads. Its own build
// generates this with cmake and finds the same four; writing them down is what
// keeps this tree free of a configure step, exactly as BoringSSL's `gen/` does.
#ifndef TS_NGHTTP2_CONFIG_H
#define TS_NGHTTP2_CONFIG_H
#define HAVE_ARPA_INET_H 1
#define HAVE_NETINET_IN_H 1
#define HAVE_CLOCK_GETTIME 1
#define HAVE_DECL_CLOCK_MONOTONIC 1
#endif
