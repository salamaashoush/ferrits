// node's QUIC binding, the one `lib/node/quic.ts` builds `node:quic` on: an
// endpoint is a UDP socket and the sessions it carries, a session is
// ngtcp2's connection under BoringSSL's QUIC TLS, and a session whose ALPN is
// `h3` carries nghttp3 over its streams, so HTTP/3's framing and QPACK are
// the library's and the program sees header blocks and bodies.
//
// The program hears a session through three functions it registers once,
// released when the session closes: `onEvent(type, id, code, bytes)`,
// `onData(id, bytes, fin)` and `onHeaders(id, kind, list)`. A stream is its
// id, as nghttp2's are under `node:http2`.
//
// Writes are queued per stream and kept until the peer acknowledges them,
// because QUIC may send any byte again; the program hears each by the number
// it was queued under once it has been handed to the connection whole.
#include "rt.h"
#include "addr.h"
#include "async.h"
#include "buffer.h"
#include "collections.h"
#include "except.h"
#include "quic.h"
#include "text.h"

#include <ngtcp2/ngtcp2.h>
#include <ngtcp2/ngtcp2_crypto.h>
#include <ngtcp2/ngtcp2_crypto_boringssl.h>
#include <nghttp3/nghttp3.h>

#include <openssl/err.h>
#include <openssl/rand.h>
#include <openssl/ssl.h>

#include <errno.h>
#include <fcntl.h>
#include <stdio.h>
#include <stdlib.h>
#include <string.h>
#include <sys/socket.h>
#include <time.h>
#include <unistd.h>

const char *tsi_tls_identity(SSL_CTX *ctx, TsString *cert, TsString *key);
int tsi_tls_roots(SSL_CTX *ctx, TsString *ca);

enum {
  QE_HANDSHAKE = 1,
  QE_STREAM_OPEN = 2,
  QE_STREAM_CLOSE = 3,
  QE_STREAM_RESET = 4,
  QE_SESSION_CLOSE = 5,
  QE_WRITE_DONE = 6,
  QE_STOP_SENDING = 7,
  QE_ERROR = 8,
};

enum { QH_INITIAL = 1, QH_TRAILERS = 2, QH_INFO = 3 };

typedef struct QChunk {
  struct QChunk *next;
  TsArray *bytes;
  // Handed to the connection, and acknowledged by the peer: a chunk goes
  // once the second reaches its length.
  int64_t sent;
  int64_t acked;
  double seq;
  int32_t told;
} QChunk;

typedef struct QStream {
  struct QStream *next;
  int64_t id;
  QChunk *head, *tail;
  int32_t ended;
  int32_t fin_sent;
  int32_t deferred;
  // The peer's window is full, so the stream waits for it to move.
  int32_t blocked;
} QStream;

typedef struct QCid {
  struct QCid *next;
  uint8_t data[NGTCP2_MAX_CIDLEN];
  size_t len;
  struct TsQuicSession *session;
} QCid;

typedef struct TsQuicEndpoint {
  int32_t rc;
  int32_t kind;
  int fd;
  int mask;
  int32_t held;
  int32_t unrefed;
  int32_t closed;
  TsSockAddr local;
  socklen_t local_len;
  SSL_CTX *server_ctx;
  unsigned char alpn[256];
  size_t alpn_len;
  void *on_session;
  struct TsQuicSession *sessions;
  QCid *cids;
} TsQuicEndpoint;

typedef struct TsQuicSession {
  int32_t rc;
  int32_t kind;
  TsQuicEndpoint *ep;
  struct TsQuicSession *next;
  ngtcp2_conn *conn;
  SSL *ssl;
  SSL_CTX *own_ctx;
  ngtcp2_crypto_conn_ref ref;
  int32_t server;
  TsSockAddr remote;
  socklen_t remote_len;
  nghttp3_conn *h3;
  int32_t is_h3;
  QStream *streams;
  TsPromise *timer;
  ngtcp2_ccerr error;
  int32_t closed;
  int32_t handshake;
  int32_t told_close;
  // Inside ngtcp2, which may not be re-entered: a write or a close the
  // program asks for from one of its callbacks waits until it returns.
  int32_t busy;
  int32_t write_pending;
  int32_t finish_pending;
  uint64_t finish_code;
  void *on_event, *on_data, *on_headers;
  // The header block nghttp3 is handing over, a name and a value in turn.
  TsArray *block;
  char alpn[64];
} TsQuicSession;

static void qs_write(TsQuicSession *s);
static void qs_arm(TsQuicSession *s);
static void qs_finish(TsQuicSession *s, uint64_t code);

static uint64_t q_now(void) {
  struct timespec tp;
  clock_gettime(CLOCK_MONOTONIC, &tp);
  return (uint64_t)tp.tv_sec * NGTCP2_SECONDS + (uint64_t)tp.tv_nsec;
}

static void q_set(void **slot, void *closure) {
  if (closure) ts_obj_dup(closure);
  if (*slot) ts_closure_drop(*slot);
  *slot = closure;
}

// ------------------------------------------------------------- the counts

void ts_quic_session_dup(void *p) {
  TsQuicSession *s = p;
  if (s && s->rc != TS_RC_PERSISTENT) s->rc++;
}

static void qs_free_streams(TsQuicSession *s) {
  for (QStream *st = s->streams; st;) {
    QStream *n = st->next;
    for (QChunk *c = st->head; c;) {
      QChunk *cn = c->next;
      ts_array_drop(c->bytes);
      free(c);
      c = cn;
    }
    free(st);
    st = n;
  }
  s->streams = NULL;
}

static void qs_release(TsQuicSession *s) {
  q_set(&s->on_event, NULL);
  q_set(&s->on_data, NULL);
  q_set(&s->on_headers, NULL);
  if (s->timer) {
    tsi_timer_cancel(s->timer);
    ts_promise_drop(s->timer);
    s->timer = NULL;
  }
  if (s->h3) {
    nghttp3_conn_del(s->h3);
    s->h3 = NULL;
  }
  if (s->conn) {
    ngtcp2_conn_del(s->conn);
    s->conn = NULL;
  }
  if (s->ssl) {
    SSL_free(s->ssl);
    s->ssl = NULL;
  }
  if (s->own_ctx) {
    SSL_CTX_free(s->own_ctx);
    s->own_ctx = NULL;
  }
  if (s->block) {
    ts_array_drop(s->block);
    s->block = NULL;
  }
  qs_free_streams(s);
}

void ts_quic_session_drop(void *p) {
  TsQuicSession *s = p;
  if (!s || s->rc == TS_RC_PERSISTENT) return;
  if (--s->rc > 0) return;
  qs_release(s);
  ts_free(s, (int64_t)sizeof(TsQuicSession));
}

TS_ELEM_OPS(ts_elem_quic_session, void, ts_quic_session_dup, ts_quic_session_drop);

static void qe_sync(TsQuicEndpoint *e);

void ts_quic_endpoint_dup(void *p) {
  TsQuicEndpoint *e = p;
  if (e && e->rc != TS_RC_PERSISTENT) e->rc++;
}

