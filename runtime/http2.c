// node's `Http2Session` binding, the one `lib/node/internal/http2/core.ts`
// builds `node:http2` on, over nghttp2.
//
// A session is nghttp2's state machine and nothing else: the socket is the
// TypeScript side's, which hands every chunk it reads to `receive` and writes
// whatever `send` answers. That is the shape node's own binding has under a
// `JSStreamSocket`, and it keeps the TLS socket, the plain one and a test's
// `Duplex` one path.
//
// What nghttp2 reports while it reads goes to three functions handed over on
// each call rather than kept, so the handle holds no function and the session
// object that owns it is no cycle: `onHeaders(id, category, flags, list)` for
// a header block, `onData(id, bytes)` for a DATA frame's payload, and
// `onEvent(type, id, code, bytes)` for the rest. `send(onEvent)` hears the
// writes nghttp2 has taken whole, by the number each was queued under.
//
// A stream's outgoing body is a queue of buffers nghttp2 pulls from when the
// flow-control windows allow, so a write never copies and never waits on a
// window the program can see. Trailers wait for the queue to drain.
#include "rt.h"
#include "buffer.h"
#include "collections.h"
#include "except.h"
#include "text.h"

#include <nghttp2/nghttp2.h>

#include <stdio.h>
#include <stdlib.h>
#include <string.h>

enum {
  H2E_STREAM_END = 1,
  H2E_STREAM_CLOSE = 2,
  H2E_SETTINGS = 3,
  H2E_SETTINGS_ACK = 4,
  H2E_PING = 5,
  H2E_PING_ACK = 6,
  H2E_GOAWAY = 7,
  H2E_RST_STREAM = 8,
  H2E_FRAME_ERROR = 9,
  H2E_WRITE_DONE = 10,
  H2E_WANT_TRAILERS = 11,
  H2E_PRIORITY = 12,
  // A client's ALTSVC, its origin and field as one buffer split at the
  // first NUL, and its ORIGIN frame, the origins each followed by a NUL.
  H2E_ALTSVC = 13,
  H2E_ORIGIN = 14,
};

typedef struct H2Chunk {
  struct H2Chunk *next;
  TsArray *bytes;
  int64_t off;
  double seq;
} H2Chunk;

typedef struct H2Stream {
  struct H2Stream *next;
  int32_t id;
  H2Chunk *head, *tail;
  // The program has ended its side, so an empty queue is the end of the body
  // rather than a pause in it.
  int32_t ended;
  // nghttp2 was told there is nothing yet, and has to be told when there is.
  int32_t deferred;
  // Whether the body ends with a trailer block rather than END_STREAM on its
  // last DATA frame, which `waitForTrailers` asks for.
  int32_t trailers;
  // The header block being read, a name and a value at a time.
  TsArray *block;
} H2Stream;

typedef struct TsHttp2Session {
  int32_t rc;
  int32_t kind;
  nghttp2_session *ng;
  int32_t server;
  H2Stream *streams;
  // The functions of the call in progress, which nghttp2's callbacks reach.
  void *on_headers, *on_data, *on_event;
  // What `send` has gathered, and the writes taken whole while it ran.
  TsArray *done;
} TsHttp2Session;

static void h2_free_stream(H2Stream *s) {
  for (H2Chunk *c = s->head; c;) {
    H2Chunk *n = c->next;
    ts_array_drop(c->bytes);
    free(c);
    c = n;
  }
  if (s->block) ts_array_drop(s->block);
  free(s);
}

// A count of `TS_RC_PERSISTENT` is a value no count owns, which is what the
// emitter's `null` for this type is.
void ts_http2_session_dup(void *p) {
  TsHttp2Session *h = p;
  if (h && h->rc != TS_RC_PERSISTENT) h->rc++;
}

