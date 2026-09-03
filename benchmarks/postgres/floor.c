// The floor: protocol v3 read straight off the socket, framing walked and
// nothing built at all.
//
// This is the number every other column here is measured against, and it is
// the transport and the server together: 51 of it is postgres's own execution
// by its own `EXPLAIN ANALYZE`, and the rest is the output encoding, the
// socket and this loop. No client can go below it, which is what makes the
// read half of a postgres client a much smaller prize than it looks.
//
// Trust auth, because what is being measured is the read loop and not SCRAM.
#include <arpa/inet.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

static double ms(struct timespec a, struct timespec b){return (b.tv_sec-a.tv_sec)*1e3+(b.tv_nsec-a.tv_nsec)/1e6;}

static int fd;
static unsigned char buf[1 << 20];
static size_t have, at;

static void wr(const void *p, size_t n) { if (write(fd, p, n) != (ssize_t)n) { perror("write"); exit(1); } }

// One more chunk, keeping whatever of the last message is unconsumed.
static int fill(void) {
  if (at > 0) { memmove(buf, buf + at, have - at); have -= at; at = 0; }
  if (have == sizeof buf) { fprintf(stderr, "message larger than the buffer\n"); exit(1); }
  ssize_t n = read(fd, buf + have, sizeof buf - have);
  if (n <= 0) return 0;
  have += (size_t)n;
  return 1;
}

// The next message, as its tag and its body. The body stays in the buffer.
static int msg(unsigned char *tag, const unsigned char **body, uint32_t *len) {
  for (;;) {
    if (have - at >= 5) {
      uint32_t l;
      memcpy(&l, buf + at + 1, 4);
      l = ntohl(l);
      if (have - at >= 1 + (size_t)l) {
        *tag = buf[at];
        *body = buf + at + 5;
        *len = l - 4;
        at += 1 + l;
        return 1;
      }
    }
    if (!fill()) return 0;
  }
}

int main(int argc, char **argv) {
  const int R = argc > 1 ? atoi(argv[1]) : 20;
  fd = socket(AF_INET, SOCK_STREAM, 0);
  int one = 1;
  setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
  const char *env = getenv("PGPORT");
  struct sockaddr_in sa = { .sin_family = AF_INET,
                            .sin_port = htons((uint16_t)(env ? atoi(env) : 55433)) };
  sa.sin_addr.s_addr = htonl(0x7f000001);
  if (connect(fd, (struct sockaddr *)&sa, sizeof sa) != 0) { perror("connect"); return 1; }

  // StartupMessage: length, 196608, then key/value pairs and a NUL.
  unsigned char start[128];
  size_t n = 8;
  const char *kv[] = { "user", "postgres", "database", "probe", "client_encoding", "UTF8" };
  for (int i = 0; i < 6; i++) { size_t l = strlen(kv[i]) + 1; memcpy(start + n, kv[i], l); n += l; }
  start[n++] = 0;
  uint32_t len = htonl((uint32_t)n), ver = htonl(196608);
  memcpy(start, &len, 4); memcpy(start + 4, &ver, 4);
  wr(start, n);

  unsigned char tag; const unsigned char *body; uint32_t l;
  while (msg(&tag, &body, &l)) if (tag == 'Z') break;      // ReadyForQuery

  // Parse / Bind / Describe / Execute / Sync, binary results, once.
  const char *sql = "SELECT id, name, v FROM t";
  unsigned char out[512]; size_t o = 0;
  out[o++] = 'P'; size_t plen = o; o += 4;
  out[o++] = 0;                                            // unnamed statement
  memcpy(out + o, sql, strlen(sql) + 1); o += strlen(sql) + 1;
  uint16_t zero = 0; memcpy(out + o, &zero, 2); o += 2;    // no parameter types
  uint32_t pl = htonl((uint32_t)(o - plen)); memcpy(out + plen, &pl, 4);
  wr(out, o);

  struct timespec a, b;
  long rows = 0, cells = 0, bytes = 0;
  double acc = 0;
  clock_gettime(CLOCK_MONOTONIC, &a);
  for (int r = 0; r < R; r++) {
    o = 0;
    out[o++] = 'B'; size_t bl = o; o += 4;
    out[o++] = 0; out[o++] = 0;                            // unnamed portal, unnamed statement
    memcpy(out + o, &zero, 2); o += 2;                     // no parameter formats
    memcpy(out + o, &zero, 2); o += 2;                     // no parameters
    uint16_t one16 = htons(1), fmt = htons(1);
    memcpy(out + o, &one16, 2); o += 2;                    // one result format code
    memcpy(out + o, &fmt, 2); o += 2;                      // binary, for every column
    uint32_t x = htonl((uint32_t)(o - bl)); memcpy(out + bl, &x, 4);
    out[o++] = 'E'; size_t el = o; o += 4;
    out[o++] = 0;                                          // unnamed portal
    uint32_t all = 0; memcpy(out + o, &all, 4); o += 4;    // no row limit
    x = htonl((uint32_t)(o - el)); memcpy(out + el, &x, 4);
    out[o++] = 'S'; x = htonl(4); memcpy(out + o, &x, 4); o += 4;
    wr(out, o);

    for (;;) {
      if (!msg(&tag, &body, &l)) { fprintf(stderr, "closed\n"); return 1; }
      if (tag == 'D') {
        rows++; bytes += l;
        uint16_t nf; memcpy(&nf, body, 2); nf = ntohs(nf);
        const unsigned char *p = body + 2;
        for (int i = 0; i < nf; i++) {
          int32_t fl; memcpy(&fl, p, 4); fl = (int32_t)ntohl((uint32_t)fl); p += 4;
          // The third column into a local, which is what the sqlite floor does
          // too: reading one field is what makes the check line comparable and
          // it is the only thing built here.
          if (i == 2 && fl == 8) {
            uint64_t bits = 0;
            for (int k = 0; k < 8; k++) bits = (bits << 8) | p[k];
            double d; memcpy(&d, &bits, 8);
            acc += d;
          }
          if (fl > 0) p += fl;
          cells++;
        }
      } else if (tag == 'Z') break;
      else if (tag == 'E') { fprintf(stderr, "error: %.*s\n", (int)l, body); return 1; }
    }
  }
  clock_gettime(CLOCK_MONOTONIC, &b);
  printf("pg_all:%.0f\npg_get:-\npg_insert:-\npg_pipe:-\npg_copy:-\ncheck:%.0f %ld - -\n",
         ms(a, b), acc / R, rows / R);
  (void)bytes; (void)cells;
  return 0;
}