void ts_quic_endpoint_drop(void *p) {
  TsQuicEndpoint *e = p;
  if (!e || e->rc == TS_RC_PERSISTENT) return;
  if (--e->rc > 0) return;
  if (e->fd >= 0) close(e->fd);
  if (e->server_ctx) SSL_CTX_free(e->server_ctx);
  q_set(&e->on_session, NULL);
  for (QCid *c = e->cids; c;) {
    QCid *n = c->next;
    free(c);
    c = n;
  }
  ts_free(e, (int64_t)sizeof(TsQuicEndpoint));
}

TS_ELEM_OPS(ts_elem_quic_endpoint, void, ts_quic_endpoint_dup, ts_quic_endpoint_drop);

// ------------------------------------------------------------ the program

static void qs_event(TsQuicSession *s, double type, double id, double code, const char *text) {
  if (!s->on_event) return;
  size_t n = text ? strlen(text) : 0;
  TsArray *bytes = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(bytes->data, text, n);
  void *f = s->on_event;
  ts_obj_dup(f);
  const TsClosureRef *c = f;
  ((void (*)(void *, double, double, double, void *, int64_t))c->code)(c->env, type, id, code, bytes, 4);
  ts_closure_drop(f);
  ts_array_drop(bytes);
}

static void qs_data(TsQuicSession *s, int64_t id, const uint8_t *p, size_t n, int fin) {
  if (!s->on_data) return;
  TsArray *bytes = ts_array_new(1, (int64_t)n, NULL);
  if (n) memcpy(bytes->data, p, n);
  void *f = s->on_data;
  ts_obj_dup(f);
  const TsClosureRef *c = f;
  ((void (*)(void *, double, void *, int32_t, int64_t))c->code)(c->env, (double)id, bytes, fin, 3);
  ts_closure_drop(f);
  ts_array_drop(bytes);
}

// ------------------------------------------------------------- the streams

static QStream *qs_stream(TsQuicSession *s, int64_t id, int make) {
  for (QStream *st = s->streams; st; st = st->next) {
    if (st->id == id) return st;
  }
  if (!make) return NULL;
  QStream *st = calloc(1, sizeof *st);
  if (!st) trap("out of memory opening a QUIC stream");
  st->id = id;
  st->next = s->streams;
  s->streams = st;
  return st;
}

static void qs_forget(TsQuicSession *s, int64_t id) {
  for (QStream **at = &s->streams; *at; at = &(*at)->next) {
    if ((*at)->id == id) {
      QStream *st = *at;
      *at = st->next;
      for (QChunk *c = st->head; c;) {
        QChunk *n = c->next;
        ts_array_drop(c->bytes);
        free(c);
        c = n;
      }
      free(st);
      return;
    }
  }
}

// What the peer has acknowledged, from the front of the queue: whole chunks
// go, and the program has heard each already when it was handed over.
static void qs_acked(QStream *st, uint64_t n) {
  while (n > 0 && st->head) {
    QChunk *c = st->head;
    int64_t left = c->bytes->len - c->acked;
    int64_t take = (int64_t)n < left ? (int64_t)n : left;
    c->acked += take;
    n -= (uint64_t)take;
    if (c->acked < c->bytes->len) break;
    st->head = c->next;
    if (!st->head) st->tail = NULL;
    ts_array_drop(c->bytes);
    free(c);
  }
}

// The writes the connection has taken all of, told once each.
static void qs_tell_written(TsQuicSession *s) {
  for (QStream *st = s->streams; st; st = st->next) {
    for (QChunk *c = st->head; c; c = c->next) {
      if (!c->told && c->sent == c->bytes->len) {
        c->told = 1;
        qs_event(s, QE_WRITE_DONE, (double)st->id, c->seq, NULL);
      }
    }
  }
}

// ------------------------------------------------------------- HTTP/3

static int h3_begin_headers(nghttp3_conn *h3, int64_t id, void *user, void *stream_user) {
  (void)h3;
  (void)id;
  (void)stream_user;
  TsQuicSession *s = user;
  if (s->block) ts_array_drop(s->block);
  s->block = ts_array_new(TS_PTR, 0, &ts_elem_str);
  return 0;
}

static int h3_recv_header(nghttp3_conn *h3, int64_t id, int32_t token, nghttp3_rcbuf *name, nghttp3_rcbuf *value,
                          uint8_t flags, void *user, void *stream_user) {
  (void)h3;
  (void)id;
  (void)token;
  (void)flags;
  (void)stream_user;
  TsQuicSession *s = user;
  if (!s->block) s->block = ts_array_new(TS_PTR, 0, &ts_elem_str);
  nghttp3_vec n = nghttp3_rcbuf_get_buf(name);
  nghttp3_vec v = nghttp3_rcbuf_get_buf(value);
  ts_store_ptr(ts_array_push_slot(s->block), tsi_latin1_str(n.base, n.len));
  ts_store_ptr(ts_array_push_slot(s->block), tsi_latin1_str(v.base, v.len));
  return 0;
}

static void h3_deliver(TsQuicSession *s, int64_t id, int kind, int fin) {
  TsArray *block = s->block ? s->block : ts_array_new(TS_PTR, 0, &ts_elem_str);
  s->block = NULL;
  if (s->on_headers) {
    void *f = s->on_headers;
    ts_obj_dup(f);
    const TsClosureRef *c = f;
    ((void (*)(void *, double, double, void *, int32_t, int64_t))c->code)(c->env, (double)id, kind, block, fin, 4);
    ts_closure_drop(f);
  }
  ts_array_drop(block);
}

static int h3_end_headers(nghttp3_conn *h3, int64_t id, int fin, void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  h3_deliver(user, id, QH_INITIAL, fin);
  return 0;
}

static int h3_end_trailers(nghttp3_conn *h3, int64_t id, int fin, void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  h3_deliver(user, id, QH_TRAILERS, fin);
  return 0;
}

static int h3_recv_data(nghttp3_conn *h3, int64_t id, const uint8_t *data, size_t len, void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  TsQuicSession *s = user;
  qs_data(s, id, data, len, 0);
  ngtcp2_conn_extend_max_stream_offset(s->conn, id, len);
  ngtcp2_conn_extend_max_offset(s->conn, len);
  return 0;
}

static int h3_deferred_consume(nghttp3_conn *h3, int64_t id, size_t consumed, void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  TsQuicSession *s = user;
  ngtcp2_conn_extend_max_stream_offset(s->conn, id, consumed);
  ngtcp2_conn_extend_max_offset(s->conn, consumed);
  return 0;
}

static int h3_end_stream(nghttp3_conn *h3, int64_t id, void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  qs_data(user, id, NULL, 0, 1);
  return 0;
}

static int h3_acked(nghttp3_conn *h3, int64_t id, uint64_t n, void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  QStream *st = qs_stream(user, id, 0);
  if (st) qs_acked(st, n);
  return 0;
}

static int h3_stream_close(nghttp3_conn *h3, int64_t id, uint64_t code, void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  TsQuicSession *s = user;
  qs_event(s, QE_STREAM_CLOSE, (double)id, (double)code, NULL);
  qs_forget(s, id);
  return 0;
}

static int h3_stop_sending(nghttp3_conn *h3, int64_t id, uint64_t code, void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  TsQuicSession *s = user;
  ngtcp2_conn_shutdown_stream_read(s->conn, 0, id, code);
  return 0;
}