void ts_http2_session_drop(void *p) {
  TsHttp2Session *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
  if (--h->rc > 0) return;
  if (h->ng) nghttp2_session_del(h->ng);
  for (H2Stream *s = h->streams; s;) {
    H2Stream *n = s->next;
    h2_free_stream(s);
    s = n;
  }
  if (h->done) ts_array_drop(h->done);
  ts_free(h, (int64_t)sizeof(TsHttp2Session));
}

TS_ELEM_OPS(ts_elem_http2_session, void, ts_http2_session_dup, ts_http2_session_drop);

static H2Stream *h2_stream(TsHttp2Session *h, int32_t id, int make) {
  for (H2Stream *s = h->streams; s; s = s->next) {
    if (s->id == id) return s;
  }
  if (!make) return NULL;
  H2Stream *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory opening an HTTP/2 stream");
  s->id = id;
  s->next = h->streams;
  h->streams = s;
  return s;
}

static void h2_forget(TsHttp2Session *h, int32_t id) {
  for (H2Stream **at = &h->streams; *at; at = &(*at)->next) {
    if ((*at)->id == id) {
      H2Stream *s = *at;
      *at = s->next;
      h2_free_stream(s);
      return;
    }
  }
}

static void h2_event(TsHttp2Session *h, double type, double id, double code, const uint8_t *p, size_t n) {
  if (!h->on_event) return;
  TsArray *bytes = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(bytes->data, p, n);
  const TsClosureRef *f = h->on_event;
  ((void (*)(void *, double, double, double, void *, int64_t))f->code)(f->env, type, id, code, bytes, 4);
  ts_array_drop(bytes);
}

static TsString *h2_latin1(const uint8_t *p, size_t n) {
  TsArray *bytes = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(bytes->data, p, n);
  TsString *s = ts_buf_to_str(bytes, ts_str_new_lit("latin1"), 0, (double)n);
  ts_array_drop(bytes);
  return s;
}

static int h2_begin_headers(nghttp2_session *ng, const nghttp2_frame *frame, void *user) {
  (void)ng;
  TsHttp2Session *h = user;
  if (frame->hd.type != NGHTTP2_HEADERS && frame->hd.type != NGHTTP2_PUSH_PROMISE) return 0;
  int32_t id = frame->hd.type == NGHTTP2_PUSH_PROMISE ? frame->push_promise.promised_stream_id : frame->hd.stream_id;
  H2Stream *s = h2_stream(h, id, 1);
  if (s->block) ts_array_drop(s->block);
  s->block = ts_array_new(TS_PTR, 0, &ts_elem_str);
  return 0;
}

static int h2_header(nghttp2_session *ng, const nghttp2_frame *frame, const uint8_t *name, size_t namelen,
                     const uint8_t *value, size_t valuelen, uint8_t flags, void *user) {
  (void)ng;
  (void)flags;
  TsHttp2Session *h = user;
  int32_t id = frame->hd.type == NGHTTP2_PUSH_PROMISE ? frame->push_promise.promised_stream_id : frame->hd.stream_id;
  H2Stream *s = h2_stream(h, id, 1);
  if (!s->block) s->block = ts_array_new(TS_PTR, 0, &ts_elem_str);
  ts_store_ptr(ts_array_push_slot(s->block), h2_latin1(name, namelen));
  ts_store_ptr(ts_array_push_slot(s->block), h2_latin1(value, valuelen));
  return 0;
}

static void h2_deliver_block(TsHttp2Session *h, int32_t id, int cat, int flags) {
  H2Stream *s = h2_stream(h, id, 1);
  TsArray *block = s->block ? s->block : ts_array_new(TS_PTR, 0, &ts_elem_str);
  s->block = NULL;
  if (h->on_headers) {
    const TsClosureRef *f = h->on_headers;
    ((void (*)(void *, double, double, double, void *, int64_t))f->code)(f->env, id, cat, flags, block, 4);
  }
  ts_array_drop(block);
}

