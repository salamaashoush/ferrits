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
#include "stream_wrap.h"
#include "text.h"

#include <errno.h>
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

// The certificate, the chain after it and the private key, as PEM, into a
// context: what `createSecureContext` reads for a TLS socket and `node:quic`
// for an endpoint. Answers why it could not, or NULL.
const char *tsi_tls_identity(SSL_CTX *ctx, TsString *cert, TsString *key) {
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
    if (!ok) return "the certificate is not readable PEM";
  }
  if (key && key->len > 0) {
    BIO *bio = BIO_new_mem_buf(ts_str_flatten(key), (int)key->len);
    EVP_PKEY *k = bio ? PEM_read_bio_PrivateKey(bio, NULL, NULL, NULL) : NULL;
    int ok = k && SSL_CTX_use_PrivateKey(ctx, k);
    if (k) EVP_PKEY_free(k);
    if (bio) BIO_free(bio);
    ERR_clear_error();
    if (!ok) return "the private key is not readable PEM";
  }
  return NULL;
}

// The roots a client verifies against: the PEM it was given, or the system's.
int tsi_tls_roots(SSL_CTX *ctx, TsString *ca) {
  return ca && ca->len > 0 ? load_pem_roots(ctx, ts_str_flatten(ca), (size_t)ca->len) : load_system_roots(ctx);
}

static int tls_new_session(SSL *ssl, SSL_SESSION *session);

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
  const char *why = tsi_tls_identity(ctx, cert, key);
  if (why) {
    ts_tlsctx_drop(c);
    tsi_throw_named("Error", why);
  }
  if (!server && c->verify) {
    int have = tsi_tls_roots(ctx, ca);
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
  // A client keeps no cache of its own; the callback is how the session the
  // server hands it reaches `getSession` and the `session` event.
  if (!server) {
    SSL_CTX_set_session_cache_mode(ctx, SSL_SESS_CACHE_CLIENT);
    SSL_CTX_sess_set_new_cb(ctx, tls_new_session);
  }
  return c;
}

static int tls_version_of(const char *name) {
  if (strcmp(name, "TLSv1") == 0) return TLS1_VERSION;
  if (strcmp(name, "TLSv1.1") == 0) return TLS1_1_VERSION;
  if (strcmp(name, "TLSv1.2") == 0) return TLS1_2_VERSION;
  if (strcmp(name, "TLSv1.3") == 0) return TLS1_3_VERSION;
  return 0;
}

// The rest of `createSecureContext`'s options, which `lib/node/tls.ts` has
// already checked the types of. Answers the empty string, or the reason a
// value was refused as node's `SSL_R_*` spells it, which the caller turns
// into node's error.
//
// `ciphers` is the TLS 1.2 list alone. BoringSSL's TLS 1.3 suites are fixed,
// so a list naming only some of them restricts nothing: the divergence
// `docs/design/crypto.md` names.
TsString *ts_tlsctx_configure(TsTlsContext *c, TsString *min, TsString *max, TsString *ciphers,
                              TsString *curve, double secure_options, TsString *session_id,
                              double timeout) {
  SSL_CTX *ctx = c->ctx;
  int lo = min && min->len ? tls_version_of(tsi_cstr(min)) : 0;
  int hi = max && max->len ? tls_version_of(tsi_cstr(max)) : 0;
  if (lo) SSL_CTX_set_min_proto_version(ctx, (uint16_t)lo);
  if (hi) SSL_CTX_set_max_proto_version(ctx, (uint16_t)hi);
  if (ciphers && ciphers->len && !SSL_CTX_set_cipher_list(ctx, tsi_cstr(ciphers))) {
    ERR_clear_error();
    return ts_str_new_lit("NO_CIPHER_MATCH");
  }
  if (curve && curve->len && strcmp(tsi_cstr(curve), "auto") != 0 &&
      !SSL_CTX_set1_curves_list(ctx, tsi_cstr(curve))) {
    ERR_clear_error();
    return ts_str_new_lit("ECDH_CURVE");
  }
  // OpenSSL's `SSL_OP_*` bits, which BoringSSL keeps the values of for the
  // ones it honours: the version switches and the server's cipher order.
  if (secure_options > 0) SSL_CTX_set_options(ctx, (uint32_t)secure_options);
  if (session_id && session_id->len) {
    size_t n = (size_t)session_id->len;
    if (n > SSL_MAX_SID_CTX_LENGTH) n = SSL_MAX_SID_CTX_LENGTH;
    SSL_CTX_set_session_id_context(ctx, (const uint8_t *)tsi_bytes(session_id), n);
  }
  if (timeout > 0) {
    SSL_CTX_set_timeout(ctx, (uint32_t)timeout);
    SSL_CTX_set_session_psk_dhe_timeout(ctx, (uint32_t)timeout);
  }
  return ts_str_new_lit("");
}

// The 48 bytes a server's session tickets are encrypted and authenticated
// with, which BoringSSL generates and rotates until a program sets its own.
TsArray *ts_tlsctx_ticket_keys(TsTlsContext *c) {
  TsArray *out = ts_array_new(1, 48, NULL);
  if (!SSL_CTX_get_tlsext_ticket_keys(c->ctx, out->data, 48)) memset(out->data, 0, 48);
  return out;
}

