// `node:crypto` and the Web Crypto surface beside it, over BoringSSL.
//
// The design point is the boundary rather than the primitive. Every engine
// runs the same instructions underneath: measured in C on this machine,
// BoringSSL, OpenSSL and a hand-written SHA-NI kernel all hash a megabyte at
// about 2,590 MB/s, because `sha256rnds2` sets the number and SHA-256 on one
// stream is serial. What separates the engines is what they do around the
// call. Node hashes two million 64-byte messages in 1,176 ms and bun in 345,
// where the same BoringSSL call in C takes 105: the rest is a JavaScript
// object per digest, a Buffer wrapped around the result, and a dispatch
// through a provider table.
//
// So nothing here allocates a context per call. `ts_crypto_hash_*` runs the
// one-shot BoringSSL entry points, which write into a stack buffer, and the
// only heap object is the answer the program asked for.
#include "rt.h"
#include "collections.h"
#include "except.h"
#include "text.h"

#include <openssl/crypto.h>
#include <openssl/digest.h>
#include <openssl/hmac.h>
#include <openssl/mem.h>
#include <openssl/rand.h>
#include <openssl/sha.h>

// `runtime/bytes.c`'s, which is what `Buffer.toString("base64")` already
// writes with. A digest spelled in base64 is the same encoding, so it is the
// same encoder rather than a second one here.
TsString *ts_bytes_to_base64(TsArray *a, int32_t url, int32_t omit_padding);

// ------------------------------------------------------------------ digests

// The algorithm names node accepts, mapped to BoringSSL's descriptors.
//
// Node takes whatever its OpenSSL knows and normalises case; this takes the
// set it implements and refuses the rest by name, which is the contract. A
// name that is not here is an `Error` naming it rather than a different digest
// computed quietly.
static const EVP_MD *digest_for(TsString *alg) {
  const char *n = ts_str_flatten(alg);
  int64_t len = alg->len;
#define TS_ALG(lit, md)                                            \
  if (len == (int64_t)(sizeof(lit) - 1) && memcmp(n, lit, sizeof(lit) - 1) == 0) return md
  TS_ALG("sha256", EVP_sha256());
  TS_ALG("sha512", EVP_sha512());
  TS_ALG("sha384", EVP_sha384());
  TS_ALG("sha224", EVP_sha224());
  TS_ALG("sha1", EVP_sha1());
  TS_ALG("md5", EVP_md5());
  TS_ALG("sha-256", EVP_sha256());
  TS_ALG("sha-512", EVP_sha512());
  TS_ALG("sha-384", EVP_sha384());
  TS_ALG("sha-1", EVP_sha1());
#undef TS_ALG
  // No SHA-3 and no BLAKE2: BoringSSL's `digest.h` declares neither, so a
  // program asking for one is refused by name rather than given a different
  // digest.
  return NULL;
}

[[noreturn]] static void unknown_digest(TsString *alg) {
  char msg[128];
  const char *n = ts_str_flatten(alg);
  int64_t len = alg->len > 64 ? 64 : alg->len;
  int k = snprintf(msg, sizeof msg, "Digest method not supported: %.*s", (int)len, n);
  (void)k;
  tsi_throw_named("Error", msg);
}

// One digest, computed where the caller asked for it. `EVP_Digest` is the
// one-shot: no context is allocated and nothing is freed afterwards.
static int64_t digest_into(TsString *alg, const void *data, size_t len,
                           unsigned char out[EVP_MAX_MD_SIZE]) {
  const EVP_MD *md = digest_for(alg);
  if (md == NULL) unknown_digest(alg);
  unsigned int n = 0;
  if (!EVP_Digest(data, len, out, &n, md, NULL)) {
    tsi_throw_named("Error", "digest failed");
  }
  return (int64_t)n;
}

static const char HEXD[] = "0123456789abcdef";

static TsString *hex_of(const unsigned char *d, int64_t n) {
  char *out = tsi_bump_k((size_t)n * 2 + 1, TS_K_STR_DATA);
  for (int64_t i = 0; i < n; i++) {
    out[i * 2] = HEXD[d[i] >> 4];
    out[i * 2 + 1] = HEXD[d[i] & 15];
  }
  out[n * 2] = 0;
  return tsi_str_known(out, n * 2, n * 2);
}