static int h2_frame_recv(nghttp2_session *ng, const nghttp2_frame *frame, void *user) {
  (void)ng;
  TsHttp2Session *h = user;
  int32_t id = frame->hd.stream_id;
  switch (frame->hd.type) {
    // A header block's END_STREAM is in the flags `onHeaders` is handed, so
    // only a DATA frame's is an event of its own.
    case NGHTTP2_HEADERS:
      h2_deliver_block(h, id, (int)frame->headers.cat, frame->hd.flags);
      break;
    case NGHTTP2_PUSH_PROMISE:
      h2_deliver_block(h, frame->push_promise.promised_stream_id, NGHTTP2_HCAT_REQUEST, frame->hd.flags);
      break;
    case NGHTTP2_DATA:
      if (frame->hd.flags & NGHTTP2_FLAG_END_STREAM) h2_event(h, H2E_STREAM_END, id, 0, NULL, 0);
      break;
    case NGHTTP2_SETTINGS:
      h2_event(h, (frame->hd.flags & NGHTTP2_FLAG_ACK) ? H2E_SETTINGS_ACK : H2E_SETTINGS, 0, 0, NULL, 0);
      break;
    case NGHTTP2_PING:
      h2_event(h, (frame->hd.flags & NGHTTP2_FLAG_ACK) ? H2E_PING_ACK : H2E_PING, 0, 0,
               frame->ping.opaque_data, 8);
      break;
    case NGHTTP2_GOAWAY:
      h2_event(h, H2E_GOAWAY, frame->goaway.last_stream_id, frame->goaway.error_code,
               frame->goaway.opaque_data, frame->goaway.opaque_data_len);
      break;
    case NGHTTP2_RST_STREAM:
      h2_event(h, H2E_RST_STREAM, id, frame->rst_stream.error_code, NULL, 0);
      break;
    case NGHTTP2_PRIORITY:
      h2_event(h, H2E_PRIORITY, id, frame->priority.pri_spec.weight, NULL, 0);
      break;
    case NGHTTP2_ALTSVC: {
      const nghttp2_ext_altsvc *alt = frame->ext.payload;
      size_t n = alt->origin_len + 1 + alt->field_value_len;
      uint8_t *buf = malloc(n ? n : 1);
      if (!buf) trap("out of memory reading an ALTSVC frame");
      memcpy(buf, alt->origin, alt->origin_len);
      buf[alt->origin_len] = 0;
      memcpy(buf + alt->origin_len + 1, alt->field_value, alt->field_value_len);
      h2_event(h, H2E_ALTSVC, id, 0, buf, n);
      free(buf);
      break;
    }
    case NGHTTP2_ORIGIN: {
      const nghttp2_ext_origin *origin = frame->ext.payload;
      size_t n = 0;
      for (size_t i = 0; i < origin->nov; i++) n += origin->ov[i].origin_len + 1;
      uint8_t *buf = malloc(n ? n : 1);
      if (!buf) trap("out of memory reading an ORIGIN frame");
      size_t at = 0;
      for (size_t i = 0; i < origin->nov; i++) {
        memcpy(buf + at, origin->ov[i].origin, origin->ov[i].origin_len);
        at += origin->ov[i].origin_len;
        buf[at++] = 0;
      }
      h2_event(h, H2E_ORIGIN, 0, (double)origin->nov, buf, n);
      free(buf);
      break;
    }
    default:
      break;
  }
  return 0;
}

static int h2_data_chunk(nghttp2_session *ng, uint8_t flags, int32_t id, const uint8_t *data, size_t len, void *user) {
  (void)ng;
  (void)flags;
  TsHttp2Session *h = user;
  if (!h->on_data) return 0;
  TsArray *bytes = ts_array_new(1, (int64_t)len, NULL);
  memcpy(bytes->data, data, len);
  const TsClosureRef *f = h->on_data;
  ((void (*)(void *, double, void *, int64_t))f->code)(f->env, id, bytes, 2);
  ts_array_drop(bytes);
  return 0;
}