static int h3_reset_stream(nghttp3_conn *h3, int64_t id, uint64_t code, void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  TsQuicSession *s = user;
  ngtcp2_conn_shutdown_stream_write(s->conn, 0, id, code);
  return 0;
}

// A body nghttp3 pulls: the queue's unsent bytes, the end once the program
// has ended, and a pause until it writes again otherwise.
static nghttp3_ssize h3_read_body(nghttp3_conn *h3, int64_t id, nghttp3_vec *vec, size_t veccnt, uint32_t *flags,
                                  void *user, void *stream_user) {
  (void)h3;
  (void)stream_user;
  TsQuicSession *s = user;
  QStream *st = qs_stream(s, id, 1);
  size_t n = 0;
  for (QChunk *c = st->head; c && n < veccnt; c = c->next) {
    if (c->sent == c->bytes->len) continue;
    vec[n].base = (uint8_t *)c->bytes->data + c->sent;
    vec[n].len = (size_t)(c->bytes->len - c->sent);
    c->sent = c->bytes->len;
    n++;
  }
  if (n == 0 && !st->ended) {
    st->deferred = 1;
    return NGHTTP3_ERR_WOULDBLOCK;
  }
  int more = 0;
  for (QChunk *c = st->head; c; c = c->next) {
    if (c->sent < c->bytes->len) more = 1;
  }
  if (st->ended && !more) *flags |= NGHTTP3_DATA_FLAG_EOF;
  return (nghttp3_ssize)n;
}

static int qs_h3_start(TsQuicSession *s) {
  nghttp3_callbacks cb;
  memset(&cb, 0, sizeof cb);
  cb.acked_stream_data = h3_acked;
  cb.stream_close = h3_stream_close;
  cb.recv_data = h3_recv_data;
  cb.deferred_consume = h3_deferred_consume;
  cb.begin_headers = h3_begin_headers;
  cb.recv_header = h3_recv_header;
  cb.end_headers = h3_end_headers;
  cb.begin_trailers = h3_begin_headers;
  cb.recv_trailer = h3_recv_header;
  cb.end_trailers = h3_end_trailers;
  cb.stop_sending = h3_stop_sending;
  cb.end_stream = h3_end_stream;
  cb.reset_stream = h3_reset_stream;
  nghttp3_settings settings;
  nghttp3_settings_default(&settings);
  int r = s->server ? nghttp3_conn_server_new(&s->h3, &cb, &settings, NULL, s)
                    : nghttp3_conn_client_new(&s->h3, &cb, &settings, NULL, s);
  if (r != 0) return r;
  if (s->server) {
    const ngtcp2_transport_params *params = ngtcp2_conn_get_local_transport_params(s->conn);
    nghttp3_conn_set_max_client_streams_bidi(s->h3, params->initial_max_streams_bidi);
  }
  int64_t ctrl, enc, dec;
  if (ngtcp2_conn_open_uni_stream(s->conn, &ctrl, NULL) != 0) return -1;
  if (nghttp3_conn_bind_control_stream(s->h3, ctrl) != 0) return -1;
  if (ngtcp2_conn_open_uni_stream(s->conn, &enc, NULL) != 0) return -1;
  if (ngtcp2_conn_open_uni_stream(s->conn, &dec, NULL) != 0) return -1;
  if (nghttp3_conn_bind_qpack_streams(s->h3, enc, dec) != 0) return -1;
  return 0;
}

// ------------------------------------------------------------- ngtcp2

static ngtcp2_conn *q_get_conn(ngtcp2_crypto_conn_ref *ref) {
  TsQuicSession *s = ref->user_data;
  return s->conn;
}

static void q_rand(uint8_t *dest, size_t len, const ngtcp2_rand_ctx *ctx) {
  (void)ctx;
  RAND_bytes(dest, len);
}

static void qe_add_cid(TsQuicEndpoint *e, const uint8_t *data, size_t len, TsQuicSession *s) {
  QCid *c = calloc(1, sizeof *c);
  if (!c) trap("out of memory naming a QUIC connection");
  memcpy(c->data, data, len);
  c->len = len;
  c->session = s;
  c->next = e->cids;
  e->cids = c;
}

static void qe_remove_cid(TsQuicEndpoint *e, const uint8_t *data, size_t len) {
  for (QCid **at = &e->cids; *at; at = &(*at)->next) {
    if ((*at)->len == len && memcmp((*at)->data, data, len) == 0) {
      QCid *c = *at;
      *at = c->next;
      free(c);
      return;
    }
  }
}

static int qe_forget_session(TsQuicEndpoint *e, TsQuicSession *s) {
  for (QCid **at = &e->cids; *at;) {
    if ((*at)->session == s) {
      QCid *c = *at;
      *at = c->next;
      free(c);
    } else {
      at = &(*at)->next;
    }
  }
  for (TsQuicSession **at = &e->sessions; *at; at = &(*at)->next) {
    if (*at == s) {
      *at = s->next;
      s->next = NULL;
      return 1;
    }
  }
  return 0;
}

static TsQuicSession *qe_find(TsQuicEndpoint *e, const uint8_t *dcid, size_t len) {
  for (QCid *c = e->cids; c; c = c->next) {
    if (c->len == len && memcmp(c->data, dcid, len) == 0) return c->session;
  }
  return NULL;
}

static int q_new_cid(ngtcp2_conn *conn, ngtcp2_cid *cid, ngtcp2_stateless_reset_token *token, size_t cidlen,
                     void *user) {
  (void)conn;
  TsQuicSession *s = user;
  if (RAND_bytes(cid->data, cidlen) != 1) return NGTCP2_ERR_CALLBACK_FAILURE;
  cid->datalen = cidlen;
  if (RAND_bytes(token->data, sizeof token->data) != 1) return NGTCP2_ERR_CALLBACK_FAILURE;
  qe_add_cid(s->ep, cid->data, cid->datalen, s);
  return 0;
}

static int q_remove_cid(ngtcp2_conn *conn, const ngtcp2_cid *cid, void *user) {
  (void)conn;
  TsQuicSession *s = user;
  qe_remove_cid(s->ep, cid->data, cid->datalen);
  return 0;
}

static int q_handshake_completed(ngtcp2_conn *conn, void *user) {
  (void)conn;
  TsQuicSession *s = user;
  s->handshake = 1;
  const unsigned char *proto = NULL;
  unsigned plen = 0;
  SSL_get0_alpn_selected(s->ssl, &proto, &plen);
  if (plen && plen < sizeof s->alpn) {
    memcpy(s->alpn, proto, plen);
    s->alpn[plen] = 0;
  }
  s->is_h3 = strcmp(s->alpn, "h3") == 0;
  if (s->is_h3 && qs_h3_start(s) != 0) return NGTCP2_ERR_CALLBACK_FAILURE;
  qs_event(s, QE_HANDSHAKE, 0, 0, s->alpn);
  return 0;
}

