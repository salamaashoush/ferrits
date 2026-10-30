// The address grammar, as text: what `isIP` answers and what a name that is
// already an address parses to.
//
// A unit of its own because none of it touches a descriptor. `net.c`, and
// `dgram.c` and `dns.c` beside it, own the loop, so a helper defined in one of
// them is marked `LOOP` and drags `ts_run_loop` and everything it roots into
// any program that calls it. A command-line tool that validates an address
// would link the poller and the thread pool for three string comparisons.
//
// Node's grammar rather than the platform's, and the difference is not
// cosmetic at either end. `inet_pton` accepts a leading zero on some libcs and
// reads `0177.0.0.1` as octal on others, where node answers 0 for both; and no
// libc accepts the `%zone` suffix that node's own regular expression does, so
// `::1%eth0` would be 0 here and 6 there. What node answers is the contract,
// so what node accepts is written out below.
//
// The shape is RFC 4291's, which is what node's alternation enumerates: at
// most one `::`, eight sixteen-bit groups counting a trailing dotted quad as
// two, and eight exactly when there is no `::` at all.
#include "addr.h"

#include "rt.h"
#include "text.h"

#include <arpa/inet.h>
#include <netinet/in.h>
#include <string.h>

// One decimal octet, advancing `*i` past it. -1 for anything that is not one.
static int ipv4_octet(const char *s, int64_t n, int64_t *i) {
  int64_t start = *i;
  int v = 0, digits = 0;
  while (*i < n && s[*i] >= '0' && s[*i] <= '9' && digits < 3) {
    v = v * 10 + (s[*i] - '0');
    (*i)++;
    digits++;
  }
  if (digits == 0 || v > 255) return -1;
  // A leading zero is not an octet with a zero in front of it, it is a
  // different notation, and node reads it as no address at all.
  if (digits > 1 && s[start] == '0') return -1;
  return v;
}

// Whether `s[from..n)` is exactly a dotted quad, with nothing after it.
static int is_ipv4_span(const char *s, int64_t from, int64_t n) {
  int64_t i = from;
  for (int part = 0; part < 4; part++) {
    if (part) {
      if (i >= n || s[i] != '.') return 0;
      i++;
    }
    if (ipv4_octet(s, n, &i) < 0) return 0;
  }
  return i == n;
}

// One group of one to four hexadecimal digits. -1 for anything else.
static int ipv6_group(const char *s, int64_t n, int64_t *i) {
  int digits = 0;
  while (*i < n && digits < 4) {
    char c = s[*i];
    int ok = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'f')
             || (c >= 'A' && c <= 'F');
    if (!ok) break;
    (*i)++;
    digits++;
  }
  return digits ? 0 : -1;
}

static int is_ipv6_span(const char *s, int64_t from, int64_t n) {
  int64_t i = from;
  // Groups seen, counting a trailing dotted quad as the two it stands for.
  int groups = 0;
  int compressed = 0;

  if (i + 1 < n && s[i] == ':' && s[i + 1] == ':') {
    compressed = 1;
    i += 2;
    if (i == n) return 1;
  } else if (i < n && s[i] == ':') {
    // One leading colon is not the start of anything: `:1::` is not an
    // address, and neither is `:1:2:3:4:5:6:7:8`.
    return 0;
  }

  for (;;) {
    // The dotted quad is only ever the last thing, so it is tried first and
    // has to reach the end of the span to count at all.
    if (is_ipv4_span(s, i, n)) {
      groups += 2;
      break;
    }
    if (ipv6_group(s, n, &i) < 0) return 0;
    groups++;
    if (i == n) break;
    if (s[i] != ':') return 0;
    i++;
    if (i < n && s[i] == ':') {
      // A second `::` leaves the number of groups it stands for undecidable,
      // which is why the standard allows one.
      if (compressed) return 0;
      compressed = 1;
      i++;
      if (i == n) break;
    } else if (i == n) {
      // A trailing single colon: `1:2:` is not `1:2::`.
      return 0;
    }
  }

  if (groups > 8) return 0;
  // `::` stands for at least one group, so a compressed address has room left
  // and an uncompressed one is exactly full.
  return compressed ? groups <= 7 : groups == 8;
}