static int h2_stream_close(nghttp2_session *ng, int32_t id, uint32_t code, void *user) {
  (void)ng;
  TsHttp2Session *h = user;
  h2_event(h, H2E_STREAM_CLOSE, id, code, NULL, 0);
  h2_forget(h, id);
  return 0;
}

static int h2_not_send(nghttp2_session *ng, const nghttp2_frame *frame, int code, void *user) {
  (void)ng;
  TsHttp2Session *h = user;
  // node's `onFrameError(id, type, code)`, carried as the type in the code
  // slot's place and the library's error in the bytes.
  uint8_t why[4] = {(uint8_t)((uint32_t)code >> 24), (uint8_t)((uint32_t)code >> 16), (uint8_t)((uint32_t)code >> 8),
                    (uint8_t)code};
  h2_event(h, H2E_FRAME_ERROR, frame->hd.stream_id, frame->hd.type, why, 4);
  return 0;
}

// The body nghttp2 pulls: what the queue holds, up to what it asked for, and
// the end of the stream once the program has ended and the queue is empty.
static nghttp2_ssize h2_body(nghttp2_session *ng, int32_t id, uint8_t *buf, size_t length, uint32_t *flags,
                             nghttp2_data_source *src, void *user) {
  (void)ng;
  (void)src;
  TsHttp2Session *h = user;
  H2Stream *s = h2_stream(h, id, 0);
  if (!s) {
    *flags |= NGHTTP2_DATA_FLAG_EOF;
    return 0;
  }
  size_t wrote = 0;
  while (s->head && wrote < length) {
    H2Chunk *c = s->head;
    size_t left = (size_t)(c->bytes->len - c->off);
    size_t take = left < length - wrote ? left : length - wrote;
    memcpy(buf + wrote, c->bytes->data + c->off, take);
    wrote += take;
    c->off += (int64_t)take;
    if (c->off == c->bytes->len) {
      s->head = c->next;
      if (!s->head) s->tail = NULL;
      if (!h->done) h->done = ts_array_new(8, 0, NULL);
      double pair[2] = {(double)id, c->seq};
      memcpy(ts_array_push_slot(h->done), &pair[0], 8);
      memcpy(ts_array_push_slot(h->done), &pair[1], 8);
      ts_array_drop(c->bytes);
      free(c);
    }
  }
  if (!s->head && s->ended) {
    *flags |= NGHTTP2_DATA_FLAG_EOF;
    if (s->trailers) {
      *flags |= NGHTTP2_DATA_FLAG_NO_END_STREAM;
      h2_event(h, H2E_WANT_TRAILERS, id, 0, NULL, 0);
    }
    return (nghttp2_ssize)wrote;
  }
  if (wrote == 0) {
    s->deferred = 1;
    return NGHTTP2_ERR_DEFERRED;
  }
  return (nghttp2_ssize)wrote;
}