// `crypto.hash(alg, data)`, whose default output encoding is hex.
TsString *ts_crypto_hash_hex(TsString *alg, TsArray *data) {
  unsigned char d[EVP_MAX_MD_SIZE];
  int64_t n = digest_into(alg, data->data, (size_t)data->len, d);
  return hex_of(d, n);
}

TsString *ts_crypto_hash_str_hex(TsString *alg, TsString *data) {
  unsigned char d[EVP_MAX_MD_SIZE];
  const char *s = ts_str_flatten(data);
  int64_t n = digest_into(alg, s, (size_t)data->len, d);
  return hex_of(d, n);
}

// The same, answering the bytes rather than their spelling, which is what
// `crypto.hash(alg, data, "buffer")` and `subtle.digest` both want.
TsArray *ts_crypto_hash_bytes(TsString *alg, TsArray *data) {
  unsigned char d[EVP_MAX_MD_SIZE];
  int64_t n = digest_into(alg, data->data, (size_t)data->len, d);
  TsArray *out = ts_array_new(1, n, NULL);
  memcpy(out->data, d, (size_t)n);
  return out;
}

TsArray *ts_crypto_hash_str_bytes(TsString *alg, TsString *data) {
  unsigned char d[EVP_MAX_MD_SIZE];
  const char *s = ts_str_flatten(data);
  int64_t n = digest_into(alg, s, (size_t)data->len, d);
  TsArray *out = ts_array_new(1, n, NULL);
  memcpy(out->data, d, (size_t)n);
  return out;
}

// ------------------------------------------------------------------- random

// `RAND_bytes` is BoringSSL's, which draws from the kernel and keeps a
// per-thread buffered generator behind it. There is nothing to seed and
// nothing to initialise.
TsArray *ts_crypto_random_bytes(double count) {
  if (!(count >= 0) || count > 2147483647.0) {
    tsi_throw_named("RangeError", "The value of \"size\" is out of range");
  }
  int64_t n = (int64_t)count;
  TsArray *out = ts_array_new(1, n, NULL);
  if (n > 0 && !RAND_bytes((unsigned char *)out->data, (size_t)n)) {
    ts_array_drop(out);
    tsi_throw_named("Error", "random bytes are not available");
  }
  return out;
}

// `crypto.getRandomValues`, which fills what it is given and answers it. The
// specification caps a single call at 65,536 bytes and throws past it, which
// is observable and so is kept.
TsArray *ts_crypto_random_fill(TsArray *a) {
  if (a->len > 65536) {
    tsi_throw_named("QuotaExceededError",
                    "The requested length exceeds 65,536 bytes");
  }
  if (a->len > 0 && !RAND_bytes((unsigned char *)a->data, (size_t)a->len)) {
    tsi_throw_named("Error", "random bytes are not available");
  }
  // The caller owns what comes back, and what comes back is the argument
  // rather than a copy, so a reference has to be handed over with it. Without
  // this the caller's release drops the array the caller still holds, which
  // showed up as a corrupted length and then a heap abort.
  ts_array_dup(a);
  return a;
}

// A version 4 UUID, formatted where its bytes are.
//
// Sixteen random bytes with the version and variant nibbles overwritten, which
// is what node and every other implementation does. The formatting is a table
// lookup rather than `snprintf`, which was 300 nanoseconds of the 340 a UUID
// used to cost elsewhere in this runtime.
TsString *ts_crypto_random_uuid(void) {
  unsigned char b[16];
  if (!RAND_bytes(b, sizeof b)) {
    tsi_throw_named("Error", "random bytes are not available");
  }
  b[6] = (unsigned char)((b[6] & 0x0f) | 0x40);
  b[8] = (unsigned char)((b[8] & 0x3f) | 0x80);
  char *out = tsi_bump_k(37, TS_K_STR_DATA);
  static const int GROUPS[5] = {4, 2, 2, 2, 6};
  int si = 0, bi = 0;
  for (int g = 0; g < 5; g++) {
    if (g > 0) out[si++] = '-';
    for (int k = 0; k < GROUPS[g]; k++) {
      out[si++] = HEXD[b[bi] >> 4];
      out[si++] = HEXD[b[bi] & 15];
      bi++;
    }
  }
  out[36] = 0;
  return tsi_str_known(out, 36, 36);
}

