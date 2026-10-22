// Server-sent events: the framing, and the object a server writes one through.
//
// `text/event-stream` is a `ReadableStream<Uint8Array>` with a framing on it,
// and both halves of that are already here: the stream is `runtime/stream.c`'s
// and a `Response` over one is what `out_pump` has been sending a chunk at a
// time since the server was written. What this file is, is the framing, in one
// place rather than in every program that writes one.
//
// The framing is four fields, a blank line, and one rule that catches
// everybody: a newline *inside* a `data` value starts a second `data:` line
// rather than travelling as a byte, so a program that interpolates a message
// with a line break in it into `"data: " + s + "\n\n"` has written two events,
// one of them malformed. That is the reason this is here and not in a helper
// each program writes for itself.
//
// **The reader is here and the client is not.** `runtime/eventsource.c` is a
// unit of its own because it reaches `ts_fetch`, and `ts_fetch` is where the
// record layer is linked: a program that only serves an event stream would
// otherwise carry BoringSSL's SSL layer, which is 1.2 MB, for a client it
// never opens. `runtime/httpc.c` is separate from `runtime/http.c` for exactly
// this and it is the same 1.2 MB.
#include "buf.h"
#include "http.h"
#include "message.h"
#include "rt.h"
#include "sse.h"
#include "stream.h"
#include "text.h"

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

// ------------------------------------------------------------- the server

typedef struct TsSse {
  int32_t rc;
  int32_t kind;
  // The body a `Response` is built over. This holds the stream and the stream
  // borrows this back as its source, which is the arrangement `stream.h`
  // describes: counting both ways would be a cycle neither end could break.
  TsStream *body;
  int32_t closed;
  // The frame being built, kept between events, so a server sending one a
  // second settles at the high-water mark of a single event and allocates
  // nothing after that.
  TsBuf out;
} TsSse;

static void sse_want(void *source, int on) {
  (void)source;
  (void)on;
}

// The consumer gave up, which for this stream is the client hanging up. There
// is nothing to wait for and nothing more worth framing.
static TsPromise *sse_cancel(void *source) {
  ((TsSse *)source)->closed = 1;
  return NULL;
}

static const TsStreamSource sse_source = {sse_want, sse_cancel};

void ts_sse_dup(void *p) {
  TsSse *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
  s->rc++;
}

void ts_sse_drop(void *p) {
  TsSse *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
  if (--s->rc > 0) return;
  if (s->body) {
    // The stream outlives this wherever a `Response` still holds it, and it
    // must not call back into a source that has gone.
    tsi_stream_detach(s->body);
    ts_stream_drop(s->body);
  }
  free(s->out.data);
  ts_free(s, (int64_t)sizeof(TsSse));
}

TS_ELEM_OPS(ts_elem_sse, void, ts_sse_dup, ts_sse_drop);

TsSse *ts_sse_new(void) {
  TsSse *s = ts_alloc((int64_t)sizeof(TsSse));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_SSE;
  // One event queued before the source is told to wait. The HTTP server asks
  // for the next chunk once the last has left the socket, so what a client
  // that reads slowly slows is the send rather than this process.
  s->body = tsi_stream_new(s, &sse_source, 1);
  return s;
}

// One field as its own line, with a value that may carry newlines: each of
// those starts a line of its own under the same name, which is what the
// format says a multi-line `data` is.
static void sse_field(TsBuf *b, const char *name, size_t nlen, const char *v,
                      size_t vlen) {
  size_t at = 0;
  for (;;) {
    const char *nl = memchr(v + at, '\n', vlen - at);
    size_t end = nl ? (size_t)(nl - v) : vlen;
    size_t line = end - at;
    // A `\r\n` in the value is one break rather than two, so the carriage
    // return goes with the newline that follows it.
    if (line && v[at + line - 1] == '\r') line--;
    tsi_buf_put(b, name, nlen);
    tsi_buf_put(b, ": ", 2);
    if (line) tsi_buf_put(b, v + at, line);
    tsi_buf_put(b, "\n", 1);
    if (!nl) return;
    at = end + 1;
    if (at > vlen) return;
  }
}

static void sse_flush(TsSse *s) {
  if (s->out.len && !s->closed) {
    tsi_stream_push(s->body, s->out.data, (int64_t)s->out.len);
  }
  tsi_buf_reset(&s->out);
}

// `event:` and `id:` before `data:`, which is the order every server writes
// and the order a parser is cheapest to read: the fields that decide what the
// event is come before the one that may be several lines.
void ts_sse_send(TsSse *s, TsString *data, TsString *event, TsString *id) {
  if (s->closed) return;
  if (event && event->len) {
    sse_field(&s->out, "event", 5, tsi_bytes(event), (size_t)event->len);
  }
  if (id && id->len) {
    sse_field(&s->out, "id", 2, tsi_bytes(id), (size_t)id->len);
  }
  sse_field(&s->out, "data", 4, data ? tsi_bytes(data) : "",
            data ? (size_t)data->len : 0);
  tsi_buf_put(&s->out, "\n", 1);
  sse_flush(s);
}

// How long a client waits before reconnecting, which it remembers until
// something changes it.
void ts_sse_retry(TsSse *s, double ms) {
  if (s->closed || !(ms >= 0)) return;
  char n[32];
  int len = snprintf(n, sizeof n, "%lld", (long long)ms);
  if (len < 0 || (size_t)len >= sizeof n) return;
  tsi_buf_put(&s->out, "retry: ", 7);
  tsi_buf_put(&s->out, n, (size_t)len);
  tsi_buf_put(&s->out, "\n\n", 2);
  sse_flush(s);
}