void ts_tlsctx_set_ticket_keys(TsTlsContext *c, TsArray *keys) {
  if (keys->len == 48) SSL_CTX_set_tlsext_ticket_keys(c->ctx, keys->data, 48);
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
  // The chain's verification result as BoringSSL left it, for the stream
  // handle under a `TLSSocket`, which decides what to do with it in
  // TypeScript as node's does.
  long verify;
  // A server's certificate callback, paused for the program's `SNICallback`:
  // 1 while it waits, 2 once the context to answer with has been named.
  int32_t cert_state;
  TsTlsContext *sni_ctx;
  // A client's newest resumable session, one reference, and whether the
  // program has been told about it.
  SSL_SESSION *session;
  int32_t session_new;
} TsTls;

static void tls_release(void *p) {
  TsTls *t = p;
  if (!t) return;
  if (t->ssl) SSL_free(t->ssl);
  if (t->ctx) ts_tlsctx_drop(t->ctx);
  if (t->sni_ctx) ts_tlsctx_drop(t->sni_ctx);
  if (t->session) SSL_SESSION_free(t->session);
  free(t);
}

// The record layer over a descriptor, under a context, with no side chosen.
static TsTls *tls_alloc(TsTlsContext *c, int fd) {
  TsTls *t = calloc(1, sizeof *t);
  if (!t) trap("out of memory starting a TLS connection");
  t->ssl = SSL_new(c->ctx);
  if (!t->ssl || !SSL_set_fd(t->ssl, fd)) {
    tls_release(t);
    ERR_clear_error();
    return NULL;
  }
  SSL_set_app_data(t->ssl, t);
  ts_tlsctx_dup(c);
  t->ctx = c;
  return t;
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
    case SSL_ERROR_WANT_X509_LOOKUP: return TS_TLS_WANT_CERT;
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
  t->verify = SSL_get_verify_result(t->ssl);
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

static int tls_pending(void *p) {
  TsTls *t = p;
  return t && t->ssl ? SSL_pending(t->ssl) : 0;
}

static int tls_session_ready(void *p) {
  TsTls *t = p;
  if (!t || !t->session_new) return 0;
  t->session_new = 0;
  return 1;
}

static const TsTlsOps TLS_OPS = {tls_read, tls_write, tls_handshake, tls_shutdown,
                                 tls_release, tls_pending, tls_session_ready};

// A client's session ticket, kept for `getSession` and the `session` event.
// The callback runs inside `SSL_read`, so it only records: the stream handle
// tells the program once the read has returned.
static int tls_new_session(SSL *ssl, SSL_SESSION *session) {
  TsTls *t = SSL_get_app_data(ssl);
  if (!t) return 0;
  if (t->session) SSL_SESSION_free(t->session);
  t->session = session;
  t->session_new = 1;
  return 1;
}

// node's `oncertcb`: the first call pauses the handshake for the program's
// `SNICallback`, and the call after `certDone` answers with the context it
// named, which carries the certificate for the name the client asked for.
static int tls_cert_cb(SSL *ssl, void *arg) {
  TsTls *t = arg;
  if (t->cert_state != 2) {
    t->cert_state = 1;
    return -1;
  }
  if (t->sni_ctx) SSL_set_SSL_CTX(ssl, t->sni_ctx->ctx);
  return 1;
}

// The client half of the record layer, for a caller that owns its own
// descriptor and drives its own readiness.
//
// `runtime/pg.c` is that caller. Postgres asks for TLS with one 8-byte packet
// before the handshake and then speaks its own protocol underneath, so what it
// needs is the state and the table and none of the socket layer around them.
// The name is what SNI carries and, with `check_host`, what the certificate is
// checked against.
static TsTls *tls_client_new(TsTlsContext *c, int fd, TsString *servername, int check_host) {
  TsTls *t = tls_alloc(c, fd);
  if (!t) return NULL;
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
    if (check_host) {
      if (literal) {
        X509_VERIFY_PARAM_set1_ip_asc(SSL_get0_param(t->ssl), name);
      } else {
        SSL_set1_host(t->ssl, name);
      }
    }
  }
  return t;
}

void *tsi_tls_client(void *context, int fd, TsString *servername,
                     const TsTlsOps **ops) {
  TsTlsContext *c = context;
  TsTls *t = tls_client_new(c, fd, servername, c->verify);
  if (t) *ops = &TLS_OPS;
  return t;
}

// The same record layer, for a server whose connections `runtime/http.c`
// accepts itself.
//
// The HTTP server owns its descriptors and its own readiness rather than going
// through a `TsWatch`, so what it needs is the state and the table and none of
// the socket layer around them. Two callers, one implementation.
void *tsi_tls_new(void *context, int fd, const TsTlsOps **ops) {
  TsTls *t = tls_alloc(context, fd);
  if (!t) return NULL;
  SSL_set_accept_state(t->ssl);
  *ops = &TLS_OPS;
  return t;
}

// ------------------------------------------------------------- the entries

// A connect, as the two halves it is: the TCP connect the socket layer
// already does, and the handshake over it once that has finished. `fetch` and
// a `WebSocket` client are the callers.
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

// The handshake's promise, forwarded to the one the caller is holding.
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
  TsTls *t = tls_client_new(c->ctx, tsi_watch_fd(w), c->servername, c->ctx->verify);
  TsPromise *hs;
  if (t) {
    tsi_watch_set_tls(w, t, &TLS_OPS);
    hs = tsi_watch_handshake(w);
  } else {
    hs = tsi_promise_for(&ts_elem_watch);
    tsi_promise_settle_error(hs, "could not start a TLS connection");
  }
  // The socket's own reference goes with the handshake's promise, which
  // settles with the same socket.
  ts_watch_drop(w);
  forward(hs, c->out);
  ts_promise_drop(hs);
}

