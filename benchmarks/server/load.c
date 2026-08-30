// A pipelining HTTP/1.1 client that counts every response and times each one.
//
// The installed load generators cannot saturate a server on one machine: `oha`
// at 64 connections burns about 147% of a core keeping a server at 74% of one,
// and a hand-written C server, node and bun then all answer within 3% of each
// other. What that measures is the client and the loopback. Sending several
// requests before reading the first answer moves the bottleneck back to the
// server, which is what TechEmpower's plaintext case does and why its depth is
// sixteen.
//
//   load <host> <port> <connections> <depth> <seconds> <threads> <body bytes> [path]
//
// It prints one line of `key:value` pairs, which `benchmarks/server/run.sh`
// and `benchmarks/todo/run.sh` read:
//
//   rps:N reqs:N p50:us p90:us p99:us p999:us max:us mean:us
//
// Responses are counted rather than sampled. Both framings are decoded, which
// is not optional: node answers `res.writeHead(...)` followed by `end(body)`
// with `Transfer-Encoding: chunked`, so a client that only understands a
// declared length reports node as having failed rather than as being slow.
// A response this cannot account for is an error and not a fast one.
//
// Latency is from the byte going out to the last byte of its answer coming
// back, per request, kept in a histogram at 100 nanosecond resolution rather
// than a reservoir: a percentile taken from a sample is a percentile of the
// sample. Under a depth above one it includes the queueing behind the requests
// in front, which is what a pipelining client actually sees.

#define _POSIX_C_SOURCE 200809L
#include <arpa/inet.h>
#include <errno.h>
#include <netinet/in.h>
#include <netinet/tcp.h>
#include <poll.h>
#include <pthread.h>
#include <stdint.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

#define IN_BUF (1 << 16)
#define OUT_BUF (1 << 16)

// 100 ns a bucket, up to 100 ms. Anything slower than that is not a percentile
// question any more and goes in the overflow, whose count still moves the
// percentiles and whose worst value is reported exactly.
#define BUCKETS 1000000
#define TICK_NS 100

enum { WANT_HEAD, WANT_LENGTH, WANT_CHUNK_SIZE, WANT_CHUNK_DATA, WANT_CHUNK_CRLF, WANT_TRAILER };

typedef struct {
  int fd;
  int inflight;
  char in[IN_BUF];
  size_t in_len;
  char out[OUT_BUF];
  size_t out_len;
  size_t out_at;
  int state;
  long long left;
  // When each in-flight request went out, oldest first: a pipelined server
  // answers in order, so the queue is a ring and the answer that arrives
  // belongs to the request at its head.
  double *sent;
  int cap;
  int head;
  int tail;
  long long done;
} Conn;

typedef struct {
  const char *host;
  int port;
  int conns;
  int depth;
  double until;
  size_t req_len;
  const char *req;
  long long done;
  int failed;
  uint32_t *hist;
  long long over;
  double worst;
  double total;
} Job;

static double now_s(void) {
  struct timespec t;
  clock_gettime(CLOCK_MONOTONIC, &t);
  return (double)t.tv_sec + (double)t.tv_nsec / 1e9;
}

// The blank line that ends a header block, and a case-insensitive header name
// at the start of a line. Both are written out rather than reached for:
// `memmem` is a GNU extension on one of the two platforms this builds on and
// behind a feature macro on the other, and `strncasecmp` would be an include
// for one call.
static char *find_blank(char *p, size_t n) {
  for (size_t i = 0; i + 3 < n; i++) {
    if (p[i] == '\r' && p[i + 1] == '\n' && p[i + 2] == '\r' && p[i + 3] == '\n') return p + i;
  }
  return NULL;
}

static int header_is(const char *p, const char *want) {
  for (size_t i = 0; want[i]; i++) {
    char c = p[i];
    if (c >= 'A' && c <= 'Z') c = (char)(c - 'A' + 'a');
    if (c != want[i]) return 0;
  }
  return 1;
}