// `new Http2Session(type)`, with the one of node's options nghttp2 takes as
// an option rather than a setting: how many pushed streams a client holds.
TsHttp2Session *ts_http2_session_new(int32_t server, double max_reserved) {
  TsHttp2Session *h = ts_alloc((int64_t)sizeof(TsHttp2Session));
  memset(h, 0, sizeof *h);
  h->rc = 1;
  h->kind = TS_OBJ_HTTP2_SESSION;
  h->server = server;
  nghttp2_session_callbacks *cb;
  if (nghttp2_session_callbacks_new(&cb) != 0) trap("out of memory starting an HTTP/2 session");
  nghttp2_session_callbacks_set_on_begin_headers_callback(cb, h2_begin_headers);
  nghttp2_session_callbacks_set_on_header_callback(cb, h2_header);
  nghttp2_session_callbacks_set_on_frame_recv_callback(cb, h2_frame_recv);
  nghttp2_session_callbacks_set_on_data_chunk_recv_callback(cb, h2_data_chunk);
  nghttp2_session_callbacks_set_on_stream_close_callback(cb, h2_stream_close);
  nghttp2_session_callbacks_set_on_frame_not_send_callback(cb, h2_not_send);
  nghttp2_option *opt;
  if (nghttp2_option_new(&opt) != 0) trap("out of memory starting an HTTP/2 session");
  if (max_reserved > 0) nghttp2_option_set_max_reserved_remote_streams(opt, (uint32_t)max_reserved);
  // The two extension frames node reads, which nghttp2 drops unless told.
  if (!server) {
    nghttp2_option_set_builtin_recv_extension_type(opt, NGHTTP2_ALTSVC);
    nghttp2_option_set_builtin_recv_extension_type(opt, NGHTTP2_ORIGIN);
  }
  int r = server ? nghttp2_session_server_new2(&h->ng, cb, h, opt) : nghttp2_session_client_new2(&h->ng, cb, h, opt);
  nghttp2_option_del(opt);
  nghttp2_session_callbacks_del(cb);
  if (r != 0) trap("could not start an HTTP/2 session");
  return h;
}

// The bytes a read gave, through nghttp2, answering how many it took or
// nghttp2's negative error code.
double ts_http2_session_receive(TsHttp2Session *h, TsArray *bytes, void *on_headers, void *on_data, void *on_event) {
  if (!h->ng) return NGHTTP2_ERR_INVALID_STATE;
  h->on_headers = on_headers;
  h->on_data = on_data;
  h->on_event = on_event;
  ts_http2_session_dup(h);
  nghttp2_ssize n = nghttp2_session_mem_recv2(h->ng, (const uint8_t *)bytes->data, (size_t)bytes->len);
  h->on_headers = h->on_data = h->on_event = NULL;
  ts_http2_session_drop(h);
  return (double)n;
}

// Everything nghttp2 has to write, as one buffer, and the writes it took
// whole while gathering it. Empty when there is nothing to send.
TsArray *ts_http2_session_send(TsHttp2Session *h, void *on_event) {
  TsArray *out = ts_array_new(1, 0, NULL);
  if (!h->ng) return out;
  h->on_event = on_event;
  ts_http2_session_dup(h);
  for (;;) {
    const uint8_t *p = NULL;
    nghttp2_ssize n = nghttp2_session_mem_send2(h->ng, &p);
    if (n <= 0) break;
    int64_t at = out->len;
    tsi_array_reserve(out, at + n);
    memcpy(out->data + at, p, (size_t)n);
    out->len = at + n;
  }
  TsArray *done = h->done;
  h->done = NULL;
  if (done) {
    for (int64_t i = 0; i + 1 < done->len; i += 2) {
      double pair[2];
      memcpy(pair, done->data + i * 8, sizeof pair);
      h2_event(h, H2E_WRITE_DONE, pair[0], pair[1], NULL, 0);
    }
    ts_array_drop(done);
  }
  h->on_event = NULL;
  ts_http2_session_drop(h);
  return out;
}

int32_t ts_http2_session_want_read(TsHttp2Session *h) { return h->ng ? nghttp2_session_want_read(h->ng) : 0; }
int32_t ts_http2_session_want_write(TsHttp2Session *h) { return h->ng ? nghttp2_session_want_write(h->ng) : 0; }

// A flat list of names and values as nghttp2's pairs, latin1 as node writes
// them, held for the call: nghttp2 copies what it keeps.
typedef struct H2Fields {
  nghttp2_nv *nv;
  TsArray **held;
  size_t n;
} H2Fields;