// ---------------------------------------------------------------- comparison

// `timingSafeEqual`, which is the whole point of having it: the comparison
// takes the same time whatever the contents, so a caller cannot learn a secret
// by measuring. Node throws when the lengths differ rather than answering
// false, because a length is not secret and a mismatch there is a bug.
int32_t ts_crypto_timing_safe_equal(TsArray *a, TsArray *b) {
  if (a->len != b->len) {
    tsi_throw_named("RangeError",
                    "Input buffers must have the same byte length");
  }
  if (a->len == 0) return 1;
  return CRYPTO_memcmp(a->data, b->data, (size_t)a->len) == 0 ? 1 : 0;
}

// --------------------------------------------------- streaming hash and hmac

// `createHash(alg).update(x).digest()`, which is what most code writes.
//
// One object over both, because the two differ in which BoringSSL context
// they hold and in nothing else a caller can see. `update` and `digest` are
// one implementation each rather than two that would drift.
//
// The one-shot chain does not reach here at all: `createHash(a).update(b)
// .digest()` written as one expression is reduced to `EVP_Digest` by
// `src/build/lower/crypto.rs`, so a context is allocated only where the
// program keeps the object and feeds it more than once.
typedef struct TsHash {
  int32_t rc;
  int32_t kind;
  const EVP_MD *md;
  // Exactly one of these is set. `EVP_MD_CTX` for a digest, `HMAC_CTX` for a
  // keyed one; BoringSSL has no single context that does both.
  EVP_MD_CTX *ctx;
  HMAC_CTX *hctx;
} TsHash;

void ts_hash_dup(void *p) {
  TsHash *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("dup of a hash whose count is already negative", h);
  if (h->kind != TS_OBJ_HASH)
    rc_fail("dup of a hash with a corrupt kind, probably already freed", h);
#endif
  h->rc++;
}