static void queue(Conn *c, const char *req, size_t n, double at) {
  if (c->out_len + n > OUT_BUF) return;
  memcpy(c->out + c->out_len, req, n);
  c->out_len += n;
  c->sent[c->tail] = at;
  c->tail = (c->tail + 1) % c->cap;
  c->inflight++;
}

static void finished(Job *j, Conn *c, double at) {
  double took = at - c->sent[c->head];
  c->head = (c->head + 1) % c->cap;
  c->inflight--;
  c->done++;
  j->total += took;
  if (took > j->worst) j->worst = took;
  long long slot = (long long)(took * 1e9 / TICK_NS);
  if (slot < 0) slot = 0;
  if (slot >= BUCKETS) j->over++;
  else j->hist[slot]++;
}

// Everything read so far, as far as it can be accounted for. Answers 0 for a
// response this cannot decode, which is a failure and not a fast server.
static int consume(Job *j, Conn *c, double at) {
  size_t p = 0;
  for (;;) {
    size_t have = c->in_len - p;
    switch (c->state) {
      case WANT_HEAD: {
        char *end = find_blank(c->in + p, have);
        if (!end) goto out;
        size_t head = (size_t)(end - (c->in + p)) + 4;
        long long len = -1;
        int chunked = 0;
        for (size_t i = p; i + 18 < p + head; i++) {
          if (i != p && c->in[i - 1] != '\n') continue;
          if (header_is(c->in + i, "content-length:")) {
            len = strtoll(c->in + i + 15, NULL, 10);
          } else if (header_is(c->in + i, "transfer-encoding:")) {
            // Only `chunked`, which is the only one anything here sends.
            for (size_t k = i + 18; k < p + head && c->in[k] != '\r'; k++) {
              if (header_is(c->in + k, "chunked")) chunked = 1;
            }
          }
        }
        p += head;
        if (chunked) {
          c->state = WANT_CHUNK_SIZE;
        } else if (len >= 0) {
          c->left = len;
          c->state = WANT_LENGTH;
        } else {
          return 0;
        }
        break;
      }
      case WANT_LENGTH: {
        size_t take = (size_t)c->left < have ? (size_t)c->left : have;
        c->left -= (long long)take;
        p += take;
        if (c->left > 0) goto out;
        c->state = WANT_HEAD;
        finished(j, c, at);
        break;
      }
      case WANT_CHUNK_SIZE: {
        // A hexadecimal size and then a newline, with any chunk extension
        // between them ignored.
        char *nl = memchr(c->in + p, '\n', have);
        if (!nl) goto out;
        c->left = strtoll(c->in + p, NULL, 16);
        p = (size_t)(nl - c->in) + 1;
        c->state = c->left > 0 ? WANT_CHUNK_DATA : WANT_TRAILER;
        break;
      }
      case WANT_CHUNK_DATA: {
        size_t take = (size_t)c->left < have ? (size_t)c->left : have;
        c->left -= (long long)take;
        p += take;
        if (c->left > 0) goto out;
        c->state = WANT_CHUNK_CRLF;
        break;
      }
      case WANT_CHUNK_CRLF: {
        if (have < 2) goto out;
        p += 2;
        c->state = WANT_CHUNK_SIZE;
        break;
      }
      case WANT_TRAILER: {
        // The last chunk's own newline, and no trailers: nothing here sends
        // any, and one that arrived would be an unaccounted response rather
        // than a miscount.
        if (have < 2) goto out;
        p += 2;
        c->state = WANT_HEAD;
        finished(j, c, at);
        break;
      }
      default:
        return 0;
    }
  }
out:
  if (p) {
    memmove(c->in, c->in + p, c->in_len - p);
    c->in_len -= p;
  }
  return 1;
}