static H2Fields h2_fields(TsArray *list, TsArray *sensitive) {
  H2Fields f = {0};
  size_t pairs = (size_t)(list->len / 2);
  f.nv = calloc(pairs ? pairs : 1, sizeof *f.nv);
  f.held = calloc(pairs ? pairs * 2 : 1, sizeof *f.held);
  if (!f.nv || !f.held) trap("out of memory writing HTTP/2 headers");
  TsString *latin1 = ts_str_new_lit("latin1");
  for (size_t i = 0; i < pairs; i++) {
    TsString *name = ts_load_ptr(list->data + (2 * i) * sizeof(void *));
    TsString *value = ts_load_ptr(list->data + (2 * i + 1) * sizeof(void *));
    TsArray *nb = ts_buf_from_str(name, latin1);
    TsArray *vb = ts_buf_from_str(value, latin1);
    f.held[2 * i] = nb;
    f.held[2 * i + 1] = vb;
    f.nv[i].name = (uint8_t *)nb->data;
    f.nv[i].namelen = (size_t)nb->len;
    f.nv[i].value = (uint8_t *)vb->data;
    f.nv[i].valuelen = (size_t)vb->len;
    f.nv[i].flags = NGHTTP2_NV_FLAG_NONE;
    if (sensitive) {
      for (int64_t k = 0; k < sensitive->len; k++) {
        TsString *s = ts_load_ptr(sensitive->data + k * (int64_t)sizeof(void *));
        if (ts_str_eq(s, name)) f.nv[i].flags = NGHTTP2_NV_FLAG_NO_INDEX;
      }
    }
  }
  ts_str_drop(latin1);
  f.n = pairs;
  return f;
}

static void h2_fields_free(H2Fields *f) {
  for (size_t i = 0; i < f->n * 2; i++) ts_array_drop(f->held[i]);
  free(f->held);
  free(f->nv);
}

static nghttp2_data_provider2 h2_provider(void) {
  nghttp2_data_provider2 p;
  p.source.ptr = NULL;
  p.read_callback = h2_body;
  return p;
}

// `session.request(headers, { endStream })`, answering the stream's id or
// nghttp2's negative error code.
double ts_http2_session_request(TsHttp2Session *h, TsArray *headers, TsArray *sensitive, int32_t end_stream,
                                int32_t want_trailers) {
  H2Fields f = h2_fields(headers, sensitive);
  nghttp2_data_provider2 p = h2_provider();
  int32_t id = nghttp2_submit_request2(h->ng, NULL, f.nv, f.n, end_stream ? NULL : &p, NULL);
  h2_fields_free(&f);
  if (id > 0 && !end_stream) h2_stream(h, id, 1)->trailers = want_trailers;
  return id;
}

// `stream.respond(headers, { endStream })`.
double ts_http2_session_respond(TsHttp2Session *h, double id, TsArray *headers, TsArray *sensitive,
                                int32_t end_stream, int32_t want_trailers) {
  H2Fields f = h2_fields(headers, sensitive);
  nghttp2_data_provider2 p = h2_provider();
  if (!end_stream) h2_stream(h, (int32_t)id, 1)->trailers = want_trailers;
  int r = nghttp2_submit_response2(h->ng, (int32_t)id, f.nv, f.n, end_stream ? NULL : &p);
  h2_fields_free(&f);
  return r;
}

// A header block that neither opens nor ends anything: a 1xx response, or
// the trailers `sendTrailers` writes.
double ts_http2_session_headers(TsHttp2Session *h, double id, TsArray *headers, TsArray *sensitive, int32_t end_stream) {
  H2Fields f = h2_fields(headers, sensitive);
  int r = nghttp2_submit_headers(h->ng, end_stream ? NGHTTP2_FLAG_END_STREAM : NGHTTP2_FLAG_NONE, (int32_t)id, NULL,
                                 f.nv, f.n, NULL);
  h2_fields_free(&f);
  return r;
}

// `pushStream`: the promised request's headers, answering the new stream's id.
double ts_http2_session_push(TsHttp2Session *h, double id, TsArray *headers, TsArray *sensitive) {
  H2Fields f = h2_fields(headers, sensitive);
  int32_t r = nghttp2_submit_push_promise(h->ng, NGHTTP2_FLAG_NONE, (int32_t)id, f.nv, f.n, NULL);
  h2_fields_free(&f);
  return r;
}