void ts_hash_drop(void *p) {
  TsHash *h = p;
  if (!h || h->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (h->rc < 0) rc_fail("drop of a hash whose count is already negative", h);
  if (h->kind != TS_OBJ_HASH)
    rc_fail("drop of a hash with a corrupt kind, probably already freed", h);
#endif
  if (--h->rc > 0) return;
  if (h->ctx) EVP_MD_CTX_free(h->ctx);
  if (h->hctx) HMAC_CTX_free(h->hctx);
  ts_free(h, (int64_t)sizeof(TsHash));
}

TS_ELEM_OPS(ts_elem_hash, void, ts_hash_dup, ts_hash_drop);

static TsHash *hash_alloc(const EVP_MD *md) {
  TsHash *h = ts_alloc((int64_t)sizeof(TsHash));
  memset(h, 0, sizeof *h);
  h->rc = 1;
  h->kind = TS_OBJ_HASH;
  h->md = md;
  return h;
}

// A digest whose `digest` has already been called. Node keeps the object and
// throws on the next use rather than answering the same bytes again, and a
// program can see the difference, so the freed context is the flag.
[[noreturn]] static void already_called(void) {
  tsi_throw_named("Error", "Digest already called");
}

void *ts_hash_new(TsString *alg) {
  const EVP_MD *md = digest_for(alg);
  if (md == NULL) unknown_digest(alg);
  TsHash *h = hash_alloc(md);
  h->ctx = EVP_MD_CTX_new();
  if (h->ctx == NULL || !EVP_DigestInit_ex(h->ctx, md, NULL)) {
    ts_hash_drop(h);
    tsi_throw_named("Error", "digest failed");
  }
  return h;
}

static void *hmac_new(TsString *alg, const void *key, size_t len) {
  const EVP_MD *md = digest_for(alg);
  if (md == NULL) unknown_digest(alg);
  TsHash *h = hash_alloc(md);
  h->hctx = HMAC_CTX_new();
  // A zero-length key is legal and is what an empty string gives, but
  // `HMAC_Init_ex` reads the pointer whatever the length, so it gets one.
  static const unsigned char empty[1] = {0};
  if (h->hctx == NULL || !HMAC_Init_ex(h->hctx, key ? key : empty, len, md, NULL)) {
    ts_hash_drop(h);
    tsi_throw_named("Error", "hmac failed");
  }
  return h;
}

void *ts_hmac_new(TsString *alg, TsArray *key) {
  return hmac_new(alg, key->data, (size_t)key->len);
}

void *ts_hmac_new_str(TsString *alg, TsString *key) {
  return hmac_new(alg, ts_str_flatten(key), (size_t)key->len);
}

static void hash_feed(TsHash *h, const void *data, size_t len) {
  if (h->ctx == NULL && h->hctx == NULL) already_called();
  int ok = h->ctx ? EVP_DigestUpdate(h->ctx, data, len)
                  : HMAC_Update(h->hctx, (const uint8_t *)data, len);
  if (!ok) tsi_throw_named("Error", "digest failed");
}

// `update` answers the object it was called on, so the caller's release has to
// have something to release: without the dup it frees what the caller still
// holds. `ts_crypto_random_fill` has the same shape and the same comment.
void *ts_hash_update(TsHash *h, TsArray *data) {
  hash_feed(h, data->data, (size_t)data->len);
  ts_hash_dup(h);
  return h;
}

void *ts_hash_update_str(TsHash *h, TsString *data) {
  hash_feed(h, ts_str_flatten(data), (size_t)data->len);
  ts_hash_dup(h);
  return h;
}

// The bytes, and the context given back with them: node's `digest` finalises
// the object, and holding a context whose state can no longer be used would be
// the only allocation this file makes that outlives its use.
static int64_t hash_final(TsHash *h, unsigned char out[EVP_MAX_MD_SIZE]) {
  unsigned int n = 0;
  int ok;
  if (h->ctx) {
    ok = EVP_DigestFinal_ex(h->ctx, out, &n);
    EVP_MD_CTX_free(h->ctx);
    h->ctx = NULL;
  } else if (h->hctx) {
    ok = HMAC_Final(h->hctx, out, &n);
    HMAC_CTX_free(h->hctx);
    h->hctx = NULL;
  } else {
    already_called();
  }
  if (!ok) tsi_throw_named("Error", "digest failed");
  return (int64_t)n;
}

TsArray *ts_hash_digest(TsHash *h) {
  unsigned char d[EVP_MAX_MD_SIZE];
  int64_t n = hash_final(h, d);
  TsArray *out = ts_array_new(1, n, NULL);
  memcpy(out->data, d, (size_t)n);
  return out;
}

// The spelling, for the three encodings a digest is written in. Anything else
// is refused by the declared parameter type rather than here, so this sees
// only these three.
TsString *ts_hash_digest_enc(TsHash *h, TsString *enc) {
  unsigned char d[EVP_MAX_MD_SIZE];
  int64_t n = hash_final(h, d);
  const char *e = ts_str_flatten(enc);
  if (enc->len == 3 && memcmp(e, "hex", 3) == 0) return hex_of(d, n);
  TsArray *bytes = ts_array_new(1, n, NULL);
  memcpy(bytes->data, d, (size_t)n);
  // `base64url` is written without padding, which is what node's own
  // `digest("base64url")` answers and what `Buffer.toString` does too.
  int url = enc->len == 9;
  TsString *out = ts_bytes_to_base64(bytes, url, url);
  ts_array_drop(bytes);
  return out;
}

// `hash.copy()`, which forks the state so a common prefix is hashed once.
void *ts_hash_copy(TsHash *h) {
  if (h->ctx == NULL && h->hctx == NULL) already_called();
  TsHash *c = hash_alloc(h->md);
  if (h->ctx) {
    c->ctx = EVP_MD_CTX_new();
    if (c->ctx == NULL || !EVP_MD_CTX_copy_ex(c->ctx, h->ctx)) {
      ts_hash_drop(c);
      tsi_throw_named("Error", "digest failed");
    }
  } else {
    c->hctx = HMAC_CTX_new();
    if (c->hctx == NULL || !HMAC_CTX_copy_ex(c->hctx, h->hctx)) {
      ts_hash_drop(c);
      tsi_throw_named("Error", "hmac failed");
    }
  }
  return c;
}