static void *worker(void *arg) {
  Job *j = arg;
  Conn *cs = calloc((size_t)j->conns, sizeof(Conn));
  struct pollfd *fds = calloc((size_t)j->conns, sizeof(struct pollfd));
  j->hist = calloc(BUCKETS, sizeof(uint32_t));
  if (!cs || !fds || !j->hist) {
    j->failed = 1;
    return NULL;
  }
  struct sockaddr_in a;
  memset(&a, 0, sizeof a);
  a.sin_family = AF_INET;
  a.sin_port = htons((uint16_t)j->port);
  inet_pton(AF_INET, j->host, &a.sin_addr);

  for (int i = 0; i < j->conns; i++) {
    int fd = socket(AF_INET, SOCK_STREAM, 0);
    if (fd < 0 || connect(fd, (struct sockaddr *)&a, sizeof a) != 0) {
      j->failed = 1;
      goto done;
    }
    int one = 1;
    setsockopt(fd, IPPROTO_TCP, TCP_NODELAY, &one, sizeof one);
    cs[i].fd = fd;
    cs[i].cap = j->depth + 1;
    cs[i].sent = calloc((size_t)cs[i].cap, sizeof(double));
    if (!cs[i].sent) {
      j->failed = 1;
      goto done;
    }
    double at = now_s();
    for (int d = 0; d < j->depth; d++) queue(&cs[i], j->req, j->req_len, at);
  }

  while (now_s() < j->until) {
    for (int i = 0; i < j->conns; i++) {
      fds[i].fd = cs[i].fd;
      fds[i].events = (short)(POLLIN | (cs[i].out_at < cs[i].out_len ? POLLOUT : 0));
      fds[i].revents = 0;
    }
    if (poll(fds, (nfds_t)j->conns, 200) < 0 && errno != EINTR) break;
    double at = now_s();
    for (int i = 0; i < j->conns; i++) {
      Conn *c = &cs[i];
      if (fds[i].revents & POLLOUT) {
        ssize_t n = send(c->fd, c->out + c->out_at, c->out_len - c->out_at, 0);
        if (n > 0) {
          c->out_at += (size_t)n;
          if (c->out_at == c->out_len) c->out_at = c->out_len = 0;
        } else if (n < 0 && errno != EAGAIN && errno != EINTR) {
          j->failed = 1;
          goto done;
        }
      }
      if (!(fds[i].revents & (POLLIN | POLLHUP | POLLERR))) continue;
      ssize_t n = recv(c->fd, c->in + c->in_len, IN_BUF - c->in_len, 0);
      if (n <= 0) {
        // A server that closed the connection stopped keeping it alive, which
        // is a different program from the one being measured.
        j->failed = 1;
        goto done;
      }
      c->in_len += (size_t)n;
      if (!consume(j, c, at)) {
        j->failed = 1;
        goto done;
      }
      while (c->inflight < j->depth && c->out_len + j->req_len <= OUT_BUF) {
        queue(c, j->req, j->req_len, at);
      }
    }
  }
done:
  for (int i = 0; i < j->conns; i++) {
    if (!cs) break;
    j->done += cs[i].done;
    free(cs[i].sent);
    if (cs[i].fd > 0) close(cs[i].fd);
  }
  free(cs);
  free(fds);
  return NULL;
}

// The bucket a share of the answers falls at or below, in microseconds.
static double quantile(const uint32_t *hist, long long over, double worst, long long total,
                       double q) {
  if (total <= 0) return 0;
  long long want = (long long)((double)total * q);
  if (want >= total) want = total - 1;
  long long seen = 0;
  for (long long i = 0; i < BUCKETS; i++) {
    seen += hist[i];
    if (seen > want) return (double)(i * TICK_NS) / 1000.0;
  }
  (void)over;
  return worst * 1e6;
}