// A write to a stream's body, heard back under `seq` once nghttp2 has taken
// all of it.
double ts_http2_session_write(TsHttp2Session *h, double id, TsArray *bytes, double seq) {
  H2Stream *s = h2_stream(h, (int32_t)id, 1);
  H2Chunk *c = calloc(1, sizeof *c);
  if (!c) trap("out of memory writing to an HTTP/2 stream");
  ts_array_dup(bytes);
  c->bytes = bytes;
  c->seq = seq;
  if (s->tail) s->tail->next = c;
  else s->head = c;
  s->tail = c;
  if (s->deferred) {
    s->deferred = 0;
    return nghttp2_session_resume_data(h->ng, (int32_t)id);
  }
  return 0;
}

// The program's end of a stream's body.
double ts_http2_session_end(TsHttp2Session *h, double id) {
  H2Stream *s = h2_stream(h, (int32_t)id, 1);
  s->ended = 1;
  if (s->deferred) {
    s->deferred = 0;
    return nghttp2_session_resume_data(h->ng, (int32_t)id);
  }
  return 0;
}

double ts_http2_session_rst(TsHttp2Session *h, double id, double code) {
  return nghttp2_submit_rst_stream(h->ng, NGHTTP2_FLAG_NONE, (int32_t)id, (uint32_t)code);
}

double ts_http2_session_goaway(TsHttp2Session *h, double code, double last_id, TsArray *data) {
  int32_t last = last_id < 0 ? nghttp2_session_get_last_proc_stream_id(h->ng) : (int32_t)last_id;
  return nghttp2_submit_goaway(h->ng, NGHTTP2_FLAG_NONE, last, (uint32_t)code, (const uint8_t *)data->data,
                               (size_t)data->len);
}

// `altsvc(alt, originOrStream)`: on stream 0 with an origin, or on a stream
// with none.
double ts_http2_session_altsvc(TsHttp2Session *h, double stream, TsString *origin, TsString *alt) {
  return nghttp2_submit_altsvc(h->ng, NGHTTP2_FLAG_NONE, (int32_t)stream, (const uint8_t *)tsi_bytes(origin),
                               (size_t)origin->len, (const uint8_t *)tsi_bytes(alt), (size_t)alt->len);
}

// `origin(...origins)`, each already serialised as its origin.
double ts_http2_session_origin(TsHttp2Session *h, TsArray *origins) {
  size_t n = (size_t)origins->len;
  size_t total = 0;
  for (size_t i = 0; i < n; i++) {
    TsString *o;
    memcpy(&o, origins->data + i * sizeof o, sizeof o);
    total += (size_t)o->len;
  }
  // nghttp2 copies what it is handed, so one buffer of the bytes serves every
  // entry for the length of the call.
  nghttp2_origin_entry *ov = calloc(n ? n : 1, sizeof *ov);
  uint8_t *bytes = malloc(total ? total : 1);
  if (!ov || !bytes) trap("out of memory writing an ORIGIN frame");
  size_t at = 0;
  for (size_t i = 0; i < n; i++) {
    TsString *o;
    memcpy(&o, origins->data + i * sizeof o, sizeof o);
    memcpy(bytes + at, tsi_bytes(o), (size_t)o->len);
    ov[i].origin = bytes + at;
    ov[i].origin_len = (size_t)o->len;
    at += (size_t)o->len;
  }
  int r = nghttp2_submit_origin(h->ng, NGHTTP2_FLAG_NONE, ov, n);
  free(bytes);
  free(ov);
  return r;
}

double ts_http2_session_ping(TsHttp2Session *h, TsArray *payload) {
  uint8_t opaque[8] = {0};
  memcpy(opaque, payload->data, payload->len < 8 ? (size_t)payload->len : 8);
  return nghttp2_submit_ping(h->ng, NGHTTP2_FLAG_NONE, opaque);
}

