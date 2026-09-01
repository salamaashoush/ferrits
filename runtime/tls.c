// `node:tls` and `node:https`, over BoringSSL.
//
// TLS here is a transform on a socket's byte stream and not a second kind of
// socket. `runtime/net.c` already owns the descriptor, the poller registration
// and the one-operation-per-direction rule; what this file adds is a table of
// three functions the watcher calls instead of `recv` and `send`, which is why
// a program that opens a plain socket links none of BoringSSL's SSL layer.
//
// The nonblocking contract is the whole of the plumbing. `SSL_read` may need
// to write and `SSL_write` may need to read, because a record is a unit and a
// renegotiation or a session ticket can arrive in the middle of either. So an
// operation carries which readiness it is waiting for rather than assuming its
// own direction, and `WatchOp::want` in `net.c` is that field.
//
// **Trust anchors are the system's, not a bundle.** Node ships Mozilla's list
// inside the binary, which is 69,632 bytes in every program and a list that
// goes stale between releases; this reads the store the platform already keeps
// up to date, which is what every other native toolchain does. It is a
// divergence and it is named in `ROADMAP.md`: the same certificate can verify
// here and not under node, or the other way round, where the two lists differ.
// A program that wants an exact set passes `ca`, and then neither list is
// consulted.
#include "rt.h"
#include "async.h"
#include "collections.h"
#include "except.h"
#include "collections.h"
#include "addr.h"
#include "net.h"
#include "text.h"

#include <openssl/err.h>
#include <openssl/pem.h>
#include <openssl/ssl.h>
#include <openssl/x509.h>

#include <stdio.h>
#include <string.h>

// `net.c`'s, which is the counting pair a promise carrying a socket needs.
// Declared here rather than in `net.h`: the table is the socket layer's own
// and nothing else in the runtime asks for it.
extern const TsElemOps ts_elem_watch;

// ------------------------------------------------------------- the context

// A `SSL_CTX` under a count, which is what `tls.createSecureContext` answers
// and what a server holds for every connection it accepts.
typedef struct TsTlsContext {
  int32_t rc;
  int32_t kind;
  SSL_CTX *ctx;
  // Whether a client made from this verifies its peer. Node's
  // `rejectUnauthorized` defaults to true, and turning it off is a decision a
  // program has to write down.
  int32_t verify;
  // The ALPN list in wire form: one length byte per protocol.
  unsigned char alpn[256];
  size_t alpn_len;
} TsTlsContext;

void ts_tlsctx_dup(void *p) {
  TsTlsContext *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("dup of a context whose count is already negative", c);
  if (c->kind != TS_OBJ_TLSCTX)
    rc_fail("dup of a context with a corrupt kind, probably already freed", c);
#endif
  c->rc++;
}

void ts_tlsctx_drop(void *p) {
  TsTlsContext *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("drop of a context whose count is already negative", c);
  if (c->kind != TS_OBJ_TLSCTX)
    rc_fail("drop of a context with a corrupt kind, probably already freed", c);
#endif
  if (--c->rc > 0) return;
  if (c->ctx) SSL_CTX_free(c->ctx);
  ts_free(c, (int64_t)sizeof(TsTlsContext));
}

TS_ELEM_OPS(ts_elem_tlsctx, void, ts_tlsctx_dup, ts_tlsctx_drop);

// Where the platform keeps its roots, in the order everything else looks.
//
// The first that exists wins, and a directory is loaded beside the file where
// both are present: a distribution that ships the bundle and a site that drops
// an extra root into the directory both work, which is what the system store
// is for.
static const char *const CA_FILES[] = {
    "/etc/ssl/certs/ca-certificates.crt",     // Debian, Ubuntu, Alpine
    "/etc/pki/tls/certs/ca-bundle.crt",       // Fedora, RHEL
    "/etc/ssl/ca-bundle.pem",                 // openSUSE
    "/etc/ssl/cert.pem",                      // Arch, Darwin, FreeBSD
    "/usr/local/share/certs/ca-root-nss.crt", // FreeBSD ports
};
static const char *const CA_DIRS[] = {"/etc/ssl/certs", "/etc/pki/tls/certs"};