// A comment line, which is what a keep-alive is: it carries nothing, it
// dispatches no event, and it is the only thing that gets through an
// intermediary that would otherwise time the connection out.
void ts_sse_comment(TsSse *s, TsString *text) {
  if (s->closed) return;
  sse_field(&s->out, "", 0, text ? tsi_bytes(text) : "",
            text ? (size_t)text->len : 0);
  tsi_buf_put(&s->out, "\n", 1);
  sse_flush(s);
}

void ts_sse_close(TsSse *s) {
  if (s->closed) return;
  s->closed = 1;
  tsi_stream_close(s->body);
}

TsStream *ts_sse_body(TsSse *s) {
  ts_stream_dup(s->body);
  return s->body;
}

// What is queued here and has not reached the socket, which is the question
// `WebSocket.bufferedAmount` answers and the only way a program sending faster
// than a client reads can find out.
double ts_sse_buffered(TsSse *s) { return (double)tsi_stream_queued(s->body); }

// The response with the headers the format needs, which is what a program
// would otherwise write out and get one of wrong. There is no
// `content-length`, so the server frames it chunked; `cache-control` is what
// stops an intermediary holding the whole stream back until it ends.
TsMessage *ts_sse_response(TsSse *s) {
  TsMessage *m = ts_response_new_stream(s->body);
  tsi_msg_set_header_kept(m, "content-type", 12, "text/event-stream", 17, HDR_NAME_KEPT | HDR_VALUE_KEPT);
  tsi_msg_set_header_kept(m, "cache-control", 13, "no-cache", 8, HDR_NAME_KEPT | HDR_VALUE_KEPT);
  return m;
}

// ------------------------------------------------------------- the parser
//
// The format's own rules, which are not the obvious ones. A line ends at CR,
// LF or CRLF, and a CR that ended a read is not a line end until the next byte
// says whether an LF follows it. A line with no colon is a field with an empty
// value. One space after the colon is framing rather than value, and a second
// space is not. A blank line dispatches, and a dispatch with an empty data
// buffer is not an event at all, which is what a run of comments leaves.

struct TsSseParser {
  void *owner;
  const TsSseSink *ops;
  TsBuf line;
  TsBuf data;
  TsBuf event;
  int32_t pending_cr;
  int32_t saw_data;
};

TsSseParser *tsi_sse_parser_new(void *owner, const TsSseSink *ops) {
  TsSseParser *p = calloc(1, sizeof *p);
  if (!p) trap("out of memory reading an event stream");
  p->owner = owner;
  p->ops = ops;
  return p;
}

void tsi_sse_parser_free(TsSseParser *p) {
  if (!p) return;
  free(p->line.data);
  free(p->data.data);
  free(p->event.data);
  free(p);
}

static void sse_dispatch(TsSseParser *p) {
  if (!p->saw_data) {
    tsi_buf_reset(&p->event);
    return;
  }
  // The newline the last `data` line appended, which is framing rather than
  // content.
  size_t n = p->data.len;
  if (n && p->data.data[n - 1] == '\n') n--;
  p->ops->event(p->owner, p->data.data, n, p->event.data, p->event.len);
  tsi_buf_reset(&p->data);
  tsi_buf_reset(&p->event);
  p->saw_data = 0;
}

static void sse_line(TsSseParser *p, const char *l, size_t n) {
  if (!n) {
    sse_dispatch(p);
    return;
  }
  if (l[0] == ':') return;
  const char *colon = memchr(l, ':', n);
  size_t nlen = colon ? (size_t)(colon - l) : n;
  const char *v = colon ? colon + 1 : l + n;
  size_t vlen = colon ? n - nlen - 1 : 0;
  if (vlen && v[0] == ' ') {
    v++;
    vlen--;
  }
  if (nlen == 4 && !memcmp(l, "data", 4)) {
    tsi_buf_put(&p->data, v, vlen);
    tsi_buf_put(&p->data, "\n", 1);
    p->saw_data = 1;
    return;
  }
  if (nlen == 5 && !memcmp(l, "event", 5)) {
    tsi_buf_reset(&p->event);
    tsi_buf_put(&p->event, v, vlen);
    return;
  }
  if (nlen == 2 && !memcmp(l, "id", 2)) {
    // A value carrying a NUL is ignored rather than truncated, which is what
    // the format says and what stops one going back out as a header.
    if (!memchr(v, '\0', vlen)) p->ops->id(p->owner, v, vlen);
    return;
  }
  if (nlen == 5 && !memcmp(l, "retry", 5)) {
    if (!vlen) return;
    double ms = 0;
    for (size_t i = 0; i < vlen; i++) {
      if (v[i] < '0' || v[i] > '9') return;
      ms = ms * 10 + (v[i] - '0');
    }
    p->ops->retry(p->owner, ms);
    return;
  }
  // Every other field name is ignored, which is what the format says: a server
  // may send whatever it likes, and a client that stopped at a name it did not
  // know would break on the next revision of it.
}

void tsi_sse_parse(TsSseParser *p, const char *b, size_t n) {
  size_t at = 0;
  if (p->pending_cr) {
    p->pending_cr = 0;
    // The LF of a CRLF that straddled two reads, already accounted for by the
    // line the CR ended.
    if (n && b[0] == '\n') at = 1;
  }
  while (at < n) {
    size_t start = at;
    while (at < n && b[at] != '\n' && b[at] != '\r') at++;
    tsi_buf_put(&p->line, b + start, at - start);
    if (at == n) return;
    int cr = b[at] == '\r';
    sse_line(p, p->line.data, p->line.len);
    tsi_buf_reset(&p->line);
    at++;
    if (!cr) continue;
    if (at == n) {
      p->pending_cr = 1;
      return;
    }
    if (b[at] == '\n') at++;
  }
}