// `settings(...)`, as the ids and values in turn.
double ts_http2_session_settings(TsHttp2Session *h, TsArray *pairs) {
  size_t n = (size_t)(pairs->len / 2);
  nghttp2_settings_entry *iv = calloc(n ? n : 1, sizeof *iv);
  if (!iv) trap("out of memory writing HTTP/2 settings");
  for (size_t i = 0; i < n; i++) {
    double pair[2];
    memcpy(pair, pairs->data + (2 * i) * 8, sizeof pair);
    iv[i].settings_id = (int32_t)pair[0];
    iv[i].value = (uint32_t)pair[1];
  }
  int r = nghttp2_submit_settings(h->ng, NGHTTP2_FLAG_NONE, iv, n);
  free(iv);
  return r;
}

// One of the settings in force, this side's or the peer's, by its id.
double ts_http2_session_local_setting(TsHttp2Session *h, double id) {
  return h->ng ? nghttp2_session_get_local_settings(h->ng, (nghttp2_settings_id)id) : 0;
}

double ts_http2_session_remote_setting(TsHttp2Session *h, double id) {
  return h->ng ? nghttp2_session_get_remote_settings(h->ng, (nghttp2_settings_id)id) : 0;
}

// `session.state`'s numbers, by position in node's own order.
double ts_http2_session_state(TsHttp2Session *h, double which) {
  nghttp2_session *ng = h->ng;
  if (!ng) return 0;
  switch ((int)which) {
    case 0: return nghttp2_session_get_effective_local_window_size(ng);
    case 1: return nghttp2_session_get_effective_recv_data_length(ng);
    case 2: return nghttp2_session_get_next_stream_id(ng);
    case 3: return nghttp2_session_get_local_window_size(ng);
    case 4: return nghttp2_session_get_last_proc_stream_id(ng);
    case 5: return nghttp2_session_get_remote_window_size(ng);
    case 6: return (double)nghttp2_session_get_outbound_queue_size(ng);
    case 7: return (double)nghttp2_session_get_hd_deflate_dynamic_table_size(ng);
    case 8: return (double)nghttp2_session_get_hd_inflate_dynamic_table_size(ng);
    default: return 0;
  }
}

// `stream.state`'s numbers, the same way.
double ts_http2_session_stream_state(TsHttp2Session *h, double id, double which) {
  nghttp2_session *ng = h->ng;
  if (!ng) return 0;
  nghttp2_stream *s = nghttp2_session_find_stream(ng, (int32_t)id);
  switch ((int)which) {
    case 0: return s ? nghttp2_stream_get_state(s) : NGHTTP2_STREAM_STATE_CLOSED;
    case 1: return nghttp2_session_get_stream_effective_local_window_size(ng, (int32_t)id);
    case 2: return nghttp2_session_get_stream_local_window_size(ng, (int32_t)id);
    case 3: return nghttp2_session_get_stream_remote_window_size(ng, (int32_t)id);
    case 4: return s ? nghttp2_stream_get_weight(s) : 16;
    case 5: return s ? nghttp2_stream_get_sum_dependency_weight(s) : 0;
    default: return 0;
  }
}

double ts_http2_session_set_local_window(TsHttp2Session *h, double size) {
  return nghttp2_session_set_local_window_size(h->ng, NGHTTP2_FLAG_NONE, 0, (int32_t)size);
}

// What nghttp2 calls an error code, as its own sentence.
TsString *ts_http2_strerror(double code) { return ts_str_new_lit(nghttp2_strerror((int)code)); }

// The session over, and every stream it held with it.
void ts_http2_session_destroy(TsHttp2Session *h) {
  if (h->ng) {
    nghttp2_session_del(h->ng);
    h->ng = NULL;
  }
  for (H2Stream *s = h->streams; s;) {
    H2Stream *n = s->next;
    h2_free_stream(s);
    s = n;
  }
  h->streams = NULL;
}