static int load_system_roots(SSL_CTX *ctx) {
  int any = 0;
  for (size_t i = 0; i < sizeof CA_FILES / sizeof *CA_FILES; i++) {
    if (SSL_CTX_load_verify_locations(ctx, CA_FILES[i], NULL)) {
      any = 1;
      break;
    }
    ERR_clear_error();
  }
  for (size_t i = 0; i < sizeof CA_DIRS / sizeof *CA_DIRS; i++) {
    if (SSL_CTX_load_verify_locations(ctx, NULL, CA_DIRS[i])) {
      any = 1;
      break;
    }
    ERR_clear_error();
  }
  return any;
}

// A PEM bundle the program handed over, which replaces the system store rather
// than adding to it: a program that names its roots means those and no others.
static int load_pem_roots(SSL_CTX *ctx, const char *pem, size_t len) {
  BIO *bio = BIO_new_mem_buf(pem, (int)len);
  if (!bio) return 0;
  X509_STORE *store = SSL_CTX_get_cert_store(ctx);
  int any = 0;
  for (;;) {
    X509 *x = PEM_read_bio_X509(bio, NULL, NULL, NULL);
    if (!x) break;
    if (X509_STORE_add_cert(store, x)) any = 1;
    X509_free(x);
  }
  ERR_clear_error();
  BIO_free(bio);
  return any;
}

// The ALPN list as the wire wants it: each protocol prefixed by its length.
// The source writes them comma-separated, which is one string rather than an
// array the runtime would have to walk.
static void set_alpn(TsTlsContext *c, TsString *list) {
  c->alpn_len = 0;
  if (!list || list->len == 0) return;
  const char *s = ts_str_flatten(list);
  int64_t i = 0;
  while (i < list->len && c->alpn_len + 1 < sizeof c->alpn) {
    int64_t j = i;
    while (j < list->len && s[j] != ',') j++;
    size_t n = (size_t)(j - i);
    if (n > 0 && n < 256 && c->alpn_len + 1 + n <= sizeof c->alpn) {
      c->alpn[c->alpn_len++] = (unsigned char)n;
      memcpy(c->alpn + c->alpn_len, s + i, n);
      c->alpn_len += n;
    }
    i = j + 1;
  }
}

// The message BoringSSL left in its queue, or the word given, as one line.
static void tls_error(char *out, size_t cap, const char *fallback) {
  unsigned long e = ERR_peek_last_error();
  if (!e) {
    snprintf(out, cap, "%s", fallback);
    return;
  }
  char buf[256];
  ERR_error_string_n(e, buf, sizeof buf);
  // BoringSSL writes `error:CODE:library:function:reason`; the reason is what
  // a program can act on and the rest is where it happened.
  const char *reason = strrchr(buf, ':');
  snprintf(out, cap, "%s", reason && reason[1] ? reason + 1 : buf);
  ERR_clear_error();
}

[[noreturn]] static void throw_tls(const char *fallback) {
  char msg[256];
  tls_error(msg, sizeof msg, fallback);
  tsi_throw_named("Error", msg);
}

