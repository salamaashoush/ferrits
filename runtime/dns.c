// `dns.lookup`, which is the machine's own answer rather than the wire's.
//
// The split here is node's and programs depend on which side they are on.
// `lookup` is `getaddrinfo`: it answers what this machine is configured to
// believe, so `/etc/hosts` and whatever else nsswitch names are part of the
// answer, and it is what `net.connect` and `fetch` resolve through. `resolve*`
// asks the configured nameservers directly and none of that applies.
//
// What is worth naming here is not the lookup, which is the same blocking call
// `net.c` already makes on a pool thread. It is that the answer is a record
// with two fields, and that the runtime lays it out.
//
// That was said to be impossible, and the reason given was too broad. What the
// runtime cannot lay out is a shape that is generic: `Promise.allSettled`
// answers `{ status, value: T }` where `T` and its representation are decided
// per call site, so C has nothing to write into the second slot. A record here
// is fixed. `{ address, family }` is sixteen bytes holding a pointer and a
// double in every program there will ever be, so `ts_alloc` and two stores is
// the whole of it.
//
// The one thing the runtime never learns is which shape it built. A shape's id
// is interning order and varies per program, so the counting operations arrive
// as an argument that the compiler emitted at the call, and this file treats
// them as an opaque pointer to hand the promise. `crates/ferrits/src/api/record.rs` is the
// other half, and `abi-check` compares the two layouts rather than trusting
// either: the fields are ordered alphabetically and not in the order either
// side writes them, which is the mistake that would otherwise be silent memory
// corruption.
#include "dns.h"

#include "addr.h"
#include "async.h"
#include "collections.h"
#include "fs.h"
#include "net.h"
#include "pool.h"
#include "rt.h"
#include "text.h"

#include <arpa/inet.h>
#include <errno.h>
#include <fcntl.h>
#include <math.h>
#include <netdb.h>
#include <netinet/in.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#include "addr.h"
#include "dgram.h"
#include "except.h"
#include "poll.h"

// The fields in layout order, which is alphabetical and is not the order node
// documents them in. `abi-check` is what holds this to the compiler's answer.
typedef struct {
  TsString *address;
  double family;
} TsRecLookupAddress;

// The same, for `lookupService`. Alphabetical again, and `abi-check` holds it
// against the compiler's layout.
typedef struct {
  TsString *hostname;
  TsString *service;
} TsRecServiceName;

// The record owns its string, and the pair the compiler emitted for this
// shape is what releases it. Takes the reference to `address`.
static void *lookup_record(TsString *address, int32_t family) {
  TsRecLookupAddress *r = ts_alloc((int64_t)sizeof(TsRecLookupAddress));
  r->address = address;
  r->family = (double)family;
  return r;
}

// What the compiler says about a call beside its arguments, as one word.
// `crates/ferrits/src/build/lower/dns.rs` writes these and nothing checks the
// two against each other, so they change together.
enum {
  // Node's `DNS_ORDER_*`: the resolver's own order, or one family's addresses
  // ahead of the other's.
  LOOKUP_ORDER = 3,
  LOOKUP_IPV4_FIRST = 1,
  LOOKUP_IPV6_FIRST = 2,
  // Every address rather than the first.
  LOOKUP_ALL = 4,
  // `dns.lookup` rather than `dns/promises`' one, which differ in one thing
  // here: an empty host name is thrown by the first and rejected by the
  // second.
  LOOKUP_CALLBACK = 8,
  // The family was an option rather than an argument, which is the name
  // node's error gives it.
  LOOKUP_FAMILY_OPTION = 16,
};

typedef struct {
  TsWork w;
  TsPromise *promise;
  char *host;
  int32_t family;
  int32_t hints;
  int32_t flags;
  const TsElemOps *ops;
  // What the lookup answered, flattened on the pool thread. Nothing counted
  // may be built there: the bump allocator is one global with no lock, so a
  // string made off the loop thread is a race `--rc-check` cannot see.
  char (*texts)[INET6_ADDRSTRLEN];
  int32_t *families;
  int32_t count;
  int gai;
  // `errno` beside an `EAI_SYSTEM`, which is the failure in that case.
  int sys;
} LookupWork;

static void lookup_free(LookupWork *l) {
  free(l->host);
  free(l->texts);
  free(l->families);
  free(l);
}

// One pass over what the resolver answered, keeping the families asked for
// in the order they came. Node makes one pass or two, which is all `order`
// is: the resolver's order is never changed within a family.
static int32_t lookup_keep(LookupWork *l, const struct addrinfo *res, int32_t i,
                           int v4, int v6) {
  for (const struct addrinfo *a = res; a; a = a->ai_next) {
    if (!(v4 && a->ai_family == AF_INET) && !(v6 && a->ai_family == AF_INET6)) continue;
    TsSockAddr ss;
    memset(&ss, 0, sizeof ss);
    memcpy(&ss, a->ai_addr, a->ai_addrlen < sizeof ss ? a->ai_addrlen : sizeof ss);
    int32_t port = 0;
    tsi_addr_text(&ss, l->texts[i], sizeof l->texts[i], &port);
    l->families[i] = a->ai_family == AF_INET6 ? 6 : 4;
    i++;
  }
  return i;
}

static void lookup_run(TsWork *ww) {
  LookupWork *l = (LookupWork *)ww;
  struct addrinfo hints;
  memset(&hints, 0, sizeof hints);
  hints.ai_family = l->family == 4 ? AF_INET : l->family == 6 ? AF_INET6 : AF_UNSPEC;
  // Node asks for a socket type so that a host with both a stream and a
  // datagram service does not come back twice for every address.
  hints.ai_socktype = SOCK_STREAM;
  hints.ai_flags = l->hints;
  struct addrinfo *res = NULL;
  l->gai = getaddrinfo(l->host, NULL, &hints, &res);
  if (l->gai != 0) {
    l->sys = errno;
    if (res) freeaddrinfo(res);
    return;
  }
  int32_t n = 0;
  for (struct addrinfo *a = res; a; a = a->ai_next) {
    if (a->ai_family == AF_INET || a->ai_family == AF_INET6) n++;
  }
  if (n == 0) {
    l->gai = EAI_NONAME;
    if (res) freeaddrinfo(res);
    return;
  }
  l->texts = calloc((size_t)n, sizeof *l->texts);
  l->families = calloc((size_t)n, sizeof *l->families);
  if (!l->texts || !l->families) {
    l->gai = EAI_MEMORY;
    if (res) freeaddrinfo(res);
    return;
  }
  // Every address is kept even where one is answered: which one is first is
  // decided by the order, and the order is applied to the whole list.
  switch (l->flags & LOOKUP_ORDER) {
    case LOOKUP_IPV4_FIRST:
      l->count = lookup_keep(l, res, lookup_keep(l, res, 0, 1, 0), 0, 1);
      break;
    case LOOKUP_IPV6_FIRST:
      l->count = lookup_keep(l, res, lookup_keep(l, res, 0, 0, 1), 1, 0);
      break;
    default:
      l->count = lookup_keep(l, res, 0, 1, 1);
      break;
  }
  freeaddrinfo(res);
}

static void lookup_failed(TsPromise *p, const LookupWork *l) {
#ifdef EAI_SYSTEM
  // The one failure that is not the resolver's: node reports the `errno`
  // under its own name, `getaddrinfo EMFILE example.com`.
  if (l->gai == EAI_SYSTEM) {
    const char *code;
    const char *text;
    tsi_uv_error(l->sys, &code, &text);
    char msg[320];
    snprintf(msg, sizeof msg, "getaddrinfo %s %s", code, l->host);
    const TsSysCall sys = {.syscall = "getaddrinfo", .hostname = l->host};
    void *e = tsi_system_error(msg, l->sys, &sys);
    if (e) tsi_promise_reject_owned(p, e);
    else tsi_promise_settle_error(p, msg);
    return;
  }
#endif
  tsi_reject_lookup(p, "getaddrinfo", l->gai, l->host);
}