TsPromise *tsi_tls_connect(TsString *host, double port, TsTlsContext *ctx,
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

// ---------------------------------------------------------- the properties

// The record layer a socket is under, whichever kind of socket: `net.c`'s
// watcher, or the stream handle under a `TLSSocket`. Every property below is
// read the same way off either.
static TsTls *tls_of(TsWatch *w) {
  const TsCounted *c = (const TsCounted *)(const void *)w;
  if (c && (c->kind & TS_KIND_MASK) == TS_OBJ_STREAM_WRAP) return tsi_stream_wrap_tls((const TsStreamWrap *)(const void *)w);
  return tsi_watch_tls(w);
}

// What node's `VerifyCallback` answers: every chain is let through the
// handshake, and the result is read once it has finished, so a client that
// set `rejectUnauthorized: false` still learns why its peer is unauthorized.
static int tls_accept_any(int ok, X509_STORE_CTX *ctx) {
  (void)ok;
  (void)ctx;
  return 1;
}

// `new TLSSocket(socket, options)` over the handle that socket reads through:
// the record layer goes under the same descriptor, client or server, and
// `onhandshake` hears how the handshake ended.
//
// The checks are node's. A client always asks for the server's chain and a
// server only when `requestCert` says so, which `SSL_VERIFY_FAIL_IF_NO_PEER_CERT`
// makes a requirement where `rejectUnauthorized` is set. Neither fails the
// handshake over the chain itself, and the host name is not checked here:
// `checkServerIdentity` is a function a program may replace.
//
// A client offers `session`, the bytes an earlier `getSession` answered, where
// there are any; a server with `sni` set pauses at its certificate for
// `oncert`, which answers through `ts_stream_wrap_cert_done`.
double ts_stream_wrap_start_tls(TsStreamWrap *h, TsTlsContext *c, int32_t server, TsString *servername,
                                int32_t request_cert, int32_t reject, TsArray *session, int32_t sni,
                                void *onhandshake, void *oncert, void *onsession) {
  int fd = tsi_stream_wrap_fd(h);
  if (fd < 0 || tsi_stream_wrap_tls(h)) return -EBADF;
  const TsTlsOps *ops = &TLS_OPS;
  TsTls *t = server ? tsi_tls_new(c, fd, &ops) : tls_client_new(c, fd, servername, 0);
  if (!t) return -ENOMEM;
  if (server && sni) SSL_set_cert_cb(t->ssl, tls_cert_cb, t);
  if (!server && session && session->len > 0) {
    SSL_SESSION *offered = SSL_SESSION_from_bytes((const uint8_t *)session->data, (size_t)session->len, c->ctx);
    if (offered) {
      SSL_set_session(t->ssl, offered);
      SSL_SESSION_free(offered);
    }
    ERR_clear_error();
  }
  int mode = SSL_VERIFY_NONE;
  if (!server || request_cert) mode = SSL_VERIFY_PEER;
  if (server && request_cert && reject) mode |= SSL_VERIFY_FAIL_IF_NO_PEER_CERT;
  SSL_set_verify(t->ssl, mode, mode == SSL_VERIFY_NONE ? NULL : tls_accept_any);
  // A write that has to wait is retried from the queue, which may have moved
  // it, and one record may take part of a buffer.
  SSL_set_mode(t->ssl, SSL_MODE_ENABLE_PARTIAL_WRITE | SSL_MODE_ACCEPT_MOVING_WRITE_BUFFER);
  tsi_stream_wrap_set_tls(h, t, ops, onhandshake, oncert, onsession);
  return 0;
}

// node's `certCbDone`, with the context `SNICallback` chose or the server's
// own: the paused handshake goes on and answers with its certificate.
void ts_stream_wrap_cert_done(TsStreamWrap *h, TsTlsContext *c) {
  TsTls *t = tsi_stream_wrap_tls(h);
  if (!t || t->cert_state != 1) return;
  ts_tlsctx_dup(c);
  if (t->sni_ctx) ts_tlsctx_drop(t->sni_ctx);
  t->sni_ctx = c;
  t->cert_state = 2;
  tsi_stream_wrap_tls_resume(h);
}

// node's names for the chain's verification results, which are OpenSSL's
// constants without their prefix, and OpenSSL 3's sentences for them, which
// is the library node links: BoringSSL words several of them differently.
static const struct {
  long code;
  const char *name;
  const char *text;
} VERIFY_ERRORS[] = {
    {X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT, "UNABLE_TO_GET_ISSUER_CERT", "unable to get issuer certificate"},
    {X509_V_ERR_UNABLE_TO_GET_CRL, "UNABLE_TO_GET_CRL", "unable to get certificate CRL"},
    {X509_V_ERR_UNABLE_TO_DECRYPT_CERT_SIGNATURE, "UNABLE_TO_DECRYPT_CERT_SIGNATURE", "unable to decrypt certificate's signature"},
    {X509_V_ERR_UNABLE_TO_DECRYPT_CRL_SIGNATURE, "UNABLE_TO_DECRYPT_CRL_SIGNATURE", "unable to decrypt CRL's signature"},
    {X509_V_ERR_UNABLE_TO_DECODE_ISSUER_PUBLIC_KEY, "UNABLE_TO_DECODE_ISSUER_PUBLIC_KEY", "unable to decode issuer public key"},
    {X509_V_ERR_CERT_SIGNATURE_FAILURE, "CERT_SIGNATURE_FAILURE", "certificate signature failure"},
    {X509_V_ERR_CRL_SIGNATURE_FAILURE, "CRL_SIGNATURE_FAILURE", "CRL signature failure"},
    {X509_V_ERR_CERT_NOT_YET_VALID, "CERT_NOT_YET_VALID", "certificate is not yet valid"},
    {X509_V_ERR_CERT_HAS_EXPIRED, "CERT_HAS_EXPIRED", "certificate has expired"},
    {X509_V_ERR_CRL_NOT_YET_VALID, "CRL_NOT_YET_VALID", "CRL is not yet valid"},
    {X509_V_ERR_CRL_HAS_EXPIRED, "CRL_HAS_EXPIRED", "CRL has expired"},
    {X509_V_ERR_ERROR_IN_CERT_NOT_BEFORE_FIELD, "ERROR_IN_CERT_NOT_BEFORE_FIELD", "format error in certificate's notBefore field"},
    {X509_V_ERR_ERROR_IN_CERT_NOT_AFTER_FIELD, "ERROR_IN_CERT_NOT_AFTER_FIELD", "format error in certificate's notAfter field"},
    {X509_V_ERR_ERROR_IN_CRL_LAST_UPDATE_FIELD, "ERROR_IN_CRL_LAST_UPDATE_FIELD", "format error in CRL's lastUpdate field"},
    {X509_V_ERR_ERROR_IN_CRL_NEXT_UPDATE_FIELD, "ERROR_IN_CRL_NEXT_UPDATE_FIELD", "format error in CRL's nextUpdate field"},
    {X509_V_ERR_OUT_OF_MEM, "OUT_OF_MEM", "out of memory"},
    {X509_V_ERR_DEPTH_ZERO_SELF_SIGNED_CERT, "DEPTH_ZERO_SELF_SIGNED_CERT", "self-signed certificate"},
    {X509_V_ERR_SELF_SIGNED_CERT_IN_CHAIN, "SELF_SIGNED_CERT_IN_CHAIN", "self-signed certificate in certificate chain"},
    {X509_V_ERR_UNABLE_TO_GET_ISSUER_CERT_LOCALLY, "UNABLE_TO_GET_ISSUER_CERT_LOCALLY", "unable to get local issuer certificate"},
    {X509_V_ERR_UNABLE_TO_VERIFY_LEAF_SIGNATURE, "UNABLE_TO_VERIFY_LEAF_SIGNATURE", "unable to verify the first certificate"},
    {X509_V_ERR_CERT_CHAIN_TOO_LONG, "CERT_CHAIN_TOO_LONG", "certificate chain too long"},
    {X509_V_ERR_CERT_REVOKED, "CERT_REVOKED", "certificate revoked"},
    {X509_V_ERR_INVALID_CA, "INVALID_CA", "invalid CA certificate"},
    {X509_V_ERR_PATH_LENGTH_EXCEEDED, "PATH_LENGTH_EXCEEDED", "path length constraint exceeded"},
    {X509_V_ERR_INVALID_PURPOSE, "INVALID_PURPOSE", "unsuitable certificate purpose"},
    {X509_V_ERR_CERT_UNTRUSTED, "CERT_UNTRUSTED", "certificate not trusted"},
    {X509_V_ERR_CERT_REJECTED, "CERT_REJECTED", "certificate rejected"},
    {X509_V_ERR_HOSTNAME_MISMATCH, "HOSTNAME_MISMATCH", "hostname mismatch"},
};

// `verifyError()`'s code, or the empty string where the chain verified.
TsString *ts_tls_verify_code(TsWatch *w) {
  TsTls *t = tls_of(w);
  if (!t || t->verify == X509_V_OK) return ts_str_new_lit("");
  for (size_t i = 0; i < sizeof VERIFY_ERRORS / sizeof *VERIFY_ERRORS; i++) {
    if (VERIFY_ERRORS[i].code == t->verify) return ts_str_new_lit(VERIFY_ERRORS[i].name);
  }
  return ts_str_new_lit("UNSPECIFIED");
}

TsString *ts_tls_verify_message(TsWatch *w) {
  TsTls *t = tls_of(w);
  if (!t || t->verify == X509_V_OK) return ts_str_new_lit("");
  for (size_t i = 0; i < sizeof VERIFY_ERRORS / sizeof *VERIFY_ERRORS; i++) {
    if (VERIFY_ERRORS[i].code == t->verify) return ts_str_new_lit(VERIFY_ERRORS[i].text);
  }
  return ts_str_new_lit(X509_verify_cert_error_string(t->verify));
}

int32_t ts_tls_has_peer_cert(TsWatch *w) {
  TsTls *t = tls_of(w);
  if (!t) return 0;
  X509 *x = SSL_get_peer_certificate(t->ssl);
  if (!x) return 0;
  X509_free(x);
  return 1;
}

// The name a client asked for in its hello, on the server's side, or the
// empty string where it sent none.
TsString *ts_tls_servername(TsWatch *w) {
  TsTls *t = tls_of(w);
  const char *name = t ? SSL_get_servername(t->ssl, TLSEXT_NAMETYPE_host_name) : NULL;
  return ts_str_new_lit(name ? name : "");
}

int32_t ts_tls_session_reused(TsWatch *w) {
  TsTls *t = tls_of(w);
  return t ? SSL_session_reused(t->ssl) : 0;
}

// The cipher's IETF name, which node's `getCipher().standardName` is.
TsString *ts_tls_cipher_standard(TsWatch *w) {
  TsTls *t = tls_of(w);
  const SSL_CIPHER *c = t ? SSL_get_current_cipher(t->ssl) : NULL;
  return ts_str_new_lit(c ? SSL_CIPHER_standard_name(c) : "");
}

TsString *ts_tls_alpn(TsWatch *w) {
  TsTls *t = tls_of(w);
  return ts_str_new_lit(t ? t->alpn : "");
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

// ------------------------------------------------- the whole certificate
//
// `getPeerCertificate()`, which is nineteen fields. The note this replaces
// said no one record could hold them because the field set differed per
// algorithm, and that is not what node does: every one of the nineteen is an
// own key on every certificate, in one order, and what differs is the values.
// `modulus` and `exponent` are a string for an RSA key and undefined for an
// EC one; `asn1Curve` and `nistCurve` are the other way round. So one object
// is exact, and `lib/node/tls.ts` builds it a field at a time.
//
// Every accessor here takes the socket and gives its certificate reference
// back. `SSL_get_peer_certificate` hands one over, and a program reading
// nineteen fields would otherwise leak nineteen certificates a connection.

// A string out of a run of bytes. `tsi_str_alloc` takes a block from the bump
// allocator and `tsi_str_own` one from `malloc`, and handing the wrong one
// over is a free of memory the allocator never gave.
static TsString *str_of(const char *p, size_t n) {
  char *buf = tsi_bump_k(n + 1, TS_K_STR_DATA);
  memcpy(buf, p, n);
  buf[n] = '\0';
  return tsi_str_alloc(buf, (int64_t)n);
}

static void *unk_bare(void *p) { return (void *)((uintptr_t)p & ~(uintptr_t)7); }

static int unk_slot(void *p) {
  return p ? tsi_unknown_slot[(uintptr_t)p & 7] : TSI_UNK_NULL;
}

static X509 *peer_cert(TsWatch *w) {
  TsTls *t = tls_of(w);
  return t ? SSL_get_peer_certificate(t->ssl) : NULL;
}

// Node writes a name's attributes short where OpenSSL has a short name for the
// OID and as the dotted numbers where it does not, which is `OBJ_obj2txt`'s
// own pair of modes.
static void name_key(X509_NAME_ENTRY *e, char *out, size_t n) {
  ASN1_OBJECT *obj = X509_NAME_ENTRY_get_object(e);
  int nid = OBJ_obj2nid(obj);
  const char *sn = nid == NID_undef ? NULL : OBJ_nid2sn(nid);
  if (sn) {
    snprintf(out, n, "%s", sn);
  } else {
    OBJ_obj2txt(out, (int)n, obj, 1);
  }
}

// One attribute into the map, as a string the first time and as an array the
// second: a distinguished name may carry two of the same attribute, and node
// turns the value into an array when it sees the repeat. That is the same rule
// `querystring.parse` has for a repeated key, and the same encoding under it.
static void name_add(TsMap *m, TsString *key, TsString *value) {
  uint64_t *slot = ts_map_slot(m, 0, key);
  if (!slot) {
    slot = ts_map_insert(m, 0, key);
    *slot = tsi_ptr_word(tsi_unknown(value, TSI_UNK_STR));
    return;
  }
  void *held = tsi_word_ptr(*slot);
  if (unk_slot(held) == TSI_UNK_ARR) {
    TsArray *a = unk_bare(held);
    ts_store_ptr(ts_array_push_slot(a), tsi_unknown(value, TSI_UNK_STR));
    return;
  }
  TsArray *a = ts_array_new(TS_PTR, 0, tsi_unknown_ops);
  ts_store_ptr(ts_array_push_slot(a), held);
  ts_store_ptr(ts_array_push_slot(a), tsi_unknown(value, TSI_UNK_STR));
  *slot = tsi_ptr_word(tsi_unknown(a, TSI_UNK_ARR));
}

static TsMap *name_map(X509_NAME *nm) {
  TsMap *m = ts_map_new(1, NULL, tsi_unknown_ops);
  // Node prints one of these as `[Object: null prototype] { ... }` and a
  // program can see the difference, so the bit is set rather than guessed.
  tsi_map_null_proto(m);
  if (!nm) return m;
  for (int i = 0; i < X509_NAME_entry_count(nm); i++) {
    X509_NAME_ENTRY *e = X509_NAME_get_entry(nm, i);
    char kbuf[128];
    name_key(e, kbuf, sizeof kbuf);
    ASN1_STRING *v = X509_NAME_ENTRY_get_data(e);
    unsigned char *utf8 = NULL;
    int n = ASN1_STRING_to_UTF8(&utf8, v);
    if (n < 0) continue;
    TsString *key = ts_str_new_lit(kbuf);
    TsString *val = str_of((const char *)utf8, (size_t)n);
    OPENSSL_free(utf8);
    name_add(m, key, val);
    ts_str_drop(key);
  }
  return m;
}

TsMap *ts_tls_cert_subject(TsWatch *w) {
  X509 *x = peer_cert(w);
  TsMap *m = name_map(x ? X509_get_subject_name(x) : NULL);
  if (x) X509_free(x);
  return m;
}

TsMap *ts_tls_cert_issuer(TsWatch *w) {
  X509 *x = peer_cert(w);
  TsMap *m = name_map(x ? X509_get_issuer_name(x) : NULL);
  if (x) X509_free(x);
  return m;
}

// `subjectaltname`, which node writes as one string of comma-separated
// `TYPE:value` pairs rather than as a list, and which is `GENERAL_NAME_print`
// through a memory BIO: the type prefixes are that printer's own words.
TsString *ts_tls_cert_altname(TsWatch *w) {
  X509 *x = peer_cert(w);
  if (!x) return ts_str_new_lit("");
  GENERAL_NAMES *names =
      X509_get_ext_d2i(x, NID_subject_alt_name, NULL, NULL);
  if (!names) {
    X509_free(x);
    return ts_str_new_lit("");
  }
  BIO *bio = BIO_new(BIO_s_mem());
  for (size_t i = 0; i < sk_GENERAL_NAME_num(names); i++) {
    if (i) BIO_write(bio, ", ", 2);
    GENERAL_NAME_print(bio, sk_GENERAL_NAME_value(names, i));
  }
  const uint8_t *data = NULL;
  size_t len = 0;
  BIO_mem_contents(bio, &data, &len);
  TsString *out = str_of((const char *)data, len);
  BIO_free(bio);
  GENERAL_NAMES_free(names);
  X509_free(x);
  return out;
}

// `infoAccess`, whose keys are the method's name and the location's type joined
// by " - " and whose values are always arrays: node makes an array on the first
// sighting here rather than on the second, which is the one place it differs
// from the name maps above.
TsMap *ts_tls_cert_info_access(TsWatch *w) {
  TsMap *m = ts_map_new(1, NULL, &ts_elem_array);
  tsi_map_null_proto(m);
  X509 *x = peer_cert(w);
  if (!x) return m;
  AUTHORITY_INFO_ACCESS *aia =
      X509_get_ext_d2i(x, NID_info_access, NULL, NULL);
  if (!aia) {
    X509_free(x);
    return m;
  }
  for (size_t i = 0; i < sk_ACCESS_DESCRIPTION_num(aia); i++) {
    ACCESS_DESCRIPTION *ad = sk_ACCESS_DESCRIPTION_value(aia, i);
    char method[128];
    OBJ_obj2txt(method, sizeof method, ad->method, 0);
    BIO *bio = BIO_new(BIO_s_mem());
    GENERAL_NAME_print(bio, ad->location);
    const uint8_t *data = NULL;
    size_t len = 0;
    BIO_mem_contents(bio, &data, &len);
    // `GENERAL_NAME_print` writes `URI:http://...`, and node splits that at
    // the first colon: the type joins the method in the key and the rest is
    // the value.
    size_t cut = 0;
    while (cut < len && data[cut] != ':') cut++;
    char kbuf[256];
    if (cut < len) {
      snprintf(kbuf, sizeof kbuf, "%s - %.*s", method, (int)cut,
               (const char *)data);
    } else {
      snprintf(kbuf, sizeof kbuf, "%s", method);
    }
    TsString *val = cut < len ? str_of((const char *)data + cut + 1, len - cut - 1)
                              : ts_str_new_lit("");
    BIO_free(bio);
    TsString *key = ts_str_new_lit(kbuf);
    uint64_t *slot = ts_map_slot(m, 0, key);
    if (!slot) slot = ts_map_insert(m, 0, key);
    TsArray *a = tsi_word_ptr(*slot);
    if (!a) {
      a = ts_array_new(TS_PTR, 0, &ts_elem_str);
      *slot = tsi_ptr_word(a);
    }
    ts_store_ptr(ts_array_push_slot(a), val);
    ts_str_drop(key);
  }
  AUTHORITY_INFO_ACCESS_free(aia);
  X509_free(x);
  return m;
}

int32_t ts_tls_cert_ca(TsWatch *w) {
  X509 *x = peer_cert(w);
  if (!x) return 0;
  int ca = X509_check_ca(x) > 0;
  X509_free(x);
  return ca;
}

// The public key, as node reports it: the modulus and exponent for RSA, the
// curve's two names for EC, the DER of the key itself and its size in bits.
// Each answers null where the key is of the other kind, which is the undefined
// node puts there.
static EVP_PKEY *peer_key(TsWatch *w, X509 **out) {
  X509 *x = peer_cert(w);
  *out = x;
  return x ? X509_get_pubkey(x) : NULL;
}

TsString *ts_tls_cert_modulus(TsWatch *w) {
  X509 *x = NULL;
  EVP_PKEY *k = peer_key(w, &x);
  TsString *out = NULL;
  const RSA *rsa = k ? EVP_PKEY_get0_RSA(k) : NULL;
  if (rsa) {
    char *hex = BN_bn2hex(RSA_get0_n(rsa));
    if (hex) {
      for (char *p = hex; *p; p++) {
        if (*p >= 'a' && *p <= 'f') *p = (char)(*p - 'a' + 'A');
      }
      out = ts_str_new_lit(hex);
      OPENSSL_free(hex);
    }
  }
  if (k) EVP_PKEY_free(k);
  if (x) X509_free(x);
  return out;
}

// Node writes the exponent as `0x` and the hex with no leading zero, which is
// `0x10001` for the usual one rather than `0x010001`.
TsString *ts_tls_cert_exponent(TsWatch *w) {
  X509 *x = NULL;
  EVP_PKEY *k = peer_key(w, &x);
  TsString *out = NULL;
  const RSA *rsa = k ? EVP_PKEY_get0_RSA(k) : NULL;
  if (rsa) {
    char *hex = BN_bn2hex(RSA_get0_e(rsa));
    if (hex) {
      const char *p = hex;
      while (p[0] == '0' && p[1]) p++;
      char buf[160];
      snprintf(buf, sizeof buf, "0x%s", p);
      for (char *q = buf + 2; *q; q++) {
        if (*q >= 'A' && *q <= 'F') *q = (char)(*q - 'A' + 'a');
      }
      out = ts_str_new_lit(buf);
      OPENSSL_free(hex);
    }
  }
  if (k) EVP_PKEY_free(k);
  if (x) X509_free(x);
  return out;
}

static TsString *curve_name(TsWatch *w, int nist) {
  X509 *x = NULL;
  EVP_PKEY *k = peer_key(w, &x);
  TsString *out = NULL;
  const EC_KEY *ec = k ? EVP_PKEY_get0_EC_KEY(k) : NULL;
  if (ec) {
    const EC_GROUP *g = EC_KEY_get0_group(ec);
    int nid = g ? EC_GROUP_get_curve_name(g) : NID_undef;
    const char *name =
        nid == NID_undef ? NULL : (nist ? EC_curve_nid2nist(nid) : OBJ_nid2sn(nid));
    if (name) out = ts_str_new_lit(name);
  }
  if (k) EVP_PKEY_free(k);
  if (x) X509_free(x);
  return out;
}

TsString *ts_tls_cert_asn1_curve(TsWatch *w) { return curve_name(w, 0); }
TsString *ts_tls_cert_nist_curve(TsWatch *w) { return curve_name(w, 1); }

double ts_tls_cert_bits(TsWatch *w) {
  X509 *x = NULL;
  EVP_PKEY *k = peer_key(w, &x);
  double bits = k ? (double)EVP_PKEY_bits(k) : 0;
  if (k) EVP_PKEY_free(k);
  if (x) X509_free(x);
  return bits;
}

// `pubkey`, which is the key's own DER and not the certificate's: node writes
// the SubjectPublicKeyInfo's key bytes, which for an EC key is the point.
TsArray *ts_tls_cert_pubkey(TsWatch *w) {
  X509 *x = NULL;
  EVP_PKEY *k = peer_key(w, &x);
  uint8_t *der = NULL;
  int n = k ? i2d_PublicKey(k, &der) : 0;
  TsArray *a = ts_array_new(1, n > 0 ? n : 0, NULL);
  if (n > 0) memcpy(a->data, der, (size_t)n);
  if (der) OPENSSL_free(der);
  if (k) EVP_PKEY_free(k);
  if (x) X509_free(x);
  return a;
}

TsArray *ts_tls_cert_raw(TsWatch *w) {
  X509 *x = peer_cert(w);
  uint8_t *der = NULL;
  int n = x ? i2d_X509(x, &der) : 0;
  TsArray *a = ts_array_new(1, n > 0 ? n : 0, NULL);
  if (n > 0) memcpy(a->data, der, (size_t)n);
  if (der) OPENSSL_free(der);
  if (x) X509_free(x);
  return a;
}

// `valid_from` and `valid_to`, in the words OpenSSL's own printer uses:
// `Jul 29 22:10:08 2026 GMT`. Node reads the same printer, which is why the
// month is abbreviated and the day is space-padded.
static TsString *cert_time(TsWatch *w, int to) {
  X509 *x = peer_cert(w);
  if (!x) return ts_str_new_lit("");
  BIO *bio = BIO_new(BIO_s_mem());
  ASN1_TIME_print(bio, to ? X509_get0_notAfter(x) : X509_get0_notBefore(x));
  const uint8_t *data = NULL;
  size_t len = 0;
  BIO_mem_contents(bio, &data, &len);
  TsString *out = str_of((const char *)data, len);
  BIO_free(bio);
  X509_free(x);
  return out;
}

TsString *ts_tls_cert_valid_from(TsWatch *w) { return cert_time(w, 0); }
TsString *ts_tls_cert_valid_to(TsWatch *w) { return cert_time(w, 1); }

// The three fingerprints, which are a digest of the certificate's DER written
// as upper-case hex with a colon between the bytes.
TsString *ts_tls_cert_fingerprint(TsWatch *w, double bits) {
  X509 *x = peer_cert(w);
  if (!x) return ts_str_new_lit("");
  const EVP_MD *md = bits == 512   ? EVP_sha512()
                     : bits == 256 ? EVP_sha256()
                                   : EVP_sha1();
  uint8_t out[EVP_MAX_MD_SIZE];
  unsigned n = 0;
  X509_digest(x, md, out, &n);
  X509_free(x);
  char buf[EVP_MAX_MD_SIZE * 3];
  static const char HEX[] = "0123456789ABCDEF";
  for (unsigned i = 0; i < n; i++) {
    if (i) buf[i * 3 - 1] = ':';
    buf[i * 3] = HEX[out[i] >> 4];
    buf[i * 3 + 1] = HEX[out[i] & 15];
  }
  return str_of(buf, n ? (size_t)(n * 3 - 1) : 0);
}

// `serialNumber`, which node writes as upper-case hex with no separators and
// with the leading zero a signed integer's first byte carries.
// `i2s_ASN1_INTEGER` writes the same digits with an `0x` in front and in lower
// case, so this is that string with the prefix dropped and the letters raised
// rather than a second conversion.
TsString *ts_tls_cert_serial(TsWatch *w) {
  X509 *x = peer_cert(w);
  if (!x) return ts_str_new_lit("");
  char *hex = i2s_ASN1_INTEGER(NULL, X509_get_serialNumber(x));
  const char *p = hex ? hex : "";
  if (p[0] == '0' && (p[1] == 'x' || p[1] == 'X')) p += 2;
  char buf[128];
  size_t n = strlen(p);
  if (n >= sizeof buf) n = sizeof buf - 1;
  for (size_t i = 0; i < n; i++) {
    char c = p[i];
    buf[i] = (c >= 'a' && c <= 'f') ? (char)(c - 'a' + 'A') : c;
  }
  TsString *out = str_of(buf, n);
  if (hex) OPENSSL_free(hex);
  X509_free(x);
  return out;
}

// `ext_key_usage`, as the dotted OIDs rather than the names: node writes the
// numbers here even where OpenSSL has a short name, which is the opposite of
// what it does for a name's attributes.
TsArray *ts_tls_cert_ext_key_usage(TsWatch *w) {
  TsArray *a = ts_array_new(TS_PTR, 0, &ts_elem_str);
  X509 *x = peer_cert(w);
  if (!x) return a;
  EXTENDED_KEY_USAGE *eku = X509_get_ext_d2i(x, NID_ext_key_usage, NULL, NULL);
  if (!eku) {
    X509_free(x);
    return a;
  }
  for (size_t i = 0; i < sk_ASN1_OBJECT_num(eku); i++) {
    char buf[128];
    OBJ_obj2txt(buf, sizeof buf, sk_ASN1_OBJECT_value(eku, i), 1);
    ts_store_ptr(ts_array_push_slot(a), ts_str_new_lit(buf));
  }
  EXTENDED_KEY_USAGE_free(eku);
  X509_free(x);
  return a;
}

// ------------------------------------------------------------- the anchors

// The roots this build trusts, as the PEM texts they are stored in.
//
// Node's `rootCertificates` is the list it bundles; this is the store the
// platform keeps, which is the same divergence `ROADMAP.md` names for
// verification itself. A machine with no store answers an empty array rather
// than throwing: the question is what is trusted, and the answer is nothing.
TsArray *ts_tls_root_certificates(void) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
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
      ts_store_ptr(ts_array_push_slot(out), tsi_str_known(copy, (int64_t)len, (int64_t)len));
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
  // The ticket the server sent, where it sent one: a TLS 1.3 session read off
  // the connection before its ticket has arrived resumes nothing.
  SSL_SESSION *sess = t->session ? (SSL_SESSION_up_ref(t->session), t->session) : SSL_get1_session(t->ssl);
  if (sess && !SSL_SESSION_is_resumable(sess)) {
    SSL_SESSION_free(sess);
    sess = NULL;
  }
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

TsArray *ts_tls_get_finished(TsWatch *w) {
  TsTls *t = tls_of(w);
  if (!t || !t->ssl) return ts_array_new(1, 0, NULL);
  unsigned char buf[128];
  size_t n = SSL_get_finished(t->ssl, buf, sizeof buf);
  if (n == 0) return ts_array_new(1, 0, NULL);
  if (n > sizeof buf) n = sizeof buf;
  TsArray *out = ts_array_new(1, (int64_t)n, NULL);
  memcpy(out->data, buf, n);
  return out;
}

TsArray *ts_tls_get_peer_finished(TsWatch *w) {
  TsTls *t = tls_of(w);
  if (!t || !t->ssl) return ts_array_new(1, 0, NULL);
  unsigned char buf[128];
  size_t n = SSL_get_peer_finished(t->ssl, buf, sizeof buf);
  if (n == 0) return ts_array_new(1, 0, NULL);
  if (n > sizeof buf) n = sizeof buf;
  TsArray *out = ts_array_new(1, (int64_t)n, NULL);
  memcpy(out->data, buf, n);
  return out;
}

TsArray *ts_tls_export_keying_material(TsWatch *w, double length, TsString *label,
                                       TsArray *context, int32_t has_context) {
  TsTls *t = tls_of(w);
  int64_t len = (int64_t)length;
  if (!t || !t->ssl || len <= 0) return ts_array_new(1, 0, NULL);
  TsArray *out = ts_array_new(1, len, NULL);
  const char *lbl = label ? ts_str_flatten(label) : "";
  size_t lbl_len = label ? (size_t)label->len : 0;
  const uint8_t *ctx_p = (has_context && context && context->len > 0)
                             ? (const uint8_t *)context->data
                             : NULL;
  size_t ctx_n = (has_context && context && context->len > 0)
                     ? (size_t)context->len
                     : 0;
  int ok = SSL_export_keying_material(t->ssl, (uint8_t *)out->data, (size_t)len,
                                      lbl, lbl_len, ctx_p, ctx_n, has_context ? 1 : 0);
  if (!ok) {
    ERR_clear_error();
    ts_array_drop(out);
    return ts_array_new(1, 0, NULL);
  }
  return out;
}

TsArray *ts_tls_get_ticket(TsWatch *w) {
  TsTls *t = tls_of(w);
  if (!t || !t->ssl) return ts_array_new(1, 0, NULL);
  SSL_SESSION *sess = t->session ? (SSL_SESSION_up_ref(t->session), t->session) : SSL_get1_session(t->ssl);
  if (!sess) return ts_array_new(1, 0, NULL);
  const uint8_t *ticket = NULL;
  size_t len = 0;
  SSL_SESSION_get0_ticket(sess, &ticket, &len);
  TsArray *out = ts_array_new(1, (int64_t)len, NULL);
  if (len && ticket) memcpy(out->data, ticket, len);
  SSL_SESSION_free(sess);
  return out;
}

TsArray *ts_tls_local_cert_raw(TsWatch *w) {
  TsTls *t = tls_of(w);
  if (!t || !t->ssl) return ts_array_new(1, 0, NULL);
  X509 *cert = SSL_get_certificate(t->ssl);
  if (!cert) return ts_array_new(1, 0, NULL);
  int len = i2d_X509(cert, NULL);
  if (len <= 0) return ts_array_new(1, 0, NULL);
  TsArray *out = ts_array_new(1, (int64_t)len, NULL);
  unsigned char *p = (unsigned char *)out->data;
  i2d_X509(cert, &p);
  return out;
}