// `tls.createSecureContext(...)`, and what every client and server here is
// built from.
//
// The options arrive as the values they are rather than as an object: the
// compiler reads the literal at the call, so a key this does not implement is
// refused where it is written.
void *ts_tlsctx_new(TsString *cert, TsString *key, TsString *ca, TsString *alpn,
                    int32_t reject_unauthorized, int32_t server) {
  SSL_CTX *ctx = SSL_CTX_new(server ? TLS_server_method() : TLS_client_method());
  if (!ctx) throw_tls("could not make a TLS context");
  // TLS 1.2 is the floor. Node's is 1.2 as well, and everything below it has
  // been withdrawn; a program that needs one of those is a program that needs
  // a different library.
  SSL_CTX_set_min_proto_version(ctx, TLS1_2_VERSION);
  SSL_CTX_set_max_proto_version(ctx, TLS1_3_VERSION);
  TsTlsContext *c = ts_alloc((int64_t)sizeof(TsTlsContext));
  memset(c, 0, sizeof *c);
  c->rc = 1;
  c->kind = TS_OBJ_TLSCTX;
  c->ctx = ctx;
  c->verify = reject_unauthorized ? 1 : 0;
  set_alpn(c, alpn);
  // On the context and not on the connection, because `SSL_new` copies what
  // the context holds: setting it afterwards leaves the list out of the
  // ClientHello and the server with nothing to select from. A client
  // advertises these and a server picks the first of its own that the client
  // offered, which is what BoringSSL does with no callback installed.
  if (c->alpn_len && SSL_CTX_set_alpn_protos(ctx, c->alpn, c->alpn_len)) {
    ts_tlsctx_drop(c);
    tsi_throw_named("Error", "the ALPN protocol list is not usable");
  }
  if (cert && cert->len > 0) {
    BIO *bio = BIO_new_mem_buf(ts_str_flatten(cert), (int)cert->len);
    X509 *x = bio ? PEM_read_bio_X509(bio, NULL, NULL, NULL) : NULL;
    int ok = x && SSL_CTX_use_certificate(ctx, x);
    // Anything after the leaf is the chain the peer needs to build a path.
    while (ok) {
      X509 *extra = PEM_read_bio_X509(bio, NULL, NULL, NULL);
      if (!extra) break;
      if (!SSL_CTX_add0_chain_cert(ctx, extra)) {
        X509_free(extra);
        break;
      }
    }
    ERR_clear_error();
    if (x) X509_free(x);
    if (bio) BIO_free(bio);
    if (!ok) {
      ts_tlsctx_drop(c);
      tsi_throw_named("Error", "the certificate is not readable PEM");
    }
  }
  if (key && key->len > 0) {
    BIO *bio = BIO_new_mem_buf(ts_str_flatten(key), (int)key->len);
    EVP_PKEY *k = bio ? PEM_read_bio_PrivateKey(bio, NULL, NULL, NULL) : NULL;
    int ok = k && SSL_CTX_use_PrivateKey(ctx, k);
    if (k) EVP_PKEY_free(k);
    if (bio) BIO_free(bio);
    ERR_clear_error();
    if (!ok) {
      ts_tlsctx_drop(c);
      tsi_throw_named("Error", "the private key is not readable PEM");
    }
  }
  if (!server && c->verify) {
    int have = ca && ca->len > 0 ? load_pem_roots(ctx, ts_str_flatten(ca), (size_t)ca->len)
                                 : load_system_roots(ctx);
    if (!have) {
      ts_tlsctx_drop(c);
      tsi_throw_named("Error",
                      "no trust anchors: this build reads the system store, and "
                      "there is none here; pass `ca` to name the roots");
    }
    SSL_CTX_set_verify(ctx, SSL_VERIFY_PEER, NULL);
  } else if (!server) {
    SSL_CTX_set_verify(ctx, SSL_VERIFY_NONE, NULL);
  }
  return c;
}

// ------------------------------------------------------------ the connection

// One connection's record layer. The descriptor belongs to the `TsWatch`; this
// holds the `SSL` over it and the context that made it, so a server's context
// outlives every connection it accepted.
typedef struct TsTls {
  SSL *ssl;
  TsTlsContext *ctx;
  // Filled once the handshake finishes, for the properties a program reads.
  char alpn[64];
  int32_t authorized;
  char auth_error[128];
} TsTls;

static void tls_release(void *p) {
  TsTls *t = p;
  if (!t) return;
  if (t->ssl) SSL_free(t->ssl);
  if (t->ctx) ts_tlsctx_drop(t->ctx);
  free(t);
}

// The `close_notify` this side owes, sent only if it can go without blocking.
//
// A shutdown that would block is dropped rather than waited on: the descriptor
// is about to close, and a peer that misses the alert reads an unexpected end
// of stream, which is the same thing it reads if the process died. Waiting
// here would mean a close that cannot finish.
static void tls_shutdown(void *p) {
  TsTls *t = p;
  if (t && t->ssl) {
    SSL_shutdown(t->ssl);
    ERR_clear_error();
  }
}