static void lookup_done(TsWork *ww) {
  LookupWork *l = (LookupWork *)ww;
  TsPromise *p = l->promise;
  if (l->gai) {
    lookup_failed(p, l);
  } else if (l->flags & LOOKUP_ALL) {
    TsArray *out = ts_array_new(tsi_elem_width(l->ops), 0, l->ops);
    for (int32_t i = 0; i < l->count; i++) {
      ts_store_ptr(ts_array_push_slot(out),
                   lookup_record(ts_str_new_lit(l->texts[i]), l->families[i]));
    }
    tsi_promise_settle_array(p, out);
  } else {
    tsi_promise_settle_ptr(p, lookup_record(ts_str_new_lit(l->texts[0]), l->families[0]));
  }
  ts_promise_drop(p);
  lookup_free(l);
}

// Node's `ERR_INVALID_ARG_VALUE`, in its words: a name with a dot in it is a
// property and one without is an argument, and the value is echoed as
// `inspect` writes it. The `code` it carries is not on what this throws.
[[noreturn]] static void lookup_invalid(const char *name, const char *reason,
                                        const char *received) {
  char msg[640];
  snprintf(msg, sizeof msg, "The %s '%s' %s. Received %s",
           strchr(name, '.') ? "property" : "argument", name, reason, received);
  tsi_throw_named("TypeError", msg);
}

// A host name with a zero byte in it, which `getaddrinfo` would read as the
// name in front of the byte and answer for.
[[noreturn]] static void lookup_null_byte(TsString *host) {
  TsString *shown = tsi_inspect_str(host);
  // Node echoes the first 128 characters of a value and says there were more.
  int cut = shown->u16len > 128;
  if (cut) {
    TsString *head = ts_str_slice(shown, 0, 128, 1);
    ts_str_drop(shown);
    shown = head;
  }
  // Copied out before the throw, which does not come back to release it.
  char received[400];
  snprintf(received, sizeof received, "%s%s", tsi_cstr(shown), cut ? "..." : "");
  ts_str_drop(shown);
  lookup_invalid("hostname", "must be a string without null bytes", received);
}

// `getaddrinfo`'s flags as this platform numbers them, which is what node's
// `dns.ADDRCONFIG` and its two neighbours are. Answered from the headers the
// call below is compiled against, so the number a program passes back as
// `hints` is the number `getaddrinfo` reads.
double ts_dns_addrconfig(void) { return (double)AI_ADDRCONFIG; }
double ts_dns_v4mapped(void) { return (double)AI_V4MAPPED; }
double ts_dns_all(void) { return (double)AI_ALL; }

// `hints >>> 0`, which is what node validates and then asks with.
static uint32_t lookup_hints(double hints) {
  if (!isfinite(hints)) return 0;
  double m = fmod(trunc(hints), 4294967296.0);
  if (m < 0) m += 4294967296.0;
  return (uint32_t)m;
}

// `ops` is the `dup`/`drop` pair the compiler emitted for the record shape,
// handed over at the call because this side cannot name a shape. It is the
// promise's value operations for the single answer and the array's element
// operations for all of them.
//
// The checks are node's, in node's order, and thrown as node throws them:
// both forms validate before they return, so a bad family is an exception at
// the call rather than a rejection.
TsPromise *ts_dns_lookup(TsString *host, double family, double hints,
                         int64_t flags, const TsElemOps *ops) {
  int64_t len = host ? host->len : 0;
  if (len && memchr(tsi_bytes(host), 0, (size_t)len)) lookup_null_byte(host);
  uint32_t h = lookup_hints(hints);
  if (h & ~(uint32_t)(AI_ADDRCONFIG | AI_ALL | AI_V4MAPPED)) {
    char received[16];
    snprintf(received, sizeof received, "%u", h);
    lookup_invalid("hints", "is invalid", received);
  }
  if (family != 0 && family != 4 && family != 6) {
    char received[TS_NUM_BUF];
    received[tsi_num_to_buf(family, received)] = '\0';
    lookup_invalid(flags & LOOKUP_FAMILY_OPTION ? "options.family" : "family",
                   "must be one of: 0, 4, 6", received);
  }
  int32_t all = (flags & LOOKUP_ALL) != 0;
  if (!len && (flags & LOOKUP_CALLBACK)) {
    lookup_invalid("hostname", "must be a non-empty string", "''");
  }
  TsPromise *p = all ? tsi_promise_for_array() : tsi_promise_for(ops);
  if (!len) {
    const char *msg = "The argument 'hostname' must be a non-empty string. Received ''";
    void *e = tsi_error_named("TypeError", msg);
    if (e) tsi_promise_reject_owned(p, e);
    else tsi_promise_settle_error(p, msg);
    return p;
  }

  // A host that is already an address is answered as it was written, with no
  // resolver asked and no family applied: `lookup("::0001", 4)` is
  // `{ address: "::0001", family: 6 }`. Settled here rather than on the pool,
  // which is what makes the callback form's answer a `process.nextTick`.
  int32_t numeric = tsi_ip_kind(host);
  if (numeric) {
    ts_str_dup(host);
    void *r = lookup_record(host, numeric);
    if (all) {
      TsArray *out = ts_array_new(tsi_elem_width(ops), 0, ops);
      ts_store_ptr(ts_array_push_slot(out), r);
      tsi_promise_settle_array(p, out);
    } else {
      tsi_promise_settle_ptr(p, r);
    }
    return p;
  }

  LookupWork *l = calloc(1, sizeof *l);
  if (!l || !(l->host = strdup(tsi_cstr(host)))) {
    free(l);
    tsi_promise_settle_error(p, "out of memory resolving a name");
    return p;
  }
  l->promise = p;
  ts_promise_dup(p);
  l->family = (int32_t)family;
  l->hints = (int32_t)h;
  l->flags = (int32_t)flags;
  l->ops = ops;
  l->w.run = lookup_run;
  l->w.done = lookup_done;
  if (!tsi_loop_submit(&l->w)) {
    tsi_promise_settle_error(p, "could not start a name lookup");
    ts_promise_drop(p);
    lookup_free(l);
  }
  return p;
}

// ------------------------------------------------------- `lookupService`
//
// `getnameinfo`, which is the other half of `lookup` rather than anything the
// resolver does: an address and a port back to a host name and a service name.
// It blocks on the platform's own tables and its resolver, so it goes to the
// pool exactly as `lookup` does.

typedef struct {
  TsWork w;
  TsPromise *promise;
  char *address;
  int32_t port;
  char host[NI_MAXHOST];
  char service[NI_MAXSERV];
  int gai;
} ServiceWork;

static void service_free(ServiceWork *s) {
  free(s->address);
  free(s);
}

static void service_run(TsWork *ww) {
  ServiceWork *s = (ServiceWork *)ww;
  TsSockAddr ss;
  socklen_t len = 0;
  // The address is parsed on this thread and no name lookup happens in it: an
  // input that is not already an address is refused rather than resolved, for
  // the reason node refuses one, that `lookupService` is the inverse of
  // `lookup` and not another spelling of it.
  TsString *text = ts_str_new_lit(s->address);
  int ok = tsi_addr_parse(text, s->port, &ss, &len);
  ts_str_drop(text);
  if (!ok) {
    // Not a resolver failure: the input was never an address. Node reports
    // that as an argument error rather than an `ENOTFOUND`, so the two are
    // told apart here rather than folded into the `getaddrinfo` message.
    s->gai = -1;
    return;
  }
  // `NI_NAMEREQD`, which is libuv's flag: an address with no name is a
  // failure node reports as `ENOTFOUND`, not the digits handed back.
  s->gai = getnameinfo(&ss.sa, len, s->host, sizeof s->host, s->service, sizeof s->service,
                       NI_NAMEREQD);
}