static int q_recv_stream_data(ngtcp2_conn *conn, uint32_t flags, int64_t id, uint64_t offset, const uint8_t *data,
                              size_t len, void *user, void *stream_user) {
  (void)offset;
  (void)stream_user;
  TsQuicSession *s = user;
  int fin = (flags & NGTCP2_STREAM_DATA_FLAG_FIN) != 0;
  if (s->h3) {
    nghttp3_ssize n = nghttp3_conn_read_stream2(s->h3, id, data, len, fin, q_now());
    if (n < 0) {
      ngtcp2_ccerr_set_application_error(&s->error, nghttp3_err_infer_quic_app_error_code((int)n), NULL, 0);
      return NGTCP2_ERR_CALLBACK_FAILURE;
    }
    ngtcp2_conn_extend_max_stream_offset(conn, id, (uint64_t)n);
    ngtcp2_conn_extend_max_offset(conn, (uint64_t)n);
    return 0;
  }
  qs_data(s, id, data, len, fin);
  ngtcp2_conn_extend_max_stream_offset(conn, id, len);
  ngtcp2_conn_extend_max_offset(conn, len);
  return 0;
}

static int q_acked(ngtcp2_conn *conn, int64_t id, uint64_t offset, uint64_t len, void *user, void *stream_user) {
  (void)conn;
  (void)offset;
  (void)stream_user;
  TsQuicSession *s = user;
  if (s->h3) {
    if (nghttp3_conn_add_ack_offset(s->h3, id, len) != 0) return NGTCP2_ERR_CALLBACK_FAILURE;
    return 0;
  }
  QStream *st = qs_stream(s, id, 0);
  if (st) qs_acked(st, len);
  return 0;
}

static int q_stream_open(ngtcp2_conn *conn, int64_t id, void *user) {
  (void)conn;
  TsQuicSession *s = user;
  if (s->h3) return 0;
  qs_stream(s, id, 1);
  qs_event(s, QE_STREAM_OPEN, (double)id, 0, NULL);
  return 0;
}

static int q_stream_close(ngtcp2_conn *conn, uint32_t flags, int64_t id, uint64_t code, void *user,
                          void *stream_user) {
  (void)conn;
  (void)stream_user;
  TsQuicSession *s = user;
  if (!(flags & NGTCP2_STREAM_CLOSE_FLAG_APP_ERROR_CODE_SET)) code = s->h3 ? NGHTTP3_H3_NO_ERROR : 0;
  if (s->h3) {
    int r = nghttp3_conn_close_stream(s->h3, id, code);
    if (r != 0 && r != NGHTTP3_ERR_STREAM_NOT_FOUND) return NGTCP2_ERR_CALLBACK_FAILURE;
    if (r == 0) return 0;
  }
  qs_event(s, QE_STREAM_CLOSE, (double)id, (double)code, NULL);
  qs_forget(s, id);
  return 0;
}

static int q_stream_reset(ngtcp2_conn *conn, int64_t id, uint64_t final_size, uint64_t code, void *user,
                          void *stream_user) {
  (void)conn;
  (void)final_size;
  (void)stream_user;
  TsQuicSession *s = user;
  if (s->h3 && nghttp3_conn_shutdown_stream_read(s->h3, id) != 0) return NGTCP2_ERR_CALLBACK_FAILURE;
  qs_event(s, QE_STREAM_RESET, (double)id, (double)code, NULL);
  return 0;
}

static int q_stop_sending(ngtcp2_conn *conn, int64_t id, uint64_t code, void *user, void *stream_user) {
  (void)conn;
  (void)stream_user;
  TsQuicSession *s = user;
  if (s->h3 && nghttp3_conn_shutdown_stream_read(s->h3, id) != 0) return NGTCP2_ERR_CALLBACK_FAILURE;
  qs_event(s, QE_STOP_SENDING, (double)id, (double)code, NULL);
  return 0;
}

static int q_extend_max_stream_data(ngtcp2_conn *conn, int64_t id, uint64_t max, void *user, void *stream_user) {
  (void)conn;
  (void)max;
  (void)stream_user;
  TsQuicSession *s = user;
  if (s->h3 && nghttp3_conn_unblock_stream(s->h3, id) != 0) return NGTCP2_ERR_CALLBACK_FAILURE;
  QStream *st = qs_stream(s, id, 0);
  if (st) st->blocked = 0;
  return 0;
}

static int q_extend_max_remote_bidi(ngtcp2_conn *conn, uint64_t max, void *user) {
  (void)conn;
  TsQuicSession *s = user;
  if (s->h3) nghttp3_conn_set_max_client_streams_bidi(s->h3, max);
  return 0;
}

static void q_callbacks(ngtcp2_callbacks *cb, int server) {
  memset(cb, 0, sizeof *cb);
  if (server) cb->recv_client_initial = ngtcp2_crypto_recv_client_initial_cb;
  else {
    cb->client_initial = ngtcp2_crypto_client_initial_cb;
    cb->recv_retry = ngtcp2_crypto_recv_retry_cb;
  }
  cb->recv_crypto_data = ngtcp2_crypto_recv_crypto_data_cb;
  cb->encrypt = ngtcp2_crypto_encrypt_cb;
  cb->decrypt = ngtcp2_crypto_decrypt_cb;
  cb->hp_mask = ngtcp2_crypto_hp_mask_cb;
  cb->update_key = ngtcp2_crypto_update_key_cb;
  cb->delete_crypto_aead_ctx = ngtcp2_crypto_delete_crypto_aead_ctx_cb;
  cb->delete_crypto_cipher_ctx = ngtcp2_crypto_delete_crypto_cipher_ctx_cb;
  cb->get_path_challenge_data2 = ngtcp2_crypto_get_path_challenge_data2_cb;
  cb->version_negotiation = ngtcp2_crypto_version_negotiation_cb;
  cb->rand = q_rand;
  cb->get_new_connection_id2 = q_new_cid;
  cb->remove_connection_id = q_remove_cid;
  cb->handshake_completed = q_handshake_completed;
  cb->recv_stream_data = q_recv_stream_data;
  cb->acked_stream_data_offset = q_acked;
  cb->stream_open = q_stream_open;
  cb->stream_close = q_stream_close;
  cb->stream_reset = q_stream_reset;
  cb->stream_stop_sending = q_stop_sending;
  cb->extend_max_stream_data = q_extend_max_stream_data;
  cb->extend_max_remote_streams_bidi = q_extend_max_remote_bidi;
}

static void q_settings(ngtcp2_settings *settings, ngtcp2_transport_params *params) {
  ngtcp2_settings_default(settings);
  settings->initial_ts = q_now();
  ngtcp2_transport_params_default(params);
  params->initial_max_streams_uni = 100;
  params->initial_max_streams_bidi = 100;
  params->initial_max_stream_data_bidi_local = 256 * 1024;
  params->initial_max_stream_data_bidi_remote = 256 * 1024;
  params->initial_max_stream_data_uni = 256 * 1024;
  params->initial_max_data = 1024 * 1024;
  params->max_idle_timeout = 30 * NGTCP2_SECONDS;
}

// ------------------------------------------------------------- the socket

static void q_send(TsQuicEndpoint *e, const TsSockAddr *to, socklen_t tolen, const uint8_t *p, size_t n) {
  ssize_t w;
  do {
    w = sendto(e->fd, p, n, 0, &to->sa, tolen);
  } while (w < 0 && errno == EINTR);
}

