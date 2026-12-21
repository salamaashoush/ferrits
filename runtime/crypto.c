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

#include <math.h>
#include <openssl/crypto.h>
#include <openssl/digest.h>
#include <openssl/cipher.h>
#include <openssl/err.h>
#include <strings.h>
#include <openssl/evp.h>
#include <openssl/hmac.h>
#include <openssl/mem.h>
#include <openssl/rand.h>
#include <openssl/rsa.h>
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
  // Every spelling node's OpenSSL gives these, compared without case as it
  // compares them.
  static const struct {
    const char *name;
    const EVP_MD *(*md)(void);
  } names[] = {
      {"sha256", EVP_sha256}, {"sha-256", EVP_sha256}, {"sha2-256", EVP_sha256},
      {"rsa-sha256", EVP_sha256}, {"sha256withrsaencryption", EVP_sha256},
      {"sha512", EVP_sha512}, {"sha-512", EVP_sha512}, {"sha2-512", EVP_sha512},
      {"rsa-sha512", EVP_sha512}, {"sha512withrsaencryption", EVP_sha512},
      {"sha384", EVP_sha384}, {"sha-384", EVP_sha384}, {"sha2-384", EVP_sha384},
      {"rsa-sha384", EVP_sha384}, {"sha384withrsaencryption", EVP_sha384},
      {"sha224", EVP_sha224}, {"sha-224", EVP_sha224}, {"sha2-224", EVP_sha224},
      {"rsa-sha224", EVP_sha224}, {"sha224withrsaencryption", EVP_sha224},
      {"sha512-256", EVP_sha512_256}, {"sha-512/256", EVP_sha512_256},
      {"sha2-512/256", EVP_sha512_256}, {"rsa-sha512/256", EVP_sha512_256},
      {"sha512-256withrsaencryption", EVP_sha512_256},
      {"sha1", EVP_sha1}, {"sha-1", EVP_sha1}, {"rsa-sha1", EVP_sha1}, {"ssl3-sha1", EVP_sha1},
      {"sha1withrsaencryption", EVP_sha1}, {"rsa-sha1-2", EVP_sha1},
      {"md5", EVP_md5}, {"rsa-md5", EVP_md5}, {"ssl3-md5", EVP_md5},
      {"md5withrsaencryption", EVP_md5}, {"md5-sha1", EVP_md5_sha1},
  };
  for (size_t i = 0; i < sizeof names / sizeof names[0]; i++) {
    if ((int64_t)strlen(names[i].name) == len && strncasecmp(n, names[i].name, (size_t)len) == 0)
      return names[i].md();
  }
  // No SHA-3, no BLAKE2, no RIPEMD-160 and no SM3: BoringSSL's `digest.h`
  // declares none of them, so a program asking for one is refused by name
  // rather than given a different digest.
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
  const char *s = tsi_utf8(data);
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
  const char *s = tsi_utf8(data);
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
// `crates/ferrits/src/build/lower/crypto.rs`, so a context is allocated only where the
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
  hash_feed(h, tsi_utf8(data), (size_t)data->len);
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

// --------------------------------------------------------------- key stretch

// PBKDF2, which is `subtle.deriveBits` without the promise or the key object.
// Node's synchronous name is what most code that hashes a password writes.
TsArray *ts_crypto_pbkdf2(TsString *password, TsArray *salt, double iterations,
                          double keylen, TsString *alg) {
  const EVP_MD *md = digest_for(alg);
  if (md == NULL) unknown_digest(alg);
  if (!(iterations >= 1) || iterations > 2147483647.0) {
    tsi_throw_named("RangeError", "The value of \"iterations\" is out of range");
  }
  if (!(keylen >= 0) || keylen > 2147483647.0) {
    tsi_throw_named("RangeError", "The value of \"keylen\" is out of range");
  }
  int64_t n = (int64_t)keylen;
  TsArray *out = ts_array_new(1, n, NULL);
  const char *p = ts_str_flatten(password);
  if (!PKCS5_PBKDF2_HMAC(p, (size_t)password->len,
                         (const uint8_t *)salt->data, (size_t)salt->len,
                         (uint32_t)iterations, md, (size_t)n,
                         (uint8_t *)out->data)) {
    ts_array_drop(out);
    tsi_throw_named("Error", "key derivation failed");
  }
  return out;
}

// --------------------------------------------------------------- random ints