static void service_done(TsWork *ww) {
  ServiceWork *s = (ServiceWork *)ww;
  TsPromise *p = s->promise;
  if (s->gai == -1) {
    char msg[320];
    snprintf(msg, sizeof msg, "The argument 'address' is invalid. Received '%s'",
             s->address);
    tsi_promise_settle_error(p, msg);
  } else if (s->gai) {
    tsi_reject_lookup(p, "getnameinfo", s->gai, "");
  } else {
    TsRecServiceName *r = ts_alloc((int64_t)sizeof(TsRecServiceName));
    r->hostname = ts_str_new_lit(s->host);
    r->service = ts_str_new_lit(s->service);
    tsi_promise_settle_ptr(p, r);
  }
  ts_promise_drop(p);
  service_free(s);
}

TsPromise *ts_dns_lookup_service(TsString *address, double port,
                                 const TsElemOps *ops) {
  TsPromise *p = tsi_promise_for(ops);
  // Node's own check and its own words: a port outside the range is refused
  // before anything is asked of the platform.
  if (!(port >= 0) || port > 65535 || port != (double)(int32_t)port) {
    // Node's own words, including the value it was given, which is what makes
    // the message worth repeating rather than paraphrasing.
    char num[40];
    int64_t n = tsi_num_to_buf(port, num);
    char msg[96];
    snprintf(msg, sizeof msg,
             "Port should be >= 0 and < 65536. Received type number (%.*s).",
             (int)n, num);
    tsi_promise_settle_error(p, msg);
    return p;
  }
  ServiceWork *s = calloc(1, sizeof *s);
  const char *a = address ? tsi_cstr(address) : "";
  if (!s || !(s->address = strdup(a ? a : ""))) {
    free(s);
    tsi_promise_settle_error(p, "out of memory looking up a service");
    return p;
  }
  s->promise = p;
  ts_promise_dup(p);
  s->port = (int32_t)port;
  s->w.run = service_run;
  s->w.done = service_done;
  if (!tsi_loop_submit(&s->w)) {
    tsi_promise_settle_error(p, "could not start a service lookup");
    ts_promise_drop(p);
    service_free(s);
  }
  return p;
}

// ------------------------------------------------------------- the wire
//
// RFC 1035's message, which is a header, the question that was asked back
// again, and a run of records. Everything below reads it with the length in
// hand: a compressed name is a back-pointer into the same buffer, so a message
// that points forward or at itself is a loop, and one whose record claims more
// bytes than arrived is a read past the end. Both are what a hostile answer
// looks like, and both are refused rather than survived by luck.

#define DNS_HDR 12
#define DNS_MAX_NAME 255
#define DNS_MAX_LABEL 63
// Enough for the EDNS0 buffer this asks for, which is what keeps an answer
// from being truncated into a TCP retry that is not built.
#define DNS_UDP_SIZE 4096
#define DNS_MAX_JUMPS 64

enum {
  DNS_A = 1, DNS_NS = 2, DNS_CNAME = 5, DNS_SOA = 6, DNS_PTR = 12,
  DNS_MX = 15, DNS_TXT = 16, DNS_AAAA = 28, DNS_SRV = 33, DNS_NAPTR = 35,
  DNS_OPT = 41, DNS_CAA = 257,
};

static uint16_t rd16(const uint8_t *p) { return (uint16_t)((p[0] << 8) | p[1]); }
static uint32_t rd32(const uint8_t *p) {
  return ((uint32_t)p[0] << 24) | ((uint32_t)p[1] << 16) | ((uint32_t)p[2] << 8)
         | (uint32_t)p[3];
}

// `name` in wire form, appended at `out`. Answers the length written, or -1
// for a name no query can carry.
static int name_encode(const char *name, size_t n, uint8_t *out, size_t cap) {
  size_t w = 0;
  size_t i = 0;
  // A trailing dot is the root and is already implied by the terminator.
  if (n && name[n - 1] == '.') n--;
  if (n == 0) {
    if (cap < 1) return -1;
    out[0] = 0;
    return 1;
  }
  while (i < n) {
    size_t j = i;
    while (j < n && name[j] != '.') j++;
    size_t len = j - i;
    // An empty label is only legal as the terminator, so `a..b` is not a name.
    if (len == 0 || len > DNS_MAX_LABEL) return -1;
    if (w + 1 + len + 1 > cap || w + 1 + len + 1 > DNS_MAX_NAME + 1) return -1;
    out[w++] = (uint8_t)len;
    memcpy(out + w, name + i, len);
    w += len;
    i = j + 1;
  }
  if (w + 1 > cap) return -1;
  out[w++] = 0;
  return (int)w;
}

// A name at `*off`, decompressed into `out`. Advances `*off` past the name as
// it appears at that position, which for a compressed name is two bytes rather
// than the length of what it expands to.
//
// Answers 0 for anything malformed. The two hazards are a pointer that does
// not go strictly backwards, which is a loop, and an expansion longer than a
// name may be, which is the same loop written as a chain.
static int name_decode(const uint8_t *msg, size_t len, size_t *off, char *out,
                       size_t cap) {
  size_t w = 0;
  size_t p = *off;
  int jumps = 0;
  size_t after = 0;

  for (;;) {
    if (p >= len) return 0;
    uint8_t c = msg[p];
    if ((c & 0xC0) == 0xC0) {
      if (p + 1 >= len) return 0;
      size_t target = (size_t)(((c & 0x3F) << 8) | msg[p + 1]);
      // Strictly backwards, so a chain of pointers cannot be a cycle.
      if (target >= p) return 0;
      if (++jumps > DNS_MAX_JUMPS) return 0;
      if (!after) after = p + 2;
      p = target;
      continue;
    }
    if (c & 0xC0) return 0;  // the other two forms are not defined
    if (c == 0) {
      p++;
      break;
    }
    size_t l = c;
    if (p + 1 + l > len) return 0;
    // One for the dot, one for the terminator.
    if (w + l + 2 > cap || w + l + 2 > DNS_MAX_NAME + 2) return 0;
    if (w) out[w++] = '.';
    memcpy(out + w, msg + p + 1, l);
    w += l;
    p += 1 + l;
  }
  out[w] = '\0';
  *off = after ? after : p;
  return 1;
}

// Steps over a name without keeping it, for the question section and for the
// owner of a record nothing asked about.
static int name_skip(const uint8_t *msg, size_t len, size_t *off) {
  char scratch[DNS_MAX_NAME + 2];
  return name_decode(msg, len, off, scratch, sizeof scratch);
}

// ------------------------------------------------------------ the servers
//
// `/etc/resolv.conf`, read once. This is the only part of the machine's
// configuration `resolve*` uses: the search list and `ndots` belong to
// `lookup`, which is `getaddrinfo` and applies them itself, and applying them
// here as well would make the two answer differently for the same name.

#define DNS_MAX_SERVERS 3

typedef struct {
  int loaded;
  int n;
  TsSockAddr addr[DNS_MAX_SERVERS];
  int32_t timeout_ms;
  int32_t attempts;
} DnsConf;

// Per thread, as node's default resolver is per worker: `setServers` in one
// does not reach another, and the sockets below are registered with a loop.
static _Thread_local DnsConf conf;