static void qs_close_with(TsQuicSession *s) {
  if (!s->conn || s->closed) return;
  if (ngtcp2_conn_in_closing_period(s->conn) || ngtcp2_conn_in_draining_period(s->conn)) return;
  uint8_t buf[1452];
  ngtcp2_path_storage ps;
  ngtcp2_path_storage_zero(&ps);
  ngtcp2_pkt_info pi;
  ngtcp2_ssize n = ngtcp2_conn_write_connection_close(s->conn, &ps.path, &pi, buf, sizeof buf, &s->error, q_now());
  if (n > 0) q_send(s->ep, &s->remote, s->remote_len, buf, (size_t)n);
}

// What the connection has to send, until it has nothing: nghttp3's streams
// first where the session is HTTP/3, the program's own queues otherwise.
static void qs_write(TsQuicSession *s) {
  if (!s->conn || s->closed) return;
  if (s->busy) {
    s->write_pending = 1;
    return;
  }
  uint8_t buf[1452];
  ngtcp2_path_storage ps;
  ngtcp2_path_storage_zero(&ps);
  ngtcp2_pkt_info pi;
  uint64_t ts = q_now();
  for (int guard = 0; guard < 1024; guard++) {
    int64_t sid = -1;
    int fin = 0;
    nghttp3_vec vec[16];
    ngtcp2_vec *datav = NULL;
    size_t datavcnt = 0;
    ngtcp2_vec raw[16];
    QStream *raw_st = NULL;
    int64_t offered = 0;
    if (s->h3) {
      nghttp3_ssize n = nghttp3_conn_writev_stream(s->h3, &sid, &fin, vec, 16);
      if (n < 0) {
        ngtcp2_ccerr_set_application_error(&s->error, nghttp3_err_infer_quic_app_error_code((int)n), NULL, 0);
        qs_finish(s, 0);
        return;
      }
      datav = (ngtcp2_vec *)(void *)vec;
      datavcnt = (size_t)n;
    } else {
      for (QStream *st = s->streams; st && !raw_st; st = st->next) {
        if (st->fin_sent || st->blocked) continue;
        size_t k = 0, unsent = 0;
        offered = 0;
        for (QChunk *c = st->head; c; c = c->next) {
          if (c->sent == c->bytes->len) continue;
          unsent++;
          if (k == 16) continue;
          raw[k].base = (uint8_t *)c->bytes->data + c->sent;
          raw[k].len = (size_t)(c->bytes->len - c->sent);
          offered += c->bytes->len - c->sent;
          k++;
        }
        if (k > 0 || st->ended) {
          raw_st = st;
          sid = st->id;
          datav = raw;
          datavcnt = k;
          fin = st->ended && k == unsent;
        }
      }
    }
    uint32_t flags = NGTCP2_WRITE_STREAM_FLAG_MORE;
    if (fin) flags |= NGTCP2_WRITE_STREAM_FLAG_FIN;
    ngtcp2_ssize ndata = -1;
    ngtcp2_ssize n = ngtcp2_conn_writev_stream(s->conn, &ps.path, &pi, buf, sizeof buf, &ndata, flags, sid, datav,
                                               datavcnt, ts);
    if (n < 0) {
      if (n == NGTCP2_ERR_STREAM_DATA_BLOCKED) {
        if (s->h3) nghttp3_conn_block_stream(s->h3, sid);
        else if (raw_st) raw_st->blocked = 1;
        continue;
      }
      if (n == NGTCP2_ERR_STREAM_SHUT_WR) {
        if (s->h3) nghttp3_conn_shutdown_stream_write(s->h3, sid);
        else if (raw_st) raw_st->fin_sent = 1;
        continue;
      }
      if (n == NGTCP2_ERR_WRITE_MORE) {
        if (ndata >= 0 && sid >= 0) {
          if (s->h3) nghttp3_conn_add_write_offset(s->h3, sid, (size_t)ndata);
          else if (raw_st) {
            int64_t left = ndata;
            for (QChunk *c = raw_st->head; c && left > 0; c = c->next) {
              int64_t room = c->bytes->len - c->sent;
              int64_t take = left < room ? left : room;
              c->sent += take;
              left -= take;
            }
            if (fin && ndata == offered) raw_st->fin_sent = 1;
          }
        }
        continue;
      }
      ngtcp2_ccerr_set_liberr(&s->error, (int)n, NULL, 0);
      qs_finish(s, 0);
      return;
    }
    if (ndata >= 0 && sid >= 0) {
      if (s->h3) nghttp3_conn_add_write_offset(s->h3, sid, (size_t)ndata);
      else if (raw_st) {
        int64_t left = ndata;
        for (QChunk *c = raw_st->head; c && left > 0; c = c->next) {
          int64_t room = c->bytes->len - c->sent;
          int64_t take = left < room ? left : room;
          c->sent += take;
          left -= take;
        }
        if (fin && ndata == offered) raw_st->fin_sent = 1;
      }
    }
    if (n == 0) break;
    q_send(s->ep, &s->remote, s->remote_len, buf, (size_t)n);
  }
  qs_tell_written(s);
  qs_arm(s);
}

static void qs_timer_fired(void *p);

static void qs_timer_free(void *p) { ts_quic_session_drop(p); }

// ngtcp2's next deadline, as one timer the loop holds.
static void qs_arm(TsQuicSession *s) {
  if (!s->conn || s->closed) return;
  if (s->timer) {
    tsi_timer_cancel(s->timer);
    ts_promise_drop(s->timer);
    s->timer = NULL;
  }
  ngtcp2_tstamp expiry = ngtcp2_conn_get_expiry(s->conn);
  ngtcp2_tstamp now = q_now();
  double ms = expiry <= now ? 0 : (double)(expiry - now) / (double)NGTCP2_MILLISECONDS;
  if (expiry == UINT64_MAX) return;
  TsPromise *t = ts_timer(ms);
  s->timer = t;
  ts_quic_session_dup(s);
  tsi_promise_continue(t, qs_timer_fired, s, qs_timer_free);
}

static void qs_timer_fired(void *p) {
  TsQuicSession *s = p;
  if (!s->conn || s->closed) return;
  if (s->timer && tsi_promise_state(s->timer) != 1) return;
  int r = ngtcp2_conn_handle_expiry(s->conn, q_now());
  if (r != 0) {
    qs_finish(s, 0);
    return;
  }
  qs_write(s);
}

static int qe_forget_session(TsQuicEndpoint *e, TsQuicSession *s);

// The connection over: the program told once, the endpoint let go of it.
static void qs_finish(TsQuicSession *s, uint64_t code) {
  if (s->closed) return;
  if (s->busy) {
    s->finish_pending = 1;
    s->finish_code = code;
    return;
  }
  ts_quic_session_dup(s);
  qs_close_with(s);
  s->closed = 1;
  if (!s->told_close) {
    s->told_close = 1;
    uint64_t c = code ? code : s->error.error_code;
    qs_event(s, QE_SESSION_CLOSE, 0, (double)c, NULL);
  }
  TsQuicEndpoint *e = s->ep;
  if (e && qe_forget_session(e, s)) ts_quic_session_drop(s);
  qs_release(s);
  if (e) {
    if (!e->server_ctx && !e->sessions && !e->on_session) e->closed = 1;
    qe_sync(e);
  }
  ts_quic_session_drop(s);
}