int32_t tsi_ip_kind(TsString *s) {
  if (!s || s->len == 0) return 0;
  const char *d = ts_str_flatten(s);
  int64_t n = s->len;
  if (is_ipv4_span(d, 0, n)) return 4;
  // The zone belongs to the v6 form alone, and node takes any of
  // `[0-9a-zA-Z-.:]` in it. An address never holds a `%`, so the first one is
  // where the address ends.
  int64_t addr = n;
  for (int64_t i = 0; i < n; i++) {
    if (d[i] == '%') {
      addr = i;
      break;
    }
  }
  if (addr != n) {
    if (addr + 1 >= n) return 0;
    for (int64_t i = addr + 1; i < n; i++) {
      char c = d[i];
      int ok = (c >= '0' && c <= '9') || (c >= 'a' && c <= 'z')
               || (c >= 'A' && c <= 'Z') || c == '-' || c == '.' || c == ':';
      if (!ok) return 0;
    }
  }
  return is_ipv6_span(d, 0, addr) ? 6 : 0;
}

double ts_net_is_ip(TsString *s) { return (double)tsi_ip_kind(s); }
int32_t ts_net_is_ipv4(TsString *s) { return tsi_ip_kind(s) == 4; }
int32_t ts_net_is_ipv6(TsString *s) { return tsi_ip_kind(s) == 6; }

// An address of one family as the platform writes it back, which is what
// `net.SocketAddress` answers for `address`: `::0:1` reads back as `::1`. ""
// for text that is not an address of that family.
TsString *ts_net_canonical(TsString *host, double family) {
  TsSockAddr ss;
  socklen_t len;
  char out[64];
  int32_t port;
  if (!tsi_addr_parse(host, 0, &ss, &len) ||
      ss.sa.sa_family != (family == 6 ? AF_INET6 : AF_INET))
    return ts_str_new_lit("");
  tsi_addr_text(&ss, out, sizeof out, &port);
  return ts_str_new_lit(out);
}

// ------------------------------------------------------- and as a sockaddr
//
// The two directions between an address and the bytes a syscall takes. Neither
// resolves a name: what a name costs is a blocking call on a pool thread, and
// keeping that out of here is what lets a caller with a numeric destination
// skip the thread entirely.

void tsi_addr_text(const TsSockAddr *ss, char *out, size_t n,
                   int32_t *port) {
  out[0] = '\0';
  *port = 0;
  if (ss->sa.sa_family == AF_INET) {
    const struct sockaddr_in *a = &ss->in;
    inet_ntop(AF_INET, &a->sin_addr, out, (socklen_t)n);
    *port = (int32_t)ntohs(a->sin_port);
  } else if (ss->sa.sa_family == AF_INET6) {
    const struct sockaddr_in6 *a = &ss->in6;
    inet_ntop(AF_INET6, &a->sin6_addr, out, (socklen_t)n);
    *port = (int32_t)ntohs(a->sin6_port);
  }
}

int tsi_addr_parse(TsString *host, int32_t port, TsSockAddr *ss,
                   socklen_t *len) {
  int32_t kind = tsi_ip_kind(host);
  if (kind == 0) return 0;
  // `tsi_ip_kind` accepted it, so the bytes are an address and the only thing
  // left is to write them down. The zone is dropped: a scope identifier needs
  // an interface index, `if_nametoindex` is a lookup of its own, and a program
  // that wants one can say so when there is a member that takes it.
  const char *d = ts_str_flatten(host);
  int64_t n = host->len;
  char buf[64];
  for (int64_t i = 0; i < n; i++) {
    if (d[i] == '%') {
      n = i;
      break;
    }
  }
  if (n >= (int64_t)sizeof buf) return 0;
  memcpy(buf, d, (size_t)n);
  buf[n] = '\0';

  memset(ss, 0, sizeof *ss);
  if (kind == 4) {
    struct sockaddr_in *a = &ss->in;
    if (inet_pton(AF_INET, buf, &a->sin_addr) != 1) return 0;
    a->sin_family = AF_INET;
    a->sin_port = htons((uint16_t)port);
    *len = sizeof *a;
    return 1;
  }
  struct sockaddr_in6 *a = &ss->in6;
  if (inet_pton(AF_INET6, buf, &a->sin6_addr) != 1) return 0;
  a->sin6_family = AF_INET6;
  a->sin6_port = htons((uint16_t)port);
  *len = sizeof *a;
  return 1;
}