// One server, in any of the four forms node accepts: a bare address of either
// family, `1.2.3.4:5353`, and `[2001:db8::1]:5353`. Answers 0 for anything
// else, which is a throw at the call rather than a server silently missing.
static int conf_parse(const char *text, TsSockAddr *out) {
  char host[80];
  int port = 53;
  size_t n = strlen(text);

  if (n && text[0] == '[') {
    // The bracketed form, which is the only way to write a port beside a v6
    // address: every other reading of the last colon is ambiguous.
    const char *close = strchr(text, ']');
    if (!close) return 0;
    size_t hn = (size_t)(close - text - 1);
    if (hn == 0 || hn >= sizeof host) return 0;
    memcpy(host, text + 1, hn);
    host[hn] = '\0';
    if (close[1] == ':') {
      port = atoi(close + 2);
      // Zero is what a caller writes for "whatever the default is", and both
      // engines read it that way rather than as an address they cannot use.
      if (port == 0) port = 53;
      if (port < 0 || port > 65535) return 0;
    } else if (close[1] != '\0') {
      return 0;
    }
  } else {
    const char *colon = strchr(text, ':');
    // More than one colon and no brackets is a v6 address without a port,
    // because `::1:53` is an address rather than `::1` on port 53.
    if (colon && !strchr(colon + 1, ':')) {
      size_t hn = (size_t)(colon - text);
      if (hn == 0 || hn >= sizeof host) return 0;
      memcpy(host, text, hn);
      host[hn] = '\0';
      port = atoi(colon + 1);
      if (port == 0) port = 53;
      if (port < 0 || port > 65535) return 0;
    } else {
      if (n == 0 || n >= sizeof host) return 0;
      memcpy(host, text, n + 1);
    }
  }

  memset(out, 0, sizeof *out);
  struct in_addr v4;
  struct in6_addr v6;
  if (inet_pton(AF_INET, host, &v4) == 1) {
    struct sockaddr_in *a = &out->in;
    a->sin_family = AF_INET;
    a->sin_addr = v4;
    a->sin_port = htons((uint16_t)port);
    return 1;
  }
  if (inet_pton(AF_INET6, host, &v6) == 1) {
    struct sockaddr_in6 *a = &out->in6;
    a->sin6_family = AF_INET6;
    a->sin6_addr = v6;
    a->sin6_port = htons((uint16_t)port);
    return 1;
  }
  return 0;
}

static void conf_add(const char *text) {
  if (conf.n >= DNS_MAX_SERVERS) return;
  TsSockAddr ss;
  if (conf_parse(text, &ss)) conf.addr[conf.n++] = ss;
}

static void conf_load(void) {
  if (conf.loaded) return;
  conf.loaded = 1;
  // glibc's defaults, which is what a `resolv.conf` with no `options` line
  // means rather than what this file would otherwise pick.
  conf.timeout_ms = 5000;
  conf.attempts = 2;

  FILE *f = fopen("/etc/resolv.conf", "r");
  if (f) {
    char line[512];
    while (fgets(line, sizeof line, f)) {
      char *p = line;
      while (*p == ' ' || *p == '\t') p++;
      if (*p == '#' || *p == ';' || *p == '\n' || *p == '\0') continue;
      if (strncmp(p, "nameserver", 10) == 0 && (p[10] == ' ' || p[10] == '\t')) {
        char *v = p + 10;
        while (*v == ' ' || *v == '\t') v++;
        char *e = v;
        while (*e && *e != ' ' && *e != '\t' && *e != '\n' && *e != '\r') e++;
        *e = '\0';
        conf_add(v);
      } else if (strncmp(p, "options", 7) == 0) {
        char *v = p + 7;
        for (char *tok = strtok(v, " \t\r\n"); tok; tok = strtok(NULL, " \t\r\n")) {
          if (strncmp(tok, "timeout:", 8) == 0) {
            int t = atoi(tok + 8);
            if (t > 0 && t <= 30) conf.timeout_ms = t * 1000;
          } else if (strncmp(tok, "attempts:", 9) == 0) {
            int a = atoi(tok + 9);
            if (a > 0 && a <= 5) conf.attempts = a;
          }
        }
      }
    }
    fclose(f);
  }
  // A machine with no resolver configured still has to answer something, and
  // loopback is what every stub resolver falls back to.
  if (conf.n == 0) conf_add("127.0.0.1");
}

// ---------------------------------------------------------------- the ids
//
// A query id and an ephemeral source port are the whole of what makes an
// off-path answer hard to forge, so the id is not a counter. The socket is
// also connected to the server it asked, which is what makes the kernel drop
// anything that did not come from there.

static _Thread_local uint64_t rng_state;

static uint16_t next_id(void) {
  if (!rng_state) {
    FILE *u = fopen("/dev/urandom", "rb");
    if (u) {
      if (fread(&rng_state, sizeof rng_state, 1, u) != 1) rng_state = 0;
      fclose(u);
    }
    // Never zero, which xorshift cannot leave.
    if (!rng_state) rng_state = (uint64_t)time(NULL) * 6364136223846793005ULL + 1;
  }
  rng_state ^= rng_state << 13;
  rng_state ^= rng_state >> 7;
  rng_state ^= rng_state << 17;
  return (uint16_t)(rng_state >> 32);
}

// --------------------------------------------------------------- a query
//
// One socket per query, connected to the server it is asking. That is not the
// only shape available and it is the one whose lifetime is already written
// down here: a query is a counted object the poller holds a reference through,
// exactly as a socket is, so a program that drops the promise mid-flight keeps
// it alive until the answer or the timeout settles it.
//
// What it buys over a shared socket is that there is no table keyed on
// transaction id to keep in step with the poller, and no question of which
// query an answer belongs to: the kernel already dropped everything that did
// not come from the server this socket asked.

typedef struct TsDnsSock TsDnsSock;

typedef struct TsDnsQ {
  int32_t rc;
  int32_t kind;
  // The next query outstanding on the same socket. A batch of thirty-two is a
  // list of thirty-two, walked once per answer; a table keyed on the
  // transaction id would be a second lifetime to keep in step for a list that
  // is this short.
  struct TsDnsQ *next;
  TsDnsSock *sock;
  TsPromise *promise;
  // The counting pair for a record answer, emitted by the compiler at the
  // call. NULL for the members that answer strings.
  const TsElemOps *ops;
  char *name;
  int32_t qtype;
  uint16_t id;
  int32_t server;
  int32_t attempt;
  // Answers one record rather than an array of them, which `resolveSoa` is
  // and nothing else here is.
  int32_t single;
  // Settled already, so a timer that fires afterwards has nothing to do.
  int32_t done;
  // This attempt's timeout, held by its promise rather than by the timer: a
  // timer that has already fired is freed, and a promise can be asked about
  // safely either way.
  TsPromise *timer;
  uint8_t query[DNS_MAX_NAME + 64];
  int32_t qlen;
} TsDnsQ;

// One socket per configured server, shared by every query that asks it.
//
// A socket per query was the obvious shape and it costs nine syscalls each: a
// `socket`, two `fcntl`, a `connect`, a `send`, an `epoll_ctl` to arm, a
// `recv`, an `epoll_ctl` to disarm and a `close`. Shared, a query costs the
// `send` and its share of a `recv`, and a batch of thirty-two arms the poller
// once. That is what c-ares does and it is most of the difference between
// matching node here and beating it.
//
// What it costs is that an answer has to be matched to its question, which is
// what the transaction id is for and what the list above is walked for. The
// socket is still connected to one server, so the kernel still drops anything
// that did not come from it.
//
// Never freed and never counted: one per server for the life of the process,
// so `tag_dup` and `tag_drop` find `TS_RC_PERSISTENT` and do nothing. The
// descriptor is registered only while a query is outstanding, which is what
// keeps an idle resolver from holding the loop open.
struct TsDnsSock {
  int32_t rc;
  int32_t kind;
  int fd;
  int32_t interest;
  int32_t server;
  TsDnsQ *queries;
};

static _Thread_local TsDnsSock sockets[DNS_MAX_SERVERS];

static void sock_sync(TsDnsSock *s);

static void sockets_finish(void) {
  for (int i = 0; i < DNS_MAX_SERVERS; i++) {
    TsDnsSock *s = &sockets[i];
    if (s->fd <= 0) continue;
    s->queries = NULL;
    sock_sync(s);
    close(s->fd);
    s->fd = 0;
  }
}