// `randomInt(min, max)`, whose contract is that every value in the half-open
// range is equally likely. Taking a modulus of a random word is not that: the
// low values get one extra draw each whenever the range does not divide the
// word, which is a bias a program cannot see and cannot correct for.
//
// So the draw is rejected and retried above the largest multiple of the range
// that fits. Node does the same and for the same reason.
double ts_crypto_random_int(double min, double max) {
  if (!(min < max)) {
    tsi_throw_named("ERR_OUT_OF_RANGE",
                    "The value of \"max\" is out of range. It must be greater than "
                    "the value of \"min\"");
  }
  if (min != (double)(int64_t)min || max != (double)(int64_t)max) {
    tsi_throw_named("ERR_OUT_OF_RANGE", "The value of \"min\" is out of range");
  }
  // Node's own cap: the range has to fit in 48 bits, which is what its
  // `randomInt` documents and refuses past.
  double span = max - min;
  if (span > 281474976710655.0) {
    tsi_throw_named("ERR_OUT_OF_RANGE",
                    "The value of \"max - min\" is out of range. It must be <= "
                    "281474976710655");
  }
  uint64_t range = (uint64_t)span;
  // The largest multiple of `range` a 64-bit draw can reach. Anything at or
  // above it is thrown away, which is at most one draw in two.
  uint64_t limit = UINT64_MAX - (UINT64_MAX % range) - 1;
  uint64_t v;
  do {
    if (!RAND_bytes((unsigned char *)&v, sizeof v)) {
      tsi_throw_named("Error", "random bytes are not available");
    }
  } while (v > limit);
  return min + (double)(v % range);
}

// ------------------------------------------------- streaming cipher and decipher

// `createCipheriv(alg, key, iv).update(a).update(b).final()`, which is node's
// shape for a transform that does not fit in memory at once.
//
// The same object either way, as `Hash` and `Hmac` are: which direction it
// goes is one flag, and every member below is one implementation rather than
// two that would drift. What it is not is `subtle.encrypt`, which takes the
// whole message and answers the whole answer; a stream has to hold a partial
// block, which is what `EVP_CIPHER_CTX` does and what makes this an object.
typedef struct TsCipher {
  int32_t rc;
  int32_t kind;
  int32_t encrypting;
  int32_t finished;
  // Whether this mode authenticates, which decides whether `getAuthTag` and
  // `setAuthTag` are meaningful and whether `final` can fail on the contents.
  int32_t aead;
  int32_t tag_len;
  EVP_CIPHER_CTX *ctx;
  // The tag: produced by `final` when encrypting, and given by `setAuthTag`
  // before it when decrypting.
  unsigned char tag[16];
  int32_t have_tag;
} TsCipher;

void ts_cipher_dup(void *p) {
  TsCipher *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("dup of a cipher whose count is already negative", c);
  if (c->kind != TS_OBJ_CIPHER)
    rc_fail("dup of a cipher with a corrupt kind, probably already freed", c);
#endif
  c->rc++;
}