int main(int argc, char **argv) {
  if (argc < 8) {
    fprintf(stderr, "usage: load host port conns depth secs threads bodybytes [path]\n");
    return 2;
  }
  const char *host = argv[1];
  int port = atoi(argv[2]);
  int conns = atoi(argv[3]);
  int depth = atoi(argv[4]);
  int secs = atoi(argv[5]);
  int threads = atoi(argv[6]);
  int body = atoi(argv[7]);
  const char *path = argc > 8 ? argv[8] : "/";
  if (threads < 1) threads = 1;
  if (conns < threads) threads = conns;
  if (depth < 1) depth = 1;

  // One request, built once and sent over and over. A body of zero bytes is
  // the plaintext GET; anything else is a POST that declares its length, which
  // is the framing the body case exists to measure.
  static char req[65536];
  size_t req_len;
  if (body <= 0) {
    req_len = (size_t)snprintf(req, sizeof req, "GET %s HTTP/1.1\r\nHost: %s\r\n\r\n", path,
                               host);
  } else {
    if ((size_t)body > sizeof req - 256) {
      fprintf(stderr, "body too large\n");
      return 2;
    }
    int head = snprintf(req, sizeof req,
                        "POST %s HTTP/1.1\r\nHost: %s\r\nContent-Type: application/json\r\n"
                        "Content-Length: %d\r\n\r\n",
                        path, host, body);
    // A body a JSON endpoint will actually parse, rather than `x` repeated:
    // what is being measured is reading a document, and a server that has to
    // refuse it is doing different work.
    static const char shape[] = "{\"title\":\"write it down\",\"done\":false}";
    int shape_len = (int)sizeof shape - 1;
    if (body == shape_len) {
      memcpy(req + head, shape, (size_t)body);
    } else {
      memset(req + head, 'x', (size_t)body);
    }
    req_len = (size_t)head + (size_t)body;
  }

  pthread_t *ts = calloc((size_t)threads, sizeof(pthread_t));
  Job *jobs = calloc((size_t)threads, sizeof(Job));
  if (!ts || !jobs) return 1;
  int per = conns / threads;
  int extra = conns % threads;
  double start = now_s();
  double until = start + secs;
  for (int i = 0; i < threads; i++) {
    jobs[i] = (Job){ .host = host,
                     .port = port,
                     .conns = per + (i < extra ? 1 : 0),
                     .depth = depth,
                     .until = until,
                     .req_len = req_len,
                     .req = req };
    if (pthread_create(&ts[i], NULL, worker, &jobs[i]) != 0) return 1;
  }
  uint32_t *hist = calloc(BUCKETS, sizeof(uint32_t));
  if (!hist) return 1;
  long long total = 0, over = 0;
  double worst = 0, sum = 0;
  int failed = 0;
  for (int i = 0; i < threads; i++) {
    pthread_join(ts[i], NULL);
    total += jobs[i].done;
    over += jobs[i].over;
    sum += jobs[i].total;
    if (jobs[i].worst > worst) worst = jobs[i].worst;
    failed |= jobs[i].failed;
    if (jobs[i].hist) {
      for (long long k = 0; k < BUCKETS; k++) hist[k] += jobs[i].hist[k];
      free(jobs[i].hist);
    }
  }
  double elapsed = now_s() - start;
  free(ts);
  free(jobs);
  if (failed || total == 0) {
    fprintf(stderr, "a connection failed or answered something this cannot decode\n");
    free(hist);
    return 1;
  }
  printf("rps:%lld reqs:%lld p50:%.1f p90:%.1f p99:%.1f p999:%.1f max:%.1f mean:%.1f\n",
         (long long)((double)total / (elapsed > 0 ? elapsed : 1)), total,
         quantile(hist, over, worst, total, 0.50), quantile(hist, over, worst, total, 0.90),
         quantile(hist, over, worst, total, 0.99), quantile(hist, over, worst, total, 0.999),
         worst * 1e6, sum / (double)total * 1e6);
  free(hist);
  return 0;
}