// One datagram from the socket, to the session it names.
static void qs_read(TsQuicSession *s, const uint8_t *p, size_t n, TsSockAddr *from, socklen_t fromlen) {
  if (!s->conn || s->closed) return;
  ngtcp2_path path;
  path.local.addr = &s->ep->local.sa;
  path.local.addrlen = s->ep->local_len;
  path.remote.addr = &from->sa;
  path.remote.addrlen = fromlen;
  ngtcp2_pkt_info pi = {0};
  ts_quic_session_dup(s);
  s->busy = 1;
  int r = ngtcp2_conn_read_pkt(s->conn, &path, &pi, p, n, q_now());
  s->busy = 0;
  if (s->finish_pending) {
    s->finish_pending = 0;
    qs_finish(s, s->finish_code);
  } else if (r != 0) {
    if (r == NGTCP2_ERR_DRAINING || r == NGTCP2_ERR_CLOSING) {
      qs_finish(s, 0);
    } else {
      if (!s->error.error_code) {
        if (r == NGTCP2_ERR_CRYPTO) ngtcp2_ccerr_set_tls_alert(&s->error, ngtcp2_conn_get_tls_alert(s->conn), NULL, 0);
        else ngtcp2_ccerr_set_liberr(&s->error, r, NULL, 0);
      }
      if (!s->handshake) qs_event(s, QE_ERROR, 0, r, ngtcp2_strerror(r));
      qs_finish(s, 0);
    }
  } else {
    s->write_pending = 0;
    qs_write(s);
  }
  ts_quic_session_drop(s);
}

static int q_alpn_select(SSL *ssl, const unsigned char **out, unsigned char *outlen, const unsigned char *in,
                         unsigned inlen, void *arg) {
  (void)ssl;
  TsQuicEndpoint *e = arg;
  for (size_t i = 0; i < e->alpn_len; i += 1 + e->alpn[i]) {
    for (unsigned j = 0; j < inlen; j += 1 + in[j]) {
      if (in[j] == e->alpn[i] && j + 1 + in[j] <= inlen && memcmp(in + j + 1, e->alpn + i + 1, in[j]) == 0) {
        *out = in + j + 1;
        *outlen = in[j];
        return SSL_TLSEXT_ERR_OK;
      }
    }
  }
  return SSL_TLSEXT_ERR_ALERT_FATAL;
}

// A client's first packet to a listening endpoint, which makes a session.
static void qe_accept(TsQuicEndpoint *e, const uint8_t *p, size_t n, TsSockAddr *from, socklen_t fromlen) {
  ngtcp2_pkt_hd hd;
  if (ngtcp2_accept(&hd, p, n) != 0) return;
  TsQuicSession *s = ts_alloc((int64_t)sizeof(TsQuicSession));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_QUIC_SESSION;
  s->server = 1;
  s->ep = e;
  memcpy(&s->remote, from, sizeof *from);
  s->remote_len = fromlen;
  ngtcp2_ccerr_default(&s->error);
  s->ssl = SSL_new(e->server_ctx);
  s->ref.get_conn = q_get_conn;
  s->ref.user_data = s;
  SSL_set_app_data(s->ssl, &s->ref);
  SSL_set_accept_state(s->ssl);
  ngtcp2_callbacks cb;
  q_callbacks(&cb, 1);
  ngtcp2_settings settings;
  ngtcp2_transport_params params;
  q_settings(&settings, &params);
  settings.token = hd.token;
  settings.tokenlen = hd.tokenlen;
  params.original_dcid = hd.dcid;
  params.original_dcid_present = 1;
  ngtcp2_cid scid;
  scid.datalen = NGTCP2_MIN_INITIAL_DCIDLEN;
  RAND_bytes(scid.data, scid.datalen);
  ngtcp2_path path;
  path.local.addr = &e->local.sa;
  path.local.addrlen = e->local_len;
  path.remote.addr = &s->remote.sa;
  path.remote.addrlen = fromlen;
  if (ngtcp2_conn_server_new(&s->conn, &hd.scid, &scid, &path, hd.version, &cb, &settings, &params, NULL, s) != 0) {
    ts_quic_session_drop(s);
    return;
  }
  ngtcp2_conn_set_tls_native_handle(s->conn, s->ssl);
  qe_add_cid(e, scid.data, scid.datalen, s);
  qe_add_cid(e, hd.dcid.data, hd.dcid.datalen, s);
  // The count `ts_alloc` gave is the endpoint's list's; the program's
  // function is lent the session and takes a count of its own to keep it.
  s->next = e->sessions;
  e->sessions = s;
  ts_quic_session_dup(s);
  if (e->on_session) {
    void *f = e->on_session;
    ts_obj_dup(f);
    const TsClosureRef *c = f;
    ((void (*)(void *, void *, int64_t))c->code)(c->env, s, 1);
    ts_closure_drop(f);
  }
  qs_read(s, p, n, from, fromlen);
  ts_quic_session_drop(s);
}

void tsi_quic_ready(void *tag, int32_t what) {
  TsQuicEndpoint *e = tag;
  (void)what;
  if (e->closed) return;
  uint8_t buf[65536];
  for (int i = 0; i < 64; i++) {
    TsSockAddr from;
    socklen_t fromlen = sizeof from;
    ssize_t n = recvfrom(e->fd, buf, sizeof buf, 0, &from.sa, &fromlen);
    if (n < 0) break;
    ngtcp2_version_cid vc;
    if (ngtcp2_pkt_decode_version_cid(&vc, buf, (size_t)n, NGTCP2_MIN_INITIAL_DCIDLEN) != 0) continue;
    TsQuicSession *s = qe_find(e, vc.dcid, vc.dcidlen);
    if (s) qs_read(s, buf, (size_t)n, &from, fromlen);
    else if (e->server_ctx) qe_accept(e, buf, (size_t)n, &from, fromlen);
  }
}

static void qe_hold(TsQuicEndpoint *e, int32_t active) {
  if (active == e->held) return;
  e->held = active;
  if (e->unrefed) return;
  if (active) tsi_loop_ref();
  else tsi_loop_unref();
}

static void quic_poll_event(void *tag, int32_t what, int32_t err) {
  (void)err;
  tsi_quic_ready(tag, what);
}

static void qe_sync(TsQuicEndpoint *e) {
  int want = e->fd >= 0 && !e->closed && (e->server_ctx || e->sessions) ? TS_POLL_READ : 0;
  qe_hold(e, want != 0);
  if (want == e->mask) return;
  int was = e->mask;
  static const TsPollTagOps quic_poll_ops = { ts_quic_endpoint_dup, ts_quic_endpoint_drop, quic_poll_event };
  if (!was && want) tsi_loop_register_tag(TS_OBJ_QUIC_ENDPOINT, &quic_poll_ops);
  if (!tsi_loop_watch_weak(e->fd, was, want, e)) return;
  e->mask = want;
  if (!was) ts_quic_endpoint_dup(e);
  else if (!want) ts_quic_endpoint_drop(e);
}

// ------------------------------------------------------------- the surface