void ts_cipher_drop(void *p) {
  TsCipher *c = p;
  if (!c || c->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (c->rc < 0) rc_fail("drop of a cipher whose count is already negative", c);
  if (c->kind != TS_OBJ_CIPHER)
    rc_fail("drop of a cipher with a corrupt kind, probably already freed", c);
#endif
  if (--c->rc > 0) return;
  if (c->ctx) EVP_CIPHER_CTX_free(c->ctx);
  ts_free(c, (int64_t)sizeof(TsCipher));
}

TS_ELEM_OPS(ts_elem_cipher, void, ts_cipher_dup, ts_cipher_drop);

// The cipher names node accepts, mapped to BoringSSL's. The set is the one
// this runtime implements and a name outside it is refused by name, which is
// the same contract `digest_for` keeps: node takes whatever its OpenSSL knows.
static const EVP_CIPHER *cipher_for(TsString *alg, int *aead) {
  const char *n = ts_str_flatten(alg);
  int64_t len = alg->len;
  *aead = 0;
#define TS_CIPH(lit, c, is_aead)                                    \
  if (len == (int64_t)(sizeof(lit) - 1) && memcmp(n, lit, sizeof(lit) - 1) == 0) { \
    *aead = (is_aead);                                              \
    return c;                                                       \
  }
  TS_CIPH("aes-128-gcm", EVP_aes_128_gcm(), 1);
  TS_CIPH("aes-192-gcm", EVP_aes_192_gcm(), 1);
  TS_CIPH("aes-256-gcm", EVP_aes_256_gcm(), 1);
  TS_CIPH("aes-128-cbc", EVP_aes_128_cbc(), 0);
  TS_CIPH("aes-192-cbc", EVP_aes_192_cbc(), 0);
  TS_CIPH("aes-256-cbc", EVP_aes_256_cbc(), 0);
  TS_CIPH("aes-128-ctr", EVP_aes_128_ctr(), 0);
  TS_CIPH("aes-192-ctr", EVP_aes_192_ctr(), 0);
  TS_CIPH("aes-256-ctr", EVP_aes_256_ctr(), 0);
#undef TS_CIPH
  return NULL;
}

[[noreturn]] static void unknown_cipher(TsString *alg) {
  char msg[128];
  const char *n = ts_str_flatten(alg);
  int64_t len = alg->len > 64 ? 64 : alg->len;
  snprintf(msg, sizeof msg, "Unknown cipher: %.*s", (int)len, n);
  tsi_throw_named("Error", msg);
}

void *ts_cipher_new(TsString *alg, TsArray *key, TsArray *iv, int32_t encrypting) {
  int aead = 0;
  const EVP_CIPHER *c = cipher_for(alg, &aead);
  if (c == NULL) unknown_cipher(alg);
  if (key->len != (int64_t)EVP_CIPHER_key_length(c)) {
    tsi_throw_named("RangeError", "Invalid key length");
  }
  // GCM takes any nonce length and names 12 bytes as the one to use; the block
  // modes take exactly the block size. Node refuses a wrong one rather than
  // padding it, and so does this.
  if (!aead && iv->len != (int64_t)EVP_CIPHER_iv_length(c)) {
    tsi_throw_named("RangeError", "Invalid initialization vector");
  }
  if (aead && iv->len == 0) {
    tsi_throw_named("RangeError", "Invalid initialization vector");
  }
  TsCipher *x = ts_alloc((int64_t)sizeof(TsCipher));
  memset(x, 0, sizeof *x);
  x->rc = 1;
  x->kind = TS_OBJ_CIPHER;
  x->encrypting = encrypting ? 1 : 0;
  x->aead = aead;
  x->tag_len = 16;
  x->ctx = EVP_CIPHER_CTX_new();
  int ok = x->ctx != NULL;
  if (ok && aead) {
    ok = EVP_CipherInit_ex(x->ctx, c, NULL, NULL, NULL, x->encrypting)
         && EVP_CIPHER_CTX_ctrl(x->ctx, EVP_CTRL_AEAD_SET_IVLEN, (int)iv->len, NULL)
         && EVP_CipherInit_ex(x->ctx, NULL, NULL, (const unsigned char *)key->data,
                              (const unsigned char *)iv->data, x->encrypting);
  } else if (ok) {
    ok = EVP_CipherInit_ex(x->ctx, c, NULL, (const unsigned char *)key->data,
                           (const unsigned char *)iv->data, x->encrypting);
  }
  if (!ok) {
    ts_cipher_drop(x);
    tsi_throw_named("Error", "the cipher could not be started");
  }
  return x;
}

// `update(data)`, which answers whatever whole blocks came out of it. A block
// mode holds back a partial block, so this is routinely shorter than what went
// in and is empty for the first short write.
TsArray *ts_cipher_update(TsCipher *c, TsArray *data) {
  if (c->finished) tsi_throw_named("Error", "Trying to add data in unsupported state");
  // A block cipher may answer up to one block more than it was given, which is
  // what the padding of the previous call is.
  int64_t cap = data->len + 32;
  TsArray *out = ts_array_new(1, cap, NULL);
  int n = 0;
  if (!EVP_CipherUpdate(c->ctx, (unsigned char *)out->data, &n,
                        (const unsigned char *)data->data, (int)data->len)) {
    ts_array_drop(out);
    tsi_throw_named("Error", "the cipher failed");
  }
  out->len = n;
  return out;
}

// The additional data a GCM message authenticates without encrypting, which
// has to go in before any plaintext does.
void ts_cipher_set_aad(TsCipher *c, TsArray *aad) {
  if (!c->aead) {
    tsi_throw_named("Error", "this cipher does not authenticate additional data");
  }
  int n = 0;
  if (!EVP_CipherUpdate(c->ctx, NULL, &n, (const unsigned char *)aad->data,
                        (int)aad->len)) {
    tsi_throw_named("Error", "the additional data was refused");
  }
}

// The tag a decrypt is checked against, which node takes before `final` and
// which `final` is what verifies.
void ts_cipher_set_tag(TsCipher *c, TsArray *tag) {
  if (!c->aead) tsi_throw_named("Error", "this cipher has no authentication tag");
  if (tag->len < 4 || tag->len > 16) {
    tsi_throw_named("RangeError", "Invalid authentication tag length");
  }
  memcpy(c->tag, tag->data, (size_t)tag->len);
  c->tag_len = (int32_t)tag->len;
  c->have_tag = 1;
}

TsArray *ts_cipher_final(TsCipher *c) {
  if (c->finished) tsi_throw_named("Error", "Trying to add data in unsupported state");
  if (c->aead && !c->encrypting) {
    if (!c->have_tag) {
      tsi_throw_named("Error", "Unsupported state or unable to authenticate data");
    }
    if (!EVP_CIPHER_CTX_ctrl(c->ctx, EVP_CTRL_AEAD_SET_TAG, c->tag_len, c->tag)) {
      tsi_throw_named("Error", "Unsupported state or unable to authenticate data");
    }
  }
  unsigned char buf[64];
  int n = 0;
  int ok = EVP_CipherFinal_ex(c->ctx, buf, &n);
  c->finished = 1;
  if (!ok) {
    ERR_clear_error();
    // The one failure a program is expected to handle: the message was not
    // written by whoever holds the key, or was changed on the way.
    tsi_throw_named("Error",
                    c->aead && !c->encrypting
                        ? "Unsupported state or unable to authenticate data"
                        : "wrong final block length");
  }
  if (c->aead && c->encrypting) {
    if (!EVP_CIPHER_CTX_ctrl(c->ctx, EVP_CTRL_AEAD_GET_TAG, c->tag_len, c->tag)) {
      tsi_throw_named("Error", "the authentication tag is not available");
    }
    c->have_tag = 1;
  }
  TsArray *out = ts_array_new(1, n, NULL);
  if (n) memcpy(out->data, buf, (size_t)n);
  return out;
}

// The tag an encrypt produced, which is only there once `final` has run: it
// authenticates the whole message and there is no whole message before then.
TsArray *ts_cipher_get_tag(TsCipher *c) {
  if (!c->aead) tsi_throw_named("Error", "this cipher has no authentication tag");
  if (!c->have_tag) {
    tsi_throw_named("Error", "Attempting to get auth tag in unsupported state");
  }
  TsArray *out = ts_array_new(1, c->tag_len, NULL);
  memcpy(out->data, c->tag, (size_t)c->tag_len);
  return out;
}

TsCipher *ts_cipher_set_auto_padding(TsCipher *c, int32_t enabled) {
  EVP_CIPHER_CTX_set_padding(c->ctx, enabled ? 1 : 0);
  ts_cipher_dup(c);
  return c;
}

TsArray *ts_crypto_scrypt(TsArray *pass, TsArray *salt, double keylen, double cost,
                          double block_size, double parallelization, double maxmem) {
  if (!(keylen >= 0.0) || keylen > 2147483647.0 || keylen != floor(keylen)) {
    tsi_throw_named("RangeError", "The value of \"keylen\" is out of range");
  }
  size_t klen = (size_t)keylen;
  uint64_t N = (uint64_t)cost;
  uint64_t r = (uint64_t)block_size;
  uint64_t p = (uint64_t)parallelization;
  size_t mm = (maxmem > 0.0) ? (size_t)maxmem : (size_t)(32 * 1024 * 1024);
  TsArray *out = ts_array_new(1, (int64_t)klen, NULL);
  const char *pd = (pass && pass->data) ? (const char *)pass->data : "";
  size_t plen = pass ? (size_t)pass->len : 0;
  const uint8_t *sd = (salt && salt->data) ? (const uint8_t *)salt->data : (const uint8_t *)"";
  size_t slen = salt ? (size_t)salt->len : 0;
  if (!EVP_PBE_scrypt(pd, plen, sd, slen, N, r, p, mm, (uint8_t *)out->data, klen)) {
    ts_array_drop(out);
    ERR_clear_error();
    tsi_throw_named("Error", "Invalid scrypt params");
  }
  return out;
}

// -------------------------------------------------- RSA public/private crypt

enum {
  TS_CRYPTO_KEY_SECRET = 0,
  TS_CRYPTO_KEY_PUBLIC = 1,
  TS_CRYPTO_KEY_PRIVATE = 2,
};

// Layout-compatible prefix of `TsCryptoKey` in `runtime/subtle.c`.
typedef struct TsCryptoKeyView {
  int32_t rc;
  int32_t kind;
  int32_t type;
  int32_t extractable;
  int32_t alg;
  int32_t curve;
  const EVP_MD *md;
  uint8_t *raw;
  size_t raw_len;
  EVP_PKEY *pkey;
} TsCryptoKeyView;

// Thin BoringSSL primitive behind `crypto.publicEncrypt`, `privateDecrypt`,
// `privateEncrypt`, and `publicDecrypt`.
// `op`: 0 = publicEncrypt, 1 = privateDecrypt, 2 = privateEncrypt, 3 = publicDecrypt.
TsArray *ts_crypto_rsa_crypt(void *key_obj, TsArray *data, int32_t op, int32_t padding,
                             TsString *oaep_hash, TsArray *oaep_label) {
  if (op < 0 || op > 3) {
    tsi_throw_named("RangeError", "Invalid RSA operation");
  }
  TsCryptoKeyView *k = (TsCryptoKeyView *)key_obj;
  if (!k || k->kind != TS_OBJ_CRYPTOKEY || !k->pkey) {
    tsi_throw_named("TypeError", "Invalid RSA key");
  }
  if (EVP_PKEY_id(k->pkey) != EVP_PKEY_RSA) {
    tsi_throw_named("TypeError", "Key must be an RSA key");
  }
  if ((op == 1 || op == 2) && k->type != TS_CRYPTO_KEY_PRIVATE) {
    tsi_throw_named("TypeError", "Key must be a private key");
  }

  const uint8_t *in_buf =
      (data && data->data) ? (const uint8_t *)data->data : (const uint8_t *)"";
  size_t in_len = (data && data->len > 0) ? (size_t)data->len : 0;

  if (op == 0 || op == 1) {
    if (padding != RSA_PKCS1_PADDING && padding != RSA_NO_PADDING &&
        padding != RSA_PKCS1_OAEP_PADDING) {
      tsi_throw_named("Error", "Unsupported RSA padding");
    }
    const EVP_MD *md = NULL;
    if (padding == RSA_PKCS1_OAEP_PADDING) {
      if (oaep_hash && oaep_hash->len > 0) {
        md = digest_for(oaep_hash);
        if (md == NULL) unknown_digest(oaep_hash);
      } else {
        md = EVP_sha1();
      }
    }

    EVP_PKEY_CTX *ctx = EVP_PKEY_CTX_new(k->pkey, NULL);
    if (!ctx) {
      ERR_clear_error();
      tsi_throw_named("Error",
                      op == 0 ? "RSA publicEncrypt failed" : "RSA privateDecrypt failed");
    }

    int ok = (op == 0) ? EVP_PKEY_encrypt_init(ctx) : EVP_PKEY_decrypt_init(ctx);
    ok = ok && EVP_PKEY_CTX_set_rsa_padding(ctx, padding);
    if (ok && padding == RSA_PKCS1_OAEP_PADDING) {
      ok = EVP_PKEY_CTX_set_rsa_oaep_md(ctx, md) &&
           EVP_PKEY_CTX_set_rsa_mgf1_md(ctx, md);
      if (ok && oaep_label && oaep_label->len > 0) {
        size_t label_len = (size_t)oaep_label->len;
        uint8_t *label = OPENSSL_malloc(label_len);
        if (!label) {
          ok = 0;
        } else {
          memcpy(label, oaep_label->data, label_len);
          if (!EVP_PKEY_CTX_set0_rsa_oaep_label(ctx, label, label_len)) {
            OPENSSL_free(label);
            ok = 0;
          }
        }
      }
    }

    size_t out_len = 0;
    if (ok) {
      ok = (op == 0) ? EVP_PKEY_encrypt(ctx, NULL, &out_len, in_buf, in_len)
                     : EVP_PKEY_decrypt(ctx, NULL, &out_len, in_buf, in_len);
    }
    if (!ok) {
      EVP_PKEY_CTX_free(ctx);
      ERR_clear_error();
      tsi_throw_named("Error",
                      op == 0 ? "RSA publicEncrypt failed" : "RSA privateDecrypt failed");
    }

    TsArray *out = ts_array_new(1, (int64_t)out_len, NULL);
    ok = (op == 0)
             ? EVP_PKEY_encrypt(ctx, (uint8_t *)out->data, &out_len, in_buf, in_len)
             : EVP_PKEY_decrypt(ctx, (uint8_t *)out->data, &out_len, in_buf, in_len);
    EVP_PKEY_CTX_free(ctx);
    if (!ok) {
      ts_array_drop(out);
      ERR_clear_error();
      tsi_throw_named("Error",
                      op == 0 ? "RSA publicEncrypt failed" : "RSA privateDecrypt failed");
    }
    out->len = (int64_t)out_len;
    return out;
  }

  if (padding != RSA_PKCS1_PADDING && padding != RSA_NO_PADDING) {
    tsi_throw_named("Error", "Unsupported RSA padding");
  }
  RSA *rsa = EVP_PKEY_get0_RSA(k->pkey);
  if (!rsa) {
    tsi_throw_named("TypeError", "Key must be an RSA key");
  }
  unsigned rsa_len = RSA_size(rsa);
  if (rsa_len == 0) {
    tsi_throw_named("Error", "Invalid RSA key size");
  }
  TsArray *out = ts_array_new(1, (int64_t)rsa_len, NULL);
  int n = (op == 2)
              ? RSA_private_encrypt(in_len, in_buf, (uint8_t *)out->data, rsa, padding)
              : RSA_public_decrypt(in_len, in_buf, (uint8_t *)out->data, rsa, padding);
  if (n < 0) {
    ts_array_drop(out);
    ERR_clear_error();
    tsi_throw_named("Error",
                    op == 2 ? "RSA privateEncrypt failed" : "RSA publicDecrypt failed");
  }
  out->len = (int64_t)n;
  return out;
}

// ------------------------------------------------ SubtleCrypto.supports

// Flag bits shared with `crates/ferrits-core/src/build/lower/crypto.rs`.
enum {
  SUP_HAS_IV = 1 << 0,
  SUP_HAS_COUNTER = 1 << 1,
  SUP_HAS_SALT = 1 << 2,
  SUP_HAS_INFO = 1 << 3,
  SUP_HAS_PUBLIC = 1 << 4,
  SUP_HAS_LENGTH = 1 << 5,
  SUP_HAS_MOD_LEN = 1 << 6,
  SUP_HAS_TAG_LEN = 1 << 7,
  SUP_HAS_SALT_LEN = 1 << 8,
  SUP_HAS_ITERATIONS = 1 << 9,
  SUP_HAS_THIRD_LEN = 1 << 10,
  SUP_HAS_THIRD_ALG = 1 << 11,
  SUP_THIRD_HAS_LEN = 1 << 12,
};

static const double SUP_ABSENT = -1e300;

static int sup_str_eq(TsString *s, const char *lit) {
  if (!s) return 0;
  const char *n = ts_str_flatten(s);
  size_t len = strlen(lit);
  return s->len == (int64_t)len && memcmp(n, lit, len) == 0;
}

static int sup_str_ieq(TsString *s, const char *lit) {
  if (!s) return 0;
  const char *n = ts_str_flatten(s);
  size_t len = strlen(lit);
  return s->len == (int64_t)len && strncasecmp(n, lit, len) == 0;
}

static int sup_is_hash(TsString *s) {
  return sup_str_ieq(s, "SHA-1") || sup_str_ieq(s, "SHA-256")
      || sup_str_ieq(s, "SHA-384") || sup_str_ieq(s, "SHA-512");
}

static int sup_is_curve(TsString *s) {
  return sup_str_eq(s, "P-256") || sup_str_eq(s, "P-384") || sup_str_eq(s, "P-521");
}

static int sup_is_aes_len(double v) {
  return v == 128.0 || v == 192.0 || v == 256.0;
}

static int sup_is_gcm_tag(double v) {
  return v == 32.0 || v == 64.0 || v == 96.0 || v == 104.0
      || v == 112.0 || v == 120.0 || v == 128.0;
}

static int sup_is_u32(double v) {
  return isfinite(v) && v >= 0.0 && v <= 4294967295.0;
}

// WebCrypto RSA `publicExponent`: big-endian unsigned bytes representing an
// odd integer >= 3 that fits in a 32-bit unsigned integer.
static int sup_is_pub_exp(TsArray *a) {
  if (!a || a->len <= 0) return 0;
  const uint8_t *b = (const uint8_t *)a->data;
  int64_t i = 0;
  while (i < a->len && b[i] == 0) i++;
  int64_t rem = a->len - i;
  if (rem <= 0 || rem > 4) return 0;
  if ((b[a->len - 1] & 1u) == 0) return 0;
  if (rem == 1 && b[i] < 3u) return 0;
  return 1;
}

static int sup_is_aes_alg(TsString *s) {
  return sup_str_ieq(s, "AES-GCM") || sup_str_ieq(s, "AES-CBC")
      || sup_str_ieq(s, "AES-CTR") || sup_str_ieq(s, "AES-KW");
}

static int sup_is_rsa_alg(TsString *s) {
  return sup_str_ieq(s, "RSA-OAEP") || sup_str_ieq(s, "RSA-PSS")
      || sup_str_ieq(s, "RSASSA-PKCS1-v1_5");
}

static int sup_cipher_ok(TsString *alg, double alg_length, double alg_aux,
                         TsArray *iv_or_counter, int64_t flags) {
  if (sup_str_ieq(alg, "AES-GCM")) {
    if (!(flags & SUP_HAS_IV) || !iv_or_counter) return 0;
    if ((flags & SUP_HAS_TAG_LEN) && alg_aux != SUP_ABSENT) {
      return sup_is_gcm_tag(alg_aux);
    }
    return 1;
  }
  if (sup_str_ieq(alg, "AES-CBC")) {
    return (flags & SUP_HAS_IV) && iv_or_counter && iv_or_counter->len == 16;
  }
  if (sup_str_ieq(alg, "AES-CTR")) {
    if (!(flags & SUP_HAS_COUNTER) || !iv_or_counter || iv_or_counter->len != 16) return 0;
    if (!(flags & SUP_HAS_LENGTH) || alg_length == SUP_ABSENT) return 0;
    return isfinite(alg_length) && alg_length >= 1.0 && alg_length <= 128.0;
  }
  if (sup_str_ieq(alg, "RSA-OAEP")) return 1;
  return 0;
}

static int sup_derive_alg_ok(TsString *alg, TsString *hash, double alg_aux, int64_t flags) {
  if (sup_str_ieq(alg, "HKDF")) {
    return sup_is_hash(hash) && (flags & SUP_HAS_SALT) && (flags & SUP_HAS_INFO);
  }
  if (sup_str_ieq(alg, "PBKDF2")) {
    return sup_is_hash(hash) && (flags & SUP_HAS_SALT)
        && (flags & SUP_HAS_ITERATIONS) && alg_aux != SUP_ABSENT
        && sup_is_u32(alg_aux) && alg_aux >= 1.0;
  }
  if (sup_str_ieq(alg, "ECDH") || sup_str_ieq(alg, "X25519")) {
    return (flags & SUP_HAS_PUBLIC) != 0;
  }
  return 0;
}

// `SubtleCrypto.supports(operation, algorithm, lengthOrAdditionalAlgorithm?)`.
// Answers only for the algorithms and parameter shapes `crypto.subtle`
// actually implements here.
int32_t ts_subtle_supports(TsString *op, TsString *alg_name, TsString *hash_name,
                           TsString *curve_name, double alg_length, double alg_mod_len,
                           double alg_aux, TsArray *iv_or_counter, TsArray *pub_exp,
                           int64_t flags, TsString *third_name, TsString *third_hash,
                           double third_num) {
  // WebIDL `[EnforceRange] unsigned long` validation on the 3rd argument when
  // it is passed as a length (matches Node 27's TypeError on negative/OOB).
  if ((flags & SUP_HAS_THIRD_LEN) && third_num != SUP_ABSENT) {
    if (!sup_is_u32(third_num)) {
      tsi_throw_named(
          "TypeError",
          "Failed to execute 'supports' on 'SubtleCrypto': 3rd argument is outside "
          "the expected range of 0 to 4294967295.");
    }
  }

  if (sup_str_eq(op, "digest")) {
    return sup_is_hash(alg_name);
  }
  if (sup_str_eq(op, "encrypt") || sup_str_eq(op, "decrypt")) {
    return sup_cipher_ok(alg_name, alg_length, alg_aux, iv_or_counter, flags);
  }
  if (sup_str_eq(op, "wrapKey") || sup_str_eq(op, "unwrapKey")) {
    if (sup_str_ieq(alg_name, "AES-KW")) return 1;
    return sup_cipher_ok(alg_name, alg_length, alg_aux, iv_or_counter, flags);
  }
  if (sup_str_eq(op, "sign") || sup_str_eq(op, "verify")) {
    if (sup_str_ieq(alg_name, "HMAC") || sup_str_ieq(alg_name, "RSASSA-PKCS1-v1_5")
        || sup_str_ieq(alg_name, "Ed25519")) {
      return 1;
    }
    if (sup_str_ieq(alg_name, "RSA-PSS")) {
      return (flags & SUP_HAS_SALT_LEN) && alg_aux != SUP_ABSENT && sup_is_u32(alg_aux);
    }
    if (sup_str_ieq(alg_name, "ECDSA")) {
      return sup_is_hash(hash_name);
    }
    return 0;
  }
  if (sup_str_eq(op, "deriveBits")) {
    if (!sup_derive_alg_ok(alg_name, hash_name, alg_aux, flags)) return 0;
    if (sup_str_ieq(alg_name, "HKDF") || sup_str_ieq(alg_name, "PBKDF2")) {
      if (!(flags & SUP_HAS_THIRD_LEN) || third_num == SUP_ABSENT) return 0;
      return ((uint32_t)trunc(third_num) % 8u) == 0u;
    }
    return 1;
  }
  if (sup_str_eq(op, "deriveKey")) {
    if (!sup_derive_alg_ok(alg_name, hash_name, alg_aux, flags)) return 0;
    if (!(flags & SUP_HAS_THIRD_ALG)) return 0;
    if (sup_is_aes_alg(third_name)) {
      return (flags & SUP_THIRD_HAS_LEN) && third_num != SUP_ABSENT && sup_is_aes_len(third_num);
    }
    if (sup_str_ieq(third_name, "HMAC")) {
      if (!sup_is_hash(third_hash)) return 0;
      if ((flags & SUP_THIRD_HAS_LEN) && third_num != SUP_ABSENT) {
        return sup_is_u32(third_num) && third_num >= 1.0;
      }
      return 1;
    }
    return 0;
  }
  if (sup_str_eq(op, "generateKey")) {
    if (sup_is_aes_alg(alg_name)) {
      return (flags & SUP_HAS_LENGTH) && alg_length != SUP_ABSENT && sup_is_aes_len(alg_length);
    }
    if (sup_str_ieq(alg_name, "HMAC")) {
      if (!sup_is_hash(hash_name)) return 0;
      if ((flags & SUP_HAS_LENGTH) && alg_length != SUP_ABSENT) {
        return sup_is_u32(alg_length) && alg_length >= 1.0;
      }
      return 1;
    }
    if (sup_is_rsa_alg(alg_name)) {
      return (flags & SUP_HAS_MOD_LEN) && alg_mod_len != SUP_ABSENT
          && isfinite(alg_mod_len) && alg_mod_len >= 512.0 && alg_mod_len <= 4294967295.0
          && sup_is_pub_exp(pub_exp) && sup_is_hash(hash_name);
    }
    if (sup_str_ieq(alg_name, "ECDSA") || sup_str_ieq(alg_name, "ECDH")) {
      return sup_is_curve(curve_name);
    }
    if (sup_str_ieq(alg_name, "Ed25519") || sup_str_ieq(alg_name, "X25519")) {
      return 1;
    }
    return 0;
  }
  if (sup_str_eq(op, "importKey")) {
    if (sup_is_aes_alg(alg_name) || sup_str_ieq(alg_name, "HKDF")
        || sup_str_ieq(alg_name, "PBKDF2") || sup_str_ieq(alg_name, "Ed25519")
        || sup_str_ieq(alg_name, "X25519")) {
      return 1;
    }
    if (sup_str_ieq(alg_name, "HMAC")) {
      if (!sup_is_hash(hash_name)) return 0;
      if ((flags & SUP_HAS_LENGTH) && alg_length != SUP_ABSENT) {
        return sup_is_u32(alg_length) && alg_length >= 1.0;
      }
      return 1;
    }
    if (sup_is_rsa_alg(alg_name)) {
      return sup_is_hash(hash_name);
    }
    if (sup_str_ieq(alg_name, "ECDSA") || sup_str_ieq(alg_name, "ECDH")) {
      return sup_is_curve(curve_name);
    }
    return 0;
  }
  if (sup_str_eq(op, "exportKey")) {
    return sup_is_aes_alg(alg_name) || sup_str_ieq(alg_name, "HMAC")
        || sup_is_rsa_alg(alg_name) || sup_str_ieq(alg_name, "ECDSA")
        || sup_str_ieq(alg_name, "ECDH") || sup_str_ieq(alg_name, "Ed25519")
        || sup_str_ieq(alg_name, "X25519");
  }
  return 0;
}