void tsi_dnsq_dup(void *p) {
  TsDnsQ *q = p;
  if (!q || q->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (q->rc < 0) rc_fail("dup of a DNS query whose count is already negative", q);
  if (q->kind != TS_OBJ_DNSQ)
    rc_fail("dup of a DNS query with a corrupt kind, probably already freed", q);
#endif
  q->rc++;
}

void tsi_dnsq_drop(void *p) {
  TsDnsQ *q = p;
  if (!q || q->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (q->rc < 0) rc_fail("drop of a DNS query whose count is already negative", q);
  if (q->kind != TS_OBJ_DNSQ)
    rc_fail("drop of a DNS query with a corrupt kind, probably already freed", q);
#endif
  if (--q->rc > 0) return;
  if (q->timer) ts_promise_drop(q->timer);
  if (q->promise) ts_promise_drop(q->promise);
  free(q->name);
  ts_free(q, (int64_t)sizeof(TsDnsQ));
}

TS_ELEM_OPS(tsi_elem_dnsq, void, tsi_dnsq_dup, tsi_dnsq_drop);

// The registration, on the same terms as every other watched descriptor: the
// poller is level-triggered, so a descriptor left registered with nothing
// waiting on it reports ready on every pass and spins the loop. Here that is
// once per socket rather than once per query, which is the whole point.
//
// The socket is never counted, so this takes no reference: what keeps it alive
// is that it is a file-scope object.
static void sock_sync(TsDnsSock *s) {
  int want = (s->fd >= 0 && s->queries) ? TS_POLL_READ : 0;
  if (want == s->interest) return;
  static const TsPollTagOps dns_poll_ops = { tsi_dnsq_dup, tsi_dnsq_drop, tsi_dns_event };
  if (!s->interest && want) tsi_loop_register_tag(TS_OBJ_DNSQ, &dns_poll_ops);
  if (!tsi_loop_watch(s->fd, s->interest, want, s)) return;
  s->interest = (int32_t)want;
}

// The socket for a server, opened once and kept.
//
// Connected, so the kernel drops anything that did not come from the server
// this asked. Without it every answer would have to be checked against its
// sender by hand, and the check that is not written is the one that is wrong.
static TsDnsSock *sock_for(int32_t server) {
  TsDnsSock *s = &sockets[server];
  if (s->fd > 0) return s;
  tsi_thread_finisher(sockets_finish);
  s->rc = TS_RC_PERSISTENT;
  s->kind = TS_OBJ_DNSQ;
  s->server = server;

  const TsSockAddr *srv = &conf.addr[server];
  socklen_t slen = srv->sa.sa_family == AF_INET6 ? sizeof(struct sockaddr_in6)
                                              : sizeof(struct sockaddr_in);
  int fd = socket(srv->sa.sa_family, SOCK_DGRAM, 0);
  if (fd < 0) return NULL;
  int fl = fcntl(fd, F_GETFL, 0);
  if (fl >= 0) fcntl(fd, F_SETFL, fl | O_NONBLOCK);
#ifdef SO_NOSIGPIPE
  int one = 1;
  setsockopt(fd, SOL_SOCKET, SO_NOSIGPIPE, &one, sizeof one);
#endif
  if (connect(fd, (const struct sockaddr *)srv, slen) != 0) {
    close(fd);
    return NULL;
  }
  s->fd = fd;
  return s;
}

// Takes a query off whichever socket holds it, which is what settling and
// retrying both begin with.
static void sock_unlink(TsDnsQ *q) {
  TsDnsSock *s = q->sock;
  if (!s) return;
  for (TsDnsQ **link = &s->queries; *link; link = &(*link)->next) {
    if (*link != q) continue;
    *link = q->next;
    q->next = NULL;
    q->sock = NULL;
    sock_sync(s);
    // The list held a reference, which is what let a program drop the promise
    // and leave the query running.
    tsi_dnsq_drop(q);
    return;
  }
  q->sock = NULL;
}

// What node calls the operation, which is the `syscall` on its error and the
// first word of the message: `queryA ENOTFOUND example.invalid`.
static const char *query_name(int32_t type) {
  switch (type) {
    case DNS_A: return "queryA";
    case DNS_AAAA: return "queryAaaa";
    case DNS_CNAME: return "queryCname";
    case DNS_NS: return "queryNs";
    case DNS_PTR: return "queryPtr";
    case DNS_TXT: return "queryTxt";
    case DNS_MX: return "queryMx";
    case DNS_SOA: return "querySoa";
    case DNS_SRV: return "querySrv";
    case DNS_NAPTR: return "queryNaptr";
    case DNS_CAA: return "queryCaa";
    default: return "query";
  }
}

// Settles and takes the query down. Nothing may touch `q` afterwards: the
// registration going away can be the reference that frees it.
static void dnsq_disarm(TsDnsQ *q);
static void sock_unlink(TsDnsQ *q);

// Settling takes the query off its socket, which can be the reference that
// frees it, so nothing may touch `q` after either of these.
static void dnsq_fail(TsDnsQ *q, const char *code) {
  if (q->done) return;
  q->done = 1;
  char msg[320];
  snprintf(msg, sizeof msg, "%s %s %s", query_name(q->qtype), code, q->name);
  tsi_promise_settle_error(q->promise, msg);
  dnsq_disarm(q);
  sock_unlink(q);
}

static void dnsq_settle_array(TsDnsQ *q, TsArray *a) {
  if (q->done) {
    ts_array_drop(a);
    return;
  }
  q->done = 1;
  tsi_promise_settle_array(q->promise, a);
  dnsq_disarm(q);
  sock_unlink(q);
}

// ------------------------------------------------------------ the answers
//
// One walk over the answer section, which every record type shares. It is
// written once because the bounds are the part worth getting right: a record
// whose `rdlength` runs past the end of what arrived is what a hostile answer
// looks like, and a walker per type is four more places to forget the check.

typedef void (*RecordFn)(const uint8_t *m, size_t len, size_t rdata,
                         size_t rdlen, void *ctx);

// Answers 0 for a message that does not parse. `*count` is how many records of
// `want` were handed over, which is what tells `ENODATA` from an answer.
static int walk_answers(const uint8_t *m, size_t len, int32_t want, RecordFn fn,
                        void *ctx, int *count) {
  *count = 0;
  if (len < DNS_HDR) return 0;
  int qd = rd16(m + 4);
  int an = rd16(m + 6);
  size_t off = DNS_HDR;
  for (int i = 0; i < qd; i++) {
    if (!name_skip(m, len, &off)) return 0;
    if (off + 4 > len) return 0;
    off += 4;
  }
  for (int i = 0; i < an; i++) {
    if (!name_skip(m, len, &off)) return 0;
    if (off + 10 > len) return 0;
    int32_t type = rd16(m + off);
    int32_t cls = rd16(m + off + 2);
    size_t rdlen = rd16(m + off + 8);
    off += 10;
    if (off + rdlen > len) return 0;
    // IN, and nothing else. A CHAOS record answering a question asked in IN is
    // not an answer to it.
    if (type == want && cls == 1) {
      (*count)++;
      if (fn) fn(m, len, off, rdlen, ctx);
    }
    off += rdlen;
  }
  return 1;
}

// An address, for A and AAAA. The length is checked against the family rather
// than trusted: a record whose type says address and whose `rdlength` says
// otherwise is refused rather than read as whatever it happens to fit.
static void each_address(const uint8_t *m, size_t len, size_t rdata,
                         size_t rdlen, void *ctx) {
  (void)len;
  TsArray *out = ctx;
  char text[INET6_ADDRSTRLEN];
  int fam = rdlen == 4 ? AF_INET : rdlen == 16 ? AF_INET6 : 0;
  if (!fam) return;
  if (!inet_ntop(fam, m + rdata, text, sizeof text)) return;
  ts_store_ptr(ts_array_push_slot(out), ts_str_new_lit(text));
}

// A name, for CNAME, NS and PTR.
static void each_name(const uint8_t *m, size_t len, size_t rdata, size_t rdlen,
                      void *ctx) {
  (void)rdlen;
  TsArray *out = ctx;
  char text[DNS_MAX_NAME + 2];
  size_t p = rdata;
  if (!name_decode(m, len, &p, text, sizeof text)) return;
  ts_store_ptr(ts_array_push_slot(out), ts_str_new_lit(text));
}

// TXT, which node answers as an array per record rather than a flat list: one
// record may carry several character-strings and the split between them is
// part of what was published.
static void each_txt(const uint8_t *m, size_t len, size_t rdata, size_t rdlen,
                     void *ctx) {
  (void)len;
  TsArray *out = ctx;
  TsArray *one = ts_array_new(TS_PTR, 0, &ts_elem_str);
  size_t p = rdata;
  size_t end = rdata + rdlen;
  while (p < end) {
    size_t l = m[p];
    if (p + 1 + l > end) break;
    // The bytes are copied out because the message is a stack buffer this
    // call is the last reader of, and the length is explicit because a
    // character-string may contain a zero byte: reading it as a C string
    // would truncate a published record.
    char *buf = tsi_bump_k(l + 1, TS_K_STR_DATA);
    memcpy(buf, m + p + 1, l);
    buf[l] = '\0';
    ts_store_ptr(ts_array_push_slot(one), tsi_str_alloc(buf, (int64_t)l));
    p += 1 + l;
  }
  ts_store_ptr(ts_array_push_slot(out), one);
}

// ------------------------------------------------------------- the records
//
// Every struct below is in **alphabetical field order**, which is the layout
// the compiler gives the shape and is not the order node enumerates them in.
// `Srv` is where the two visibly differ: node prints `name, port, priority,
// weight, type` and `type` sits fourth here. `abi-check` compares these
// against `crates/ferrits/src/api/record.rs` rather than trusting either side, because
// writing one of them in the printed order is silent memory corruption.
//
// The counting operations arrive as an argument. A shape's id is interning
// order and differs between programs, so this file can build the bytes and
// can never name what it built.

typedef struct {
  TsString *exchange;
  double priority;
  TsString *type;
} TsRecMx;

typedef struct {
  TsString *name;
  double port;
  double priority;
  TsString *type;
  double weight;
} TsRecSrv;

typedef struct {
  double expire;
  TsString *hostmaster;
  double minttl;
  TsString *nsname;
  double refresh;
  double retry;
  double serial;
  // Always absent, which is a null pointer here and `undefined` there. Node
  // lists this key and prints it; `Mx` and `Srv` carry a string in theirs.
  TsString *type;
  // The presence word every layout with an optional field carries, and the
  // one here has to be written: node lists all eight keys, so every bit is
  // set and `type` reads as a key holding `undefined` rather than as no key.
  int32_t present;
} TsRecSoa;

// What a record walk is building, which needs the array and nothing else for
// the string types and the element operations as well for these.
typedef struct {
  TsArray *out;
  const TsElemOps *ops;
} RecCtx;

static void each_mx(const uint8_t *m, size_t len, size_t rdata, size_t rdlen,
                    void *ctx) {
  RecCtx *c = ctx;
  if (rdlen < 3) return;
  char name[DNS_MAX_NAME + 2];
  size_t p = rdata + 2;
  if (!name_decode(m, len, &p, name, sizeof name)) return;
  TsRecMx *r = ts_alloc((int64_t)sizeof(TsRecMx));
  r->exchange = ts_str_new_lit(name);
  r->priority = (double)rd16(m + rdata);
  r->type = ts_str_new_lit("MX");
  ts_store_ptr(ts_array_push_slot(c->out), r);
}

static void each_srv(const uint8_t *m, size_t len, size_t rdata, size_t rdlen,
                     void *ctx) {
  RecCtx *c = ctx;
  if (rdlen < 7) return;
  char name[DNS_MAX_NAME + 2];
  size_t p = rdata + 6;
  if (!name_decode(m, len, &p, name, sizeof name)) return;
  TsRecSrv *r = ts_alloc((int64_t)sizeof(TsRecSrv));
  r->name = ts_str_new_lit(name);
  r->port = (double)rd16(m + rdata + 4);
  r->priority = (double)rd16(m + rdata);
  r->type = ts_str_new_lit("SRV");
  r->weight = (double)rd16(m + rdata + 2);
  ts_store_ptr(ts_array_push_slot(c->out), r);
}

static void each_soa(const uint8_t *m, size_t len, size_t rdata, size_t rdlen,
                     void *ctx) {
  RecCtx *c = ctx;
  (void)rdlen;
  char ns[DNS_MAX_NAME + 2];
  char host[DNS_MAX_NAME + 2];
  size_t p = rdata;
  if (!name_decode(m, len, &p, ns, sizeof ns)) return;
  if (!name_decode(m, len, &p, host, sizeof host)) return;
  if (p + 20 > len) return;
  TsRecSoa *r = ts_alloc((int64_t)sizeof(TsRecSoa));
  r->nsname = ts_str_new_lit(ns);
  r->hostmaster = ts_str_new_lit(host);
  r->serial = (double)rd32(m + p);
  r->refresh = (double)rd32(m + p + 4);
  r->retry = (double)rd32(m + p + 8);
  r->expire = (double)rd32(m + p + 12);
  r->minttl = (double)rd32(m + p + 16);
  r->type = NULL;
  r->present = 0xff;
  ts_store_ptr(ts_array_push_slot(c->out), r);
}

typedef struct {
  TsString *flags;
  double order;
  double preference;
  TsString *regexp;
  TsString *replacement;
  TsString *service;
  TsString *type;
  int32_t present;
} TsRecNaptr;

typedef struct {
  double critical;
  TsString *tag;
  TsString *value;
} TsRecCaaRaw;

static TsString *dns_bytes_to_str(const uint8_t *src, size_t n) {
  char *buf = tsi_bump_k(n + 1, TS_K_STR_DATA);
  if (n > 0) memcpy(buf, src, n);
  buf[n] = '\0';
  return tsi_str_alloc(buf, (int64_t)n);
}

static void each_naptr(const uint8_t *m, size_t len, size_t rdata, size_t rdlen,
                       void *ctx) {
  RecCtx *c = ctx;
  if (rdlen < 7 || rdata + rdlen > len) return;
  size_t end = rdata + rdlen;
  double order = (double)rd16(m + rdata);
  double pref = (double)rd16(m + rdata + 2);
  size_t p = rdata + 4;
  if (p >= end) return;
  uint8_t fl = m[p++];
  if (p + fl > end) return;
  const uint8_t *fp = m + p;
  p += fl;
  if (p >= end) return;
  uint8_t sl = m[p++];
  if (p + sl > end) return;
  const uint8_t *sp = m + p;
  p += sl;
  if (p >= end) return;
  uint8_t rl = m[p++];
  if (p + rl > end) return;
  const uint8_t *rp = m + p;
  p += rl;
  char repl[DNS_MAX_NAME + 2];
  if (!name_decode(m, len, &p, repl, sizeof repl)) return;
  TsRecNaptr *r = ts_alloc((int64_t)sizeof(TsRecNaptr));
  r->flags = dns_bytes_to_str(fp, fl);
  r->order = order;
  r->preference = pref;
  r->regexp = dns_bytes_to_str(rp, rl);
  r->replacement = ts_str_new_lit(repl);
  r->service = dns_bytes_to_str(sp, sl);
  r->type = NULL;
  r->present = 0x7f;
  ts_store_ptr(ts_array_push_slot(c->out), r);
}

static void each_caa(const uint8_t *m, size_t len, size_t rdata, size_t rdlen,
                     void *ctx) {
  RecCtx *c = ctx;
  if (rdlen < 2 || rdata + rdlen > len) return;
  uint8_t flags = m[rdata];
  uint8_t tag_len = m[rdata + 1];
  if (2 + (size_t)tag_len > rdlen) return;
  TsRecCaaRaw *r = ts_alloc((int64_t)sizeof(TsRecCaaRaw));
  r->critical = (double)(flags & 0x80);
  r->tag = dns_bytes_to_str(m + rdata + 2, tag_len);
  r->value = dns_bytes_to_str(m + rdata + 2 + tag_len, rdlen - 2 - tag_len);
  ts_store_ptr(ts_array_push_slot(c->out), r);
}

// -------------------------------------------------------------- the driver
//
// One attempt is one socket, one datagram and one timeout. A server that does
// not answer moves to the next, and running out of servers starts the next
// round; running out of rounds is `ETIMEOUT`.

static void dnsq_send(TsDnsQ *q);

// Takes the timeout down, whether it has fired or not.
//
// Cancelling by the promise rather than by the timer is what makes this safe
// to call either way: a timer that already fired is gone, and a scan that
// finds nothing is the answer rather than a use after free.
static void dnsq_disarm(TsDnsQ *q) {
  if (!q->timer) return;
  TsPromise *t = q->timer;
  q->timer = NULL;
  tsi_timer_cancel(t);
  ts_promise_drop(t);
}

static void dnsq_next(TsDnsQ *q) {
  if (q->done) return;
  dnsq_disarm(q);
  sock_unlink(q);
  if (q->done) return;
  q->server++;
  if (q->server >= conf.n) {
    q->server = 0;
    q->attempt++;
  }
  if (q->attempt >= conf.attempts) {
    dnsq_fail(q, "ETIMEOUT");
    return;
  }
  dnsq_send(q);
}

static void on_timeout(void *ctx) {
  TsDnsQ *q = ctx;
  if (q->done) return;
  dnsq_next(q);
}

static void on_timeout_release(void *ctx) { tsi_dnsq_drop(ctx); }

static void dnsq_send(TsDnsQ *q) {
  if (q->done) return;
  TsDnsSock *s = sock_for(q->server);
  if (!s) {
    dnsq_fail(q, "ECONNREFUSED");
    return;
  }

  ssize_t n;
  do {
    n = send(s->fd, q->query, (size_t)q->qlen, TS_SEND_FLAGS);
  } while (n < 0 && errno == EINTR);
  if (n != (ssize_t)q->qlen) {
    // This server is not reachable. Moving on rather than waiting out the
    // timeout is what makes a dead first nameserver cost nothing.
    q->server++;
    if (q->server >= conf.n) {
      q->server = 0;
      q->attempt++;
    }
    if (q->attempt >= conf.attempts) {
      dnsq_fail(q, "ECONNREFUSED");
      return;
    }
    dnsq_send(q);
    return;
  }

  // The list holds a reference, which is what lets a program drop the promise
  // and leave the query running to its answer or its timeout.
  tsi_dnsq_dup(q);
  q->sock = s;
  q->next = s->queries;
  s->queries = q;
  sock_sync(s);

  q->timer = ts_timer((double)conf.timeout_ms);
  tsi_dnsq_dup(q);
  tsi_promise_continue(q->timer, on_timeout, q, on_timeout_release);
}

// What the answer section becomes, given the type that was asked for.
static RecordFn reader_for(int32_t type) {
  switch (type) {
    case DNS_A:
    case DNS_AAAA: return each_address;
    case DNS_CNAME:
    case DNS_NS:
    case DNS_PTR: return each_name;
    case DNS_TXT: return each_txt;
    case DNS_MX: return each_mx;
    case DNS_SRV: return each_srv;
    case DNS_SOA: return each_soa;
    case DNS_NAPTR: return each_naptr;
    case DNS_CAA: return each_caa;
    default: return NULL;
  }
}

// What the array holds, which for a record is the pair the compiler emitted
// and handed over at the call.
static const TsElemOps *out_ops(const TsDnsQ *q) {
  if (q->ops) return q->ops;
  return q->qtype == DNS_TXT ? &ts_elem_array : &ts_elem_str;
}

// One answer, matched to the question that asked it.
//
// Anything that does not match is ignored rather than treated as an answer:
// the socket stays registered and every query's timeout still runs, which is
// what a late duplicate from a previous query looks like now that the socket
// outlives any one of them.
static void dispatch(TsDnsSock *s, const uint8_t *buf, size_t n) {
  if (n < DNS_HDR) return;
  uint16_t id = rd16(buf);
  if (!(buf[2] & 0x80)) return;

  TsDnsQ *q = NULL;
  for (TsDnsQ *c = s->queries; c; c = c->next) {
    if (c->id == id && !c->done) {
      q = c;
      break;
    }
  }
  if (!q) return;

  // Truncated. EDNS0 asked for four kilobytes, so this is a genuinely large
  // answer rather than the 512-byte limit, and reading the records that did
  // fit would answer a question nobody asked. Retrying over TCP is what node
  // does and is not built, so this says so rather than answering partly.
  if (buf[2] & 0x02) {
    dnsq_fail(q, "EBADRESP");
    return;
  }

  int rcode = buf[3] & 0x0F;
  switch (rcode) {
    case 0: break;
    case 1: dnsq_fail(q, "EFORMERR"); return;
    case 3: dnsq_fail(q, "ENOTFOUND"); return;
    // A server that failed, would not answer, or does not implement the type
    // is a reason to ask a different server rather than to give up, which is
    // what c-ares does and therefore what node does. With one server
    // configured the next round is the same server and this ends the same way.
    case 2:
    case 4:
    case 5: {
      static const char *code[] = { "", "", "ESERVFAIL", "", "ENOTIMP", "EREFUSED" };
      if (q->attempt + 1 >= conf.attempts && q->server + 1 >= conf.n) {
        dnsq_fail(q, code[rcode]);
      } else {
        dnsq_next(q);
      }
      return;
    }
    default: dnsq_fail(q, "EBADRESP"); return;
  }

  RecordFn fn = reader_for(q->qtype);
  TsArray *out = ts_array_new(tsi_elem_width(out_ops(q)), 0, out_ops(q));
  RecCtx rc = { out, q->ops };
  // The record readers want the element operations as well as the array; the
  // string ones want only the array, and passing the context to both would
  // mean two shapes of walk for one walker.
  void *ctx = q->ops ? (void *)&rc : (void *)out;
  int count = 0;
  if (!walk_answers(buf, n, q->qtype, fn, ctx, &count)) {
    ts_array_drop(out);
    dnsq_fail(q, "EBADRESP");
    return;
  }
  if (count == 0 || out->len == 0) {
    ts_array_drop(out);
    // The name exists and has nothing of this type, which node tells apart
    // from the name not existing at all.
    dnsq_fail(q, "ENODATA");
    return;
  }
  if (q->single) {
    // One record rather than an array of them. The array owned it, so the
    // reference is taken out before the array is given back.
    void *one = ts_load_ptr(out->data);
    q->ops->dup(one);
    ts_array_drop(out);
    q->done = 1;
    tsi_promise_settle_ptr(q->promise, one);
    dnsq_disarm(q);
    sock_unlink(q);
    return;
  }
  dnsq_settle_array(q, out);
}

void tsi_dns_event(void *tag, int32_t what, int32_t err) {
  TsDnsSock *s = tag;
  if (s->fd < 0) return;
  if ((what & TS_EV_ERROR) && err) {
    // The server is not listening, which a connected UDP socket learns from an
    // ICMP port unreachable. Every query on it moves to the next server.
    for (TsDnsQ *q = s->queries; q;) {
      TsDnsQ *nx = q->next;
      dnsq_next(q);
      q = nx;
    }
    return;
  }
  if (!(what & (TS_EV_READ | TS_EV_EOF))) return;

  // Drained rather than one datagram per wake. A batch of thirty-two questions
  // is answered by thirty-two datagrams that arrive together, and taking one
  // per pass of the poller would be thirty-two wakes for one batch.
  uint8_t buf[DNS_UDP_SIZE];
  for (;;) {
    ssize_t n;
    do {
      n = recv(s->fd, buf, sizeof buf, 0);
    } while (n < 0 && errno == EINTR);
    if (n < 0) {
      if (errno == EAGAIN || errno == EWOULDBLOCK) break;
      for (TsDnsQ *q = s->queries; q;) {
        TsDnsQ *nx = q->next;
        dnsq_next(q);
        q = nx;
      }
      break;
    }
    dispatch(s, buf, (size_t)n);
    if (!s->queries) break;
  }
  sock_sync(s);
}

// ------------------------------------------------------------ the question

static int build_query(TsDnsQ *q, const char *name, size_t nlen) {
  uint8_t *m = q->query;
  q->id = next_id();
  m[0] = (uint8_t)(q->id >> 8);
  m[1] = (uint8_t)(q->id & 0xFF);
  // Recursion desired, which is what asking a resolver rather than an
  // authority means.
  m[2] = 0x01;
  m[3] = 0x00;
  m[4] = 0; m[5] = 1;   // one question
  m[6] = 0; m[7] = 0;
  m[8] = 0; m[9] = 0;
  m[10] = 0; m[11] = 1;  // one additional: the OPT record below
  // 4 for the question's type and class, 11 for the OPT record.
  int nw = name_encode(name, nlen, m + DNS_HDR, sizeof q->query - DNS_HDR - 4 - 11);
  if (nw < 0) return 0;
  size_t off = DNS_HDR + (size_t)nw;
  m[off++] = (uint8_t)(q->qtype >> 8);
  m[off++] = (uint8_t)(q->qtype & 0xFF);
  m[off++] = 0;
  m[off++] = 1;  // IN

  // EDNS0, whose whole purpose here is the buffer size: without it an answer
  // over 512 bytes is truncated and needs a TCP retry, and a TXT or NS answer
  // of any size passes that easily.
  m[off++] = 0;  // the root name
  m[off++] = 0; m[off++] = DNS_OPT;
  m[off++] = (uint8_t)(DNS_UDP_SIZE >> 8);
  m[off++] = (uint8_t)(DNS_UDP_SIZE & 0xFF);
  m[off++] = 0; m[off++] = 0; m[off++] = 0; m[off++] = 0;  // extended rcode and flags
  m[off++] = 0; m[off++] = 0;                              // no options
  q->qlen = (int32_t)off;
  return 1;
}

static TsPromise *query_start(const char *name, size_t nlen, int32_t type,
                              const TsElemOps *ops, int32_t single) {
  conf_load();
  TsPromise *p = single ? tsi_promise_for(ops) : tsi_promise_for_array();
  // `setServers([])` is allowed, and a resolver with nowhere to ask says so
  // rather than walking off the end of the server list.
  if (conf.n == 0) {
    char msg[320];
    snprintf(msg, sizeof msg, "%s ESERVFAIL %.*s", query_name(type), (int)nlen, name);
    tsi_promise_settle_error(p, msg);
    return p;
  }

  TsDnsQ *q = ts_alloc((int64_t)sizeof(TsDnsQ));
  memset(q, 0, sizeof *q);
  q->rc = 1;
  q->kind = TS_OBJ_DNSQ;
  q->qtype = type;
  q->ops = ops;
  q->single = single;
  q->promise = p;
  ts_promise_dup(p);
  q->name = strndup(name, nlen);
  if (!q->name) {
    q->name = NULL;
    tsi_promise_settle_error(p, "out of memory starting a query");
    q->done = 1;
    tsi_dnsq_drop(q);
    return p;
  }
  if (!build_query(q, name, nlen)) {
    // A name no query can carry: an empty label, or one over sixty-three
    // bytes, or a whole name over two hundred and fifty-five.
    q->done = 1;
    char msg[320];
    snprintf(msg, sizeof msg, "%s EBADNAME %s", query_name(type), q->name);
    tsi_promise_settle_error(p, msg);
    tsi_dnsq_drop(q);
    return p;
  }
  dnsq_send(q);
  // The starting reference. What holds the query from here is the poller while
  // the descriptor is registered and the timeout while it is armed, so a
  // program that drops the promise cannot leave either writing into freed
  // memory.
  tsi_dnsq_drop(q);
  return p;
}

TsPromise *ts_dns_query(TsString *name, double type) {
  const char *d = name ? ts_str_flatten(name) : "";
  return query_start(d, name ? (size_t)name->len : 0, (int32_t)type, NULL, 0);
}

// The record-answering half. `ops` is the counting pair the compiler emitted
// for the shape, which is the only way this side can hand one to a promise.
TsPromise *ts_dns_query_rec(TsString *name, double type, const TsElemOps *ops) {
  const char *d = name ? ts_str_flatten(name) : "";
  return query_start(d, name ? (size_t)name->len : 0, (int32_t)type, ops, 0);
}

// `resolveSoa`, which answers the record rather than a list of one.
TsPromise *ts_dns_query_one(TsString *name, double type, const TsElemOps *ops) {
  const char *d = name ? ts_str_flatten(name) : "";
  return query_start(d, name ? (size_t)name->len : 0, (int32_t)type, ops, 1);
}

// ----------------------------------------------------------------- reverse
//
// A PTR query under the arpa tree, which is the whole of what `reverse` is.

TsPromise *ts_dns_reverse(TsString *ip) {
  char arpa[80];
  int32_t kind = tsi_ip_kind(ip);
  const char *d = ip ? ts_str_flatten(ip) : "";
  size_t n = ip ? (size_t)ip->len : 0;

  if (kind == 4) {
    TsSockAddr ss;
    socklen_t len = 0;
    if (!tsi_addr_parse(ip, 0, &ss, &len)) kind = 0;
    else {
      const uint8_t *b = (const uint8_t *)&ss.in.sin_addr;
      snprintf(arpa, sizeof arpa, "%u.%u.%u.%u.in-addr.arpa", b[3], b[2], b[1], b[0]);
    }
  } else if (kind == 6) {
    TsSockAddr ss;
    socklen_t len = 0;
    if (!tsi_addr_parse(ip, 0, &ss, &len)) kind = 0;
    else {
      const uint8_t *b =
          (const uint8_t *)&ss.in6.sin6_addr;
      static const char hex[] = "0123456789abcdef";
      char *o = arpa;
      // Every nibble, least significant first, each its own label.
      for (int i = 15; i >= 0; i--) {
        *o++ = hex[b[i] & 0x0F];
        *o++ = '.';
        *o++ = hex[(b[i] >> 4) & 0x0F];
        *o++ = '.';
      }
      memcpy(o, "ip6.arpa", 9);
    }
  }

  if (kind == 0) {
    TsPromise *p = tsi_promise_for_array();
    char msg[320];
    // Node's wording for an address it cannot read, which is not a query
    // failure because no query was made.
    snprintf(msg, sizeof msg, "getHostByAddr EINVAL %.*s", (int)n, d);
    tsi_promise_settle_error(p, msg);
    return p;
  }
  return query_start(arpa, strlen(arpa), DNS_PTR, NULL, 0);
}

// ----------------------------------------------------------------- servers

// The port is written only where it is not 53, and a v6 address that carries
// one is bracketed. Both are node's spellings, and they are the spellings
// `setServers` reads back, so the pair round-trips.
TsArray *ts_dns_get_servers(void) {
  conf_load();
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  for (int i = 0; i < conf.n; i++) {
    char text[INET6_ADDRSTRLEN];
    int32_t port = 0;
    tsi_addr_text(&conf.addr[i], text, sizeof text, &port);
    char full[INET6_ADDRSTRLEN + 16];
    if (port == 53) {
      snprintf(full, sizeof full, "%s", text);
    } else if (conf.addr[i].sa.sa_family == AF_INET6) {
      snprintf(full, sizeof full, "[%s]:%d", text, port);
    } else {
      snprintf(full, sizeof full, "%s:%d", text, port);
    }
    ts_store_ptr(ts_array_push_slot(out), ts_str_new_lit(full));
  }
  return out;
}

void ts_dns_set_servers(TsArray *list) {
  conf_load();
  // Every entry is read before any of them is kept, so a list with a bad
  // address in the middle leaves the resolver as it was rather than half
  // replaced. Node throws on the same input and this is what makes the throw
  // mean the same thing.
  TsSockAddr parsed[DNS_MAX_SERVERS];
  int n = 0;
  for (int64_t i = 0; i < list->len; i++) {
    TsString *s = ts_load_ptr(list->data + i * TS_PTR);
    const char *text = s ? tsi_cstr(s) : "";
    TsSockAddr one;
    if (!conf_parse(text ? text : "", &one)) {
      char msg[160];
      snprintf(msg, sizeof msg, "Invalid IP address: %s", text ? text : "");
      tsi_throw_message(msg);
    }
    if (n < DNS_MAX_SERVERS) parsed[n++] = one;
  }
  // An empty list is allowed and leaves no server at all, which is what node
  // does. A query then has nowhere to ask and says so.
  for (int i = 0; i < n; i++) conf.addr[i] = parsed[i];
  conf.n = n;
}