// What one `SSL_read` or `SSL_write` meant, as the three things the caller can
// do about it.
static int tls_result(TsTls *t, int r, const char **msg) {
  int e = SSL_get_error(t->ssl, r);
  switch (e) {
    case SSL_ERROR_WANT_READ: return TS_TLS_WANT_READ;
    case SSL_ERROR_WANT_WRITE: return TS_TLS_WANT_WRITE;
    case SSL_ERROR_ZERO_RETURN: return TS_TLS_DONE;
    default: break;
  }
  static _Thread_local char text[256];
  // A `SYSCALL` error with an empty queue is the peer going away without a
  // `close_notify`, which is what a truncated response looks like and is worth
  // naming as itself.
  if (e == SSL_ERROR_SYSCALL && !ERR_peek_last_error()) {
    snprintf(text, sizeof text, "the peer closed the connection without a close_notify");
  } else {
    tls_error(text, sizeof text, "the TLS connection failed");
  }
  *msg = text;
  return TS_TLS_FAILED;
}

static int tls_read(void *p, void *buf, int64_t len, int64_t *n,
                    const char **msg) {
  TsTls *t = p;
  ERR_clear_error();
  int r = SSL_read(t->ssl, buf, (int)len);
  if (r > 0) {
    *n = r;
    return TS_TLS_DONE;
  }
  int what = tls_result(t, r, msg);
  // A clean shutdown from the peer is the end of the stream, which a read
  // answers as zero exactly as `recv` does.
  if (what == TS_TLS_DONE) *n = 0;
  return what;
}

static int tls_write(void *p, const void *buf, int64_t len, int64_t *n,
                     const char **msg) {
  TsTls *t = p;
  ERR_clear_error();
  int r = SSL_write(t->ssl, buf, (int)len);
  if (r > 0) {
    *n = r;
    return TS_TLS_DONE;
  }
  int what = tls_result(t, r, msg);
  // `SSL_write` never means the end of a stream: a peer that sent a
  // `close_notify` is one this side can no longer write to.
  if (what == TS_TLS_DONE) {
    *msg = "the peer closed the connection";
    return TS_TLS_FAILED;
  }
  return what;
}

// What the handshake settled, kept where the properties can read it: the
// negotiated protocol, and whether the peer's chain verified.
static void tls_record_outcome(TsTls *t) {
  const unsigned char *proto = NULL;
  unsigned plen = 0;
  SSL_get0_alpn_selected(t->ssl, &proto, &plen);
  if (plen && plen < sizeof t->alpn) {
    memcpy(t->alpn, proto, plen);
    t->alpn[plen] = 0;
  }
  long v = SSL_get_verify_result(t->ssl);
  t->authorized = v == X509_V_OK ? 1 : 0;
  if (!t->authorized) {
    snprintf(t->auth_error, sizeof t->auth_error, "%s",
             X509_verify_cert_error_string(v));
  }
}

static int tls_handshake(void *p, const char **msg) {
  TsTls *t = p;
  ERR_clear_error();
  int r = SSL_do_handshake(t->ssl);
  if (r == 1) {
    tls_record_outcome(t);
    return TS_TLS_DONE;
  }
  int what = tls_result(t, r, msg);
  // `SSL_do_handshake` never means the end of a stream, so a zero return here
  // is a peer that hung up mid-negotiation.
  if (what == TS_TLS_DONE) {
    *msg = "the peer closed the connection during the handshake";
    return TS_TLS_FAILED;
  }
  return what;
}

static const TsTlsOps TLS_OPS = {tls_read, tls_write, tls_handshake, tls_shutdown,
                                 tls_release};