// `new QuicEndpoint({ address })`: the UDP socket, bound, non-blocking.
TsQuicEndpoint *ts_quic_endpoint_new(TsString *host, double port) {
  TsQuicEndpoint *e = ts_alloc((int64_t)sizeof(TsQuicEndpoint));
  memset(e, 0, sizeof *e);
  e->rc = 1;
  e->kind = TS_OBJ_QUIC_ENDPOINT;
  e->fd = -1;
  TsSockAddr addr;
  socklen_t len = 0;
  if (!tsi_addr_parse(host, (int32_t)port, &addr, &len)) {
    tsi_throw_named("TypeError", "a QUIC endpoint binds to an address written as one, `127.0.0.1` or `::1`");
  }
  int fd = socket(addr.sa.sa_family, SOCK_DGRAM, 0);
  if (fd >= 0) {
    fcntl(fd, F_SETFL, fcntl(fd, F_GETFL) | O_NONBLOCK);
    fcntl(fd, F_SETFD, FD_CLOEXEC);
  }
  if (fd < 0 || bind(fd, &addr.sa, len) != 0) {
    if (fd >= 0) close(fd);
    char msg[128];
    snprintf(msg, sizeof msg, "could not bind a QUIC endpoint: %s", strerror(errno));
    tsi_throw_named("Error", msg);
  }
  e->fd = fd;
  e->local_len = sizeof e->local;
  getsockname(fd, &e->local.sa, &e->local_len);
  return e;
}

static SSL_CTX *q_ctx(int server, TsString *cert, TsString *key, TsString *ca, int32_t verify) {
  SSL_CTX *ctx = SSL_CTX_new(TLS_method());
  if (!ctx) tsi_throw_named("Error", "could not make a QUIC TLS context");
  if (server ? ngtcp2_crypto_boringssl_configure_server_context(ctx) : ngtcp2_crypto_boringssl_configure_client_context(ctx)) {
    SSL_CTX_free(ctx);
    tsi_throw_named("Error", "could not make a QUIC TLS context");
  }
  const char *why = tsi_tls_identity(ctx, cert, key);
  if (why) {
    SSL_CTX_free(ctx);
    tsi_throw_named("Error", why);
  }
  if (!server) {
    tsi_tls_roots(ctx, ca);
    SSL_CTX_set_verify(ctx, verify ? SSL_VERIFY_PEER : SSL_VERIFY_NONE, NULL);
  }
  return ctx;
}

static void q_alpn_wire(TsString *l, unsigned char *out, size_t cap, size_t *len) {
  *len = 0;
  if (!l || l->len == 0) return;
  const char *s = ts_str_flatten(l);
  int64_t i = 0;
  while (i < l->len) {
    int64_t j = i;
    while (j < l->len && s[j] != ',') j++;
    size_t n = (size_t)(j - i);
    if (n > 0 && n < 256 && *len + 1 + n <= cap) {
      out[(*len)++] = (unsigned char)n;
      memcpy(out + *len, s + i, n);
      *len += n;
    }
    i = j + 1;
  }
}

// `listen(onsession, { keys, certs, alpn })`: the endpoint takes clients.
double ts_quic_endpoint_listen(TsQuicEndpoint *e, TsString *cert, TsString *key, TsString *alpn, void *on_session) {
  if (e->closed || e->server_ctx) return -1;
  e->server_ctx = q_ctx(1, cert, key, NULL, 0);
  q_alpn_wire(alpn, e->alpn, sizeof e->alpn, &e->alpn_len);
  SSL_CTX_set_alpn_select_cb(e->server_ctx, q_alpn_select, e);
  q_set(&e->on_session, on_session);
  qe_sync(e);
  return 0;
}

// `connect(address, options)`: a client session from this endpoint.
TsQuicSession *ts_quic_endpoint_connect(TsQuicEndpoint *e, TsString *host, double port, TsString *servername,
                                        TsString *alpn, TsString *ca, int32_t verify) {
  TsQuicSession *s = ts_alloc((int64_t)sizeof(TsQuicSession));
  memset(s, 0, sizeof *s);
  s->rc = 1;
  s->kind = TS_OBJ_QUIC_SESSION;
  s->ep = e;
  ngtcp2_ccerr_default(&s->error);
  if (!tsi_addr_parse(host, (int32_t)port, &s->remote, &s->remote_len)) {
    ts_quic_session_drop(s);
    tsi_throw_named("TypeError", "a QUIC session connects to an address written as one, `127.0.0.1` or `::1`");
  }
  s->own_ctx = q_ctx(0, NULL, NULL, ca, verify);
  unsigned char wire[256];
  size_t wlen = 0;
  q_alpn_wire(alpn, wire, sizeof wire, &wlen);
  s->ssl = SSL_new(s->own_ctx);
  s->ref.get_conn = q_get_conn;
  s->ref.user_data = s;
  SSL_set_app_data(s->ssl, &s->ref);
  SSL_set_connect_state(s->ssl);
  if (wlen) SSL_set_alpn_protos(s->ssl, wire, (unsigned)wlen);
  if (servername && servername->len > 0) {
    const char *name = tsi_cstr(servername);
    if (!tsi_ip_kind(servername)) SSL_set_tlsext_host_name(s->ssl, name);
    if (verify) {
      if (tsi_ip_kind(servername)) X509_VERIFY_PARAM_set1_ip_asc(SSL_get0_param(s->ssl), name);
      else SSL_set1_host(s->ssl, name);
    }
  }
  ngtcp2_callbacks cb;
  q_callbacks(&cb, 0);
  ngtcp2_settings settings;
  ngtcp2_transport_params params;
  q_settings(&settings, &params);
  ngtcp2_cid dcid, scid;
  dcid.datalen = NGTCP2_MIN_INITIAL_DCIDLEN;
  RAND_bytes(dcid.data, dcid.datalen);
  scid.datalen = NGTCP2_MIN_INITIAL_DCIDLEN;
  RAND_bytes(scid.data, scid.datalen);
  ngtcp2_path path;
  path.local.addr = &e->local.sa;
  path.local.addrlen = e->local_len;
  path.remote.addr = &s->remote.sa;
  path.remote.addrlen = s->remote_len;
  if (ngtcp2_conn_client_new(&s->conn, &dcid, &scid, &path, NGTCP2_PROTO_VER_V1, &cb, &settings, &params, NULL, s) !=
      0) {
    ts_quic_session_drop(s);
    tsi_throw_named("Error", "could not start a QUIC session");
  }
  ngtcp2_conn_set_tls_native_handle(s->conn, s->ssl);
  qe_add_cid(e, scid.data, scid.datalen, s);
  s->next = e->sessions;
  e->sessions = s;
  ts_quic_session_dup(s);
  qe_sync(e);
  return s;
}

// The first flight, once the program has its functions registered.
void ts_quic_session_start(TsQuicSession *s) { qs_write(s); }

void ts_quic_session_callbacks(TsQuicSession *s, void *on_event, void *on_data, void *on_headers) {
  q_set(&s->on_event, on_event);
  q_set(&s->on_data, on_data);
  q_set(&s->on_headers, on_headers);
}

TsString *ts_quic_endpoint_address(TsQuicEndpoint *e) {
  char text[64];
  int32_t port = 0;
  tsi_addr_text(&e->local, text, sizeof text, &port);
  return ts_str_new_lit(text);
}

