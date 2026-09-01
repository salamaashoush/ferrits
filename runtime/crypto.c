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
#include <openssl/mem.h>
#include <openssl/rand.h>
#include <openssl/sha.h>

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