// Puts a socket under a context and hands the pair back as the handshake's
// promise. `servername` is what SNI carries and what the certificate is
// checked against, which node keeps as one option.
static TsPromise *wrap(TsWatch *w, TsTlsContext *c, TsString *servername,
                       int server) {
  TsTls *t = calloc(1, sizeof *t);
  if (!t) trap("out of memory starting a TLS connection");
  t->ssl = SSL_new(c->ctx);
  if (!t->ssl || !SSL_set_fd(t->ssl, tsi_watch_fd(w))) {
    tls_release(t);
    TsPromise *p = tsi_promise_for(&ts_elem_watch);
    tsi_promise_settle_error(p, "could not start a TLS connection");
    ERR_clear_error();
    return p;
  }
  ts_tlsctx_dup(c);
  t->ctx = c;
  if (server) {
    SSL_set_accept_state(t->ssl);
  } else {
    SSL_set_connect_state(t->ssl);
    if (servername && servername->len > 0) {
      const char *name = tsi_cstr(servername);
      // An address literal is not a name. RFC 6066 says SNI carries a host
      // name and never an address, and the certificate check is against the
      // `iPAddress` entries rather than the DNS ones, which is a different
      // call: `SSL_set1_host` on "127.0.0.1" matches nothing and every
      // connection to a literal failed verification.
      int literal = tsi_ip_kind(servername) != 0;
      if (!literal) SSL_set_tlsext_host_name(t->ssl, name);
      // The name the certificate has to carry. Without this a chain that
      // verifies against the roots but was issued for somebody else is
      // accepted, which is the whole of what a man in the middle needs.
      if (c->verify) {
        if (literal) {
          X509_VERIFY_PARAM_set1_ip_asc(SSL_get0_param(t->ssl), name);
        } else {
          SSL_set1_host(t->ssl, name);
        }
      }
    }
  }
  tsi_watch_set_tls(w, t, &TLS_OPS);
  return tsi_watch_handshake(w);
}

// The same record layer, for a server whose connections `runtime/http.c`
// accepts itself.
//
// The HTTP server owns its descriptors and its own readiness rather than going
// through a `TsWatch`, so what it needs is the state and the table and none of
// the socket layer around them. Two callers, one implementation.
void *tsi_tls_new(void *context, int fd, const TsTlsOps **ops) {
  TsTlsContext *c = context;
  TsTls *t = calloc(1, sizeof *t);
  if (!t) trap("out of memory starting a TLS connection");
  t->ssl = SSL_new(c->ctx);
  if (!t->ssl || !SSL_set_fd(t->ssl, fd)) {
    tls_release(t);
    ERR_clear_error();
    return NULL;
  }
  SSL_set_accept_state(t->ssl);
  ts_tlsctx_dup(c);
  t->ctx = c;
  *ops = &TLS_OPS;
  return t;
}

// ------------------------------------------------------------- the entries

// `tls.connect`, as the two halves it is: the TCP connect the socket layer
// already does, and the handshake over it once that has finished.
typedef struct ConnectCtx {
  TsPromise *out;
  TsPromise *tcp;
  TsTlsContext *ctx;
  TsString *servername;
} ConnectCtx;

static void connect_ctx_free(void *p) {
  ConnectCtx *c = p;
  ts_promise_drop(c->out);
  ts_promise_drop(c->tcp);
  ts_tlsctx_drop(c->ctx);
  if (c->servername) ts_str_drop(c->servername);
  free(c);
}

// The handshake's promise, forwarded to the one the program is holding.
static void handshake_settled(void *p) {
  TsPromise *pair[2];
  memcpy(pair, p, sizeof pair);
  TsPromise *hs = pair[0], *out = pair[1];
  if (tsi_promise_state(hs) == 2) {
    tsi_promise_reject_owned(out, ts_promise_take_error(hs));
    return;
  }
  uint64_t v = ts_promise_take_value(hs);
  void *sock = NULL;
  memcpy(&sock, &v, sizeof sock);
  tsi_promise_settle_ptr(out, sock);
}

static void handshake_ctx_free(void *p) {
  TsPromise *pair[2];
  memcpy(pair, p, sizeof pair);
  ts_promise_drop(pair[0]);
  ts_promise_drop(pair[1]);
  free(p);
}

static void forward(TsPromise *from, TsPromise *to) {
  TsPromise **pair = malloc(sizeof(TsPromise *) * 2);
  if (!pair) trap("out of memory starting a TLS connection");
  pair[0] = from;
  pair[1] = to;
  ts_promise_dup(from);
  ts_promise_dup(to);
  tsi_promise_continue(from, handshake_settled, pair, handshake_ctx_free);
}