double ts_quic_endpoint_port(TsQuicEndpoint *e) {
  char text[64];
  int32_t port = 0;
  tsi_addr_text(&e->local, text, sizeof text, &port);
  return port;
}

TsString *ts_quic_session_remote_address(TsQuicSession *s) {
  char text[64];
  int32_t port = 0;
  tsi_addr_text(&s->remote, text, sizeof text, &port);
  return ts_str_new_lit(text);
}

double ts_quic_session_remote_port(TsQuicSession *s) {
  char text[64];
  int32_t port = 0;
  tsi_addr_text(&s->remote, text, sizeof text, &port);
  return port;
}

TsString *ts_quic_session_alpn(TsQuicSession *s) { return ts_str_new_lit(s->alpn); }

TsString *ts_quic_session_servername(TsQuicSession *s) {
  const char *name = s->ssl ? SSL_get_servername(s->ssl, TLSEXT_NAMETYPE_host_name) : NULL;
  return ts_str_new_lit(name ? name : "");
}

void ts_quic_endpoint_ref(TsQuicEndpoint *e) {
  if (!e->unrefed) return;
  e->unrefed = 0;
  if (e->held) tsi_loop_ref();
}

void ts_quic_endpoint_unref(TsQuicEndpoint *e) {
  if (e->unrefed) return;
  e->unrefed = 1;
  if (e->held) tsi_loop_unref();
}

// `endpoint.close()`: no new sessions, and the socket goes once the ones it
// carries have.
void ts_quic_endpoint_close(TsQuicEndpoint *e) {
  if (e->server_ctx) {
    SSL_CTX_free(e->server_ctx);
    e->server_ctx = NULL;
  }
  q_set(&e->on_session, NULL);
  if (!e->sessions) {
    e->closed = 1;
  }
  qe_sync(e);
}

int32_t ts_quic_endpoint_busy(TsQuicEndpoint *e) { return e->sessions != NULL; }

// A stream the program opens: bidirectional or not, its id, or -1 where the
// peer allows no more yet.
double ts_quic_session_open_stream(TsQuicSession *s, int32_t bidi) {
  if (!s->conn || s->closed) return -1;
  int64_t id = -1;
  int r = bidi ? ngtcp2_conn_open_bidi_stream(s->conn, &id, NULL) : ngtcp2_conn_open_uni_stream(s->conn, &id, NULL);
  if (r != 0) return -1;
  qs_stream(s, id, 1);
  return (double)id;
}

static nghttp3_nv *q_nva(TsArray *list, size_t *count, TsArray **held) {
  size_t pairs = (size_t)(list->len / 2);
  nghttp3_nv *nv = calloc(pairs ? pairs : 1, sizeof *nv);
  if (!nv) trap("out of memory writing HTTP/3 headers");
  TsString *latin1 = ts_str_new_lit("latin1");
  for (size_t i = 0; i < pairs; i++) {
    TsString *name = ts_load_ptr(list->data + (2 * i) * sizeof(void *));
    TsString *value = ts_load_ptr(list->data + (2 * i + 1) * sizeof(void *));
    TsArray *nb = ts_buf_from_str(name, latin1);
    TsArray *vb = ts_buf_from_str(value, latin1);
    held[2 * i] = nb;
    held[2 * i + 1] = vb;
    nv[i].name = (uint8_t *)nb->data;
    nv[i].namelen = (size_t)nb->len;
    nv[i].value = (uint8_t *)vb->data;
    nv[i].valuelen = (size_t)vb->len;
    nv[i].flags = NGHTTP3_NV_FLAG_NONE;
  }
  ts_str_drop(latin1);
  *count = pairs;
  return nv;
}

// An HTTP/3 header block on a stream: a request or a response with a body to
// follow unless `fin`, a 1xx, or the trailers. Answers nghttp3's code.
double ts_quic_session_send_headers(TsQuicSession *s, double id, TsArray *list, int32_t kind, int32_t fin) {
  if (!s->h3 || s->closed) return -1;
  size_t pairs = (size_t)(list->len / 2);
  TsArray **held = calloc(pairs ? pairs * 2 : 1, sizeof *held);
  if (!held) trap("out of memory writing HTTP/3 headers");
  size_t n = 0;
  nghttp3_nv *nv = q_nva(list, &n, held);
  nghttp3_data_reader dr = {h3_read_body};
  int64_t sid = (int64_t)id;
  int r;
  if (kind == QH_TRAILERS) r = nghttp3_conn_submit_trailers(s->h3, sid, nv, n);
  else if (kind == QH_INFO) r = nghttp3_conn_submit_info(s->h3, sid, nv, n);
  else if (s->server) r = nghttp3_conn_submit_response(s->h3, sid, nv, n, fin ? NULL : &dr);
  else r = nghttp3_conn_submit_request(s->h3, sid, nv, n, fin ? NULL : &dr, NULL);
  for (size_t i = 0; i < n * 2; i++) ts_array_drop(held[i]);
  free(held);
  free(nv);
  if (fin) qs_stream(s, sid, 1)->ended = 1;
  qs_write(s);
  return r;
}

// A write to a stream's body, heard back under `seq`.
double ts_quic_session_write(TsQuicSession *s, double id, TsArray *bytes, double seq) {
  if (s->closed) return -1;
  QStream *st = qs_stream(s, (int64_t)id, 1);
  QChunk *c = calloc(1, sizeof *c);
  if (!c) trap("out of memory writing to a QUIC stream");
  ts_array_dup(bytes);
  c->bytes = bytes;
  c->seq = seq;
  if (st->tail) st->tail->next = c;
  else st->head = c;
  st->tail = c;
  if (s->h3 && st->deferred) {
    st->deferred = 0;
    nghttp3_conn_resume_stream(s->h3, (int64_t)id);
  }
  qs_write(s);
  return 0;
}

double ts_quic_session_end(TsQuicSession *s, double id) {
  if (s->closed) return -1;
  QStream *st = qs_stream(s, (int64_t)id, 1);
  st->ended = 1;
  if (s->h3 && st->deferred) {
    st->deferred = 0;
    nghttp3_conn_resume_stream(s->h3, (int64_t)id);
  }
  qs_write(s);
  return 0;
}

void ts_quic_session_reset_stream(TsQuicSession *s, double id, double code) {
  if (!s->conn || s->closed) return;
  ngtcp2_conn_shutdown_stream(s->conn, 0, (int64_t)id, (uint64_t)code);
  qs_write(s);
}

// `session.close()`: a CONNECTION_CLOSE with the code, and the session over.
void ts_quic_session_close(TsQuicSession *s, double code) {
  if (s->closed) return;
  if (s->h3) ngtcp2_ccerr_set_application_error(&s->error, (uint64_t)code ? (uint64_t)code : NGHTTP3_H3_NO_ERROR, NULL, 0);
  else ngtcp2_ccerr_set_application_error(&s->error, (uint64_t)code, NULL, 0);
  qs_finish(s, (uint64_t)code);
}

int32_t ts_quic_session_closed(TsQuicSession *s) { return s->closed; }
int32_t ts_quic_session_is_h3(TsQuicSession *s) { return s->is_h3; }