static void connect_settled(void *p) {
  ConnectCtx *c = p;
  if (tsi_promise_state(c->tcp) == 2) {
    tsi_promise_reject_owned(c->out, ts_promise_take_error(c->tcp));
    return;
  }
  uint64_t v = ts_promise_take_value(c->tcp);
  TsWatch *w = NULL;
  memcpy(&w, &v, sizeof w);
  TsPromise *hs = wrap(w, c->ctx, c->servername, 0);
  // The socket's own reference goes with the handshake's promise, which
  // settles with the same socket.
  ts_watch_drop(w);
  forward(hs, c->out);
  ts_promise_drop(hs);
}

TsPromise *ts_tls_connect(TsString *host, double port, TsTlsContext *ctx,
                          TsString *servername) {
  TsPromise *out = tsi_promise_for(&ts_elem_watch);
  ConnectCtx *c = calloc(1, sizeof *c);
  if (!c) trap("out of memory starting a TLS connection");
  c->out = out;
  ts_promise_dup(out);
  c->tcp = ts_connect_async(host, port);
  c->ctx = ctx;
  ts_tlsctx_dup(ctx);
  // The name SNI carries and the certificate is checked against, which
  // defaults to the host that was written.
  c->servername = servername && servername->len > 0 ? servername : host;
  ts_str_dup(c->servername);
  tsi_promise_continue(c->tcp, connect_settled, c, connect_ctx_free);
  return out;
}

// `server.accept()` followed by the handshake, which is what a TLS server's
// own accept is.
typedef struct AcceptCtx {
  TsPromise *out;
  TsPromise *tcp;
  TsTlsContext *ctx;
} AcceptCtx;

static void accept_ctx_free(void *p) {
  AcceptCtx *a = p;
  ts_promise_drop(a->out);
  ts_promise_drop(a->tcp);
  ts_tlsctx_drop(a->ctx);
  free(a);
}

static void accept_settled(void *p) {
  AcceptCtx *a = p;
  if (tsi_promise_state(a->tcp) == 2) {
    tsi_promise_reject_owned(a->out, ts_promise_take_error(a->tcp));
    return;
  }
  uint64_t v = ts_promise_take_value(a->tcp);
  TsWatch *w = NULL;
  memcpy(&w, &v, sizeof w);
  TsPromise *hs = wrap(w, a->ctx, NULL, 1);
  ts_watch_drop(w);
  forward(hs, a->out);
  ts_promise_drop(hs);
}

TsPromise *ts_tls_accept(TsWatch *listener, void *context) {
  TsTlsContext *ctx = context;
  TsPromise *out = tsi_promise_for(&ts_elem_watch);
  AcceptCtx *a = calloc(1, sizeof *a);
  if (!a) trap("out of memory accepting a TLS connection");
  a->out = out;
  ts_promise_dup(out);
  a->tcp = ts_accept_async(listener);
  a->ctx = ctx;
  ts_tlsctx_dup(ctx);
  tsi_promise_continue(a->tcp, accept_settled, a, accept_ctx_free);
  return out;
}

// ---------------------------------------------------------- the properties

static TsTls *tls_of(TsWatch *w) { return tsi_watch_tls(w); }

TsString *ts_tls_alpn(TsWatch *w) {
  TsTls *t = tls_of(w);
  return ts_str_new_lit(t ? t->alpn : "");
}

int32_t ts_tls_authorized(TsWatch *w) {
  TsTls *t = tls_of(w);
  return t ? t->authorized : 0;
}

TsString *ts_tls_auth_error(TsWatch *w) {
  TsTls *t = tls_of(w);
  return ts_str_new_lit(t ? t->auth_error : "");
}

TsString *ts_tls_protocol(TsWatch *w) {
  TsTls *t = tls_of(w);
  return ts_str_new_lit(t ? SSL_get_version(t->ssl) : "");
}

TsString *ts_tls_cipher(TsWatch *w) {
  TsTls *t = tls_of(w);
  if (!t) return ts_str_new_lit("");
  const SSL_CIPHER *c = SSL_get_current_cipher(t->ssl);
  return ts_str_new_lit(c ? SSL_CIPHER_get_name(c) : "");
}

// The peer's certificate, as the subject and issuer lines a program prints.
// The whole certificate is an object node builds and this does not; what is
// here is what a program actually looks at.
// `SSL_get_peer_certificate` hands over a reference, so both of these give it
// back: a program reading `subject` on every request would otherwise leak a
// certificate a request.
static TsString *peer_name(TsWatch *w, int issuer) {
  TsTls *t = tls_of(w);
  if (!t) return ts_str_new_lit("");
  X509 *x = SSL_get_peer_certificate(t->ssl);
  if (!x) return ts_str_new_lit("");
  char buf[512];
  X509_NAME_oneline(issuer ? X509_get_issuer_name(x) : X509_get_subject_name(x),
                    buf, sizeof buf);
  X509_free(x);
  return ts_str_new_lit(buf);
}

TsString *ts_tls_peer_subject(TsWatch *w) { return peer_name(w, 0); }
TsString *ts_tls_peer_issuer(TsWatch *w) { return peer_name(w, 1); }

// ------------------------------------------------------------- the anchors

// The roots this build trusts, as the PEM texts they are stored in.
//
// Node's `rootCertificates` is the list it bundles; this is the store the
// platform keeps, which is the same divergence `ROADMAP.md` names for
// verification itself. A machine with no store answers an empty array rather
// than throwing: the question is what is trusted, and the answer is nothing.
TsArray *ts_tls_root_certificates(void) {
  TsArray *out = ts_array_new(8, 0, &ts_elem_str);
  const char *path = NULL;
  for (size_t i = 0; i < sizeof CA_FILES / sizeof *CA_FILES; i++) {
    FILE *probe = fopen(CA_FILES[i], "rb");
    if (probe) {
      fclose(probe);
      path = CA_FILES[i];
      break;
    }
  }
  if (!path) return out;
  FILE *f = fopen(path, "rb");
  if (!f) return out;
  // One PEM block at a time, kept whole: the text between the two markers is
  // what a program hands back to `ca`, so it goes across as it is stored
  // rather than parsed and re-encoded.
  char line[512];
  char *block = NULL;
  size_t len = 0, cap = 0;
  int inside = 0;
  while (fgets(line, sizeof line, f)) {
    if (!inside) {
      if (strncmp(line, "-----BEGIN CERTIFICATE-----", 27) != 0) continue;
      inside = 1;
      len = 0;
    }
    size_t n = strlen(line);
    if (len + n + 1 > cap) {
      size_t next = cap ? cap * 2 : 4096;
      while (next < len + n + 1) next *= 2;
      char *p = realloc(block, next);
      if (!p) break;
      block = p;
      cap = next;
    }
    memcpy(block + len, line, n);
    len += n;
    block[len] = 0;
    if (strncmp(line, "-----END CERTIFICATE-----", 25) == 0) {
      inside = 0;
      char *copy = tsi_bump_k(len + 1, TS_K_STR_DATA);
      memcpy(copy, block, len + 1);
      TsString *s = tsi_str_known(copy, (int64_t)len, (int64_t)len);
      memcpy(ts_array_push_slot(out), &s, 8);
    }
  }
  free(block);
  fclose(f);
  return out;
}

// The session this connection negotiated, as the bytes a resumption would
// need. Empty where there is none, which is every connection before its
// handshake and every one the peer issued no ticket for.
TsArray *ts_tls_get_session(TsWatch *w) {
  TsTls *t = tls_of(w);
  if (!t) return ts_array_new(1, 0, NULL);
  SSL_SESSION *sess = SSL_get1_session(t->ssl);
  if (!sess) return ts_array_new(1, 0, NULL);
  uint8_t *der = NULL;
  size_t len = 0;
  if (!SSL_SESSION_to_bytes(sess, &der, &len)) {
    SSL_SESSION_free(sess);
    ERR_clear_error();
    return ts_array_new(1, 0, NULL);
  }
  TsArray *out = ts_array_new(1, (int64_t)len, NULL);
  memcpy(out->data, der, len);
  OPENSSL_free(der);
  SSL_SESSION_free(sess);
  return out;
}
