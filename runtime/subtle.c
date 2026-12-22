// `crypto.subtle`, the Web Crypto API, over BoringSSL.
//
// Two things shape this file and neither is the cryptography.
//
// **Every operation answers a promise that settles in a later turn.** Node and
// bun both run these on a threadpool, so a `.then` on a digest lands after the
// microtask queue has drained, and a program that interleaves the two can see
// it. Settling here and now would print in the wrong order, so each call is a
// `TsWork` submitted through `tsi_loop_submit` exactly as `node:fs/promises`
// is. That also happens to be right for the operations that are genuinely
// slow: an RSA-2048 key pair is about a hundred milliseconds, and it is the
// loop thread that would have been holding still for it.
//
// **The algorithm is read at the call and arrives as its name.** WebCrypto
// spells an algorithm as a string or an object whose shape depends on which
// algorithm it is, and `crates/ferrits/src/build/lower/subtle.rs` is what reads one: a name
// this file does not implement is refused where it is written rather than
// here. What crosses is the name and the parameters that name needs, so
// nothing in this file parses an options bag.
//
// The pool's rule is the constraint on the layout below: `run` executes off
// the loop thread and may not touch a counted value, so every input is copied
// into plain bytes before submission and every counted answer is built in
// `done`.
#include "clone.h"
#include "rt.h"
#include "async.h"
#include "collections.h"
#include "arraybuffer.h"
#include "except.h"
#include "fs.h"
#include "pool.h"
#include "text.h"

#include <openssl/aead.h>
#include <openssl/aes.h>
#include <openssl/bio.h>
#include <openssl/bn.h>
#include <openssl/bytestring.h>
#include <openssl/cipher.h>
#include <openssl/curve25519.h>
#include <openssl/digest.h>
#include <openssl/ec.h>
#include <openssl/ec_key.h>
#include <openssl/ecdh.h>
#include <openssl/ecdsa.h>
#include <openssl/err.h>
#include <openssl/evp.h>
#include <openssl/hkdf.h>
#include <openssl/hmac.h>
#include <openssl/mem.h>
#include <openssl/nid.h>
#include <openssl/pem.h>
#include <openssl/pkcs8.h>
#include <openssl/rand.h>
#include <openssl/rsa.h>
#include <openssl/x509.h>
#include <openssl/x509v3.h>

// ---------------------------------------------------------------- the names

// The algorithms this implements, and nothing else. A name outside this list
// never reaches the runtime: the lowering refuses it where it is written.
enum {
  ALG_NONE = 0,
  ALG_AES_GCM,
  ALG_AES_CBC,
  ALG_AES_CTR,
  ALG_AES_KW,
  ALG_HMAC,
  ALG_HKDF,
  ALG_PBKDF2,
  ALG_RSA_OAEP,
  ALG_RSA_PKCS1,
  ALG_RSA_PSS,
  ALG_ECDSA,
  ALG_ECDH,
  ALG_ED25519,
  ALG_X25519,
  ALG_ML_KEM_768,
  ALG_ML_KEM_1024,
};

// A name the standard registered matches whatever its letters' case:
// `digest("sha-256", ...)` is SHA-256.
static int ascii_same(const char *a, const char *b, int64_t len) {
  for (int64_t i = 0; i < len; i++) {
    char x = a[i], y = b[i];
    if (x >= 'a' && x <= 'z') x = (char)(x - 'a' + 'A');
    if (y >= 'a' && y <= 'z') y = (char)(y - 'a' + 'A');
    if (x != y) return 0;
  }
  return 1;
}

static int alg_of(TsString *s) {
  if (!s) return ALG_NONE;
  const char *n = ts_str_flatten(s);
  int64_t len = s->len;
#define A(lit, id)                                                  \
  if (len == (int64_t)(sizeof(lit) - 1) && ascii_same(n, lit, len)) return id
  A("AES-GCM", ALG_AES_GCM);
  A("AES-CBC", ALG_AES_CBC);
  A("AES-CTR", ALG_AES_CTR);
  A("AES-KW", ALG_AES_KW);
  A("HMAC", ALG_HMAC);
  A("HKDF", ALG_HKDF);
  A("PBKDF2", ALG_PBKDF2);
  A("RSA-OAEP", ALG_RSA_OAEP);
  A("RSASSA-PKCS1-v1_5", ALG_RSA_PKCS1);
  A("RSA-PSS", ALG_RSA_PSS);
  A("ECDSA", ALG_ECDSA);
  A("ECDH", ALG_ECDH);
  A("Ed25519", ALG_ED25519);
  A("X25519", ALG_X25519);
  A("ML-KEM-768", ALG_ML_KEM_768);
  A("ML-KEM-1024", ALG_ML_KEM_1024);
#undef A
  return ALG_NONE;
}

// Dynamic WebCrypto algorithm classifier used by lowered `crypto.subtle`
// dispatch when the algorithm name is not known at compile time.
int32_t ts_subtle_alg_of(TsString *name) {
  if (!name) return 0;
  const char *n = ts_str_flatten(name);
  int64_t len = name->len;
#define D(lit, id)                                                  \
  if (len == (int64_t)(sizeof(lit) - 1) && ascii_same(n, lit, len)) return id
  D("AES-GCM", 1);
  D("AES-CBC", 1);
  D("AES-CTR", 1);
  D("AES-KW", 2);
  D("RSA-OAEP", 3);
  D("HMAC", 4);
  D("RSA-PSS", 5);
  D("RSASSA-PKCS1-v1_5", 6);
  D("ECDSA", 7);
  D("Ed25519", 8);
  D("ECDH", 9);
  D("X25519", 10);
  D("HKDF", 11);
  D("PBKDF2", 12);
  D("ML-DSA-44", 13);
  D("ML-DSA-65", 13);
  D("ML-DSA-87", 13);
  D("ML-KEM-512", 14);
  D("ML-KEM-768", 14);
  D("ML-KEM-1024", 14);
#undef D
  return 0;
}

// The name back again, for `key.algorithm.name` and for an error that has to
// say which algorithm it was.
static const char *alg_name(int a) {
  switch (a) {
    case ALG_AES_GCM: return "AES-GCM";
    case ALG_AES_CBC: return "AES-CBC";
    case ALG_AES_CTR: return "AES-CTR";
    case ALG_AES_KW: return "AES-KW";
    case ALG_HMAC: return "HMAC";
    case ALG_HKDF: return "HKDF";
    case ALG_PBKDF2: return "PBKDF2";
    case ALG_RSA_OAEP: return "RSA-OAEP";
    case ALG_RSA_PKCS1: return "RSASSA-PKCS1-v1_5";
    case ALG_RSA_PSS: return "RSA-PSS";
    case ALG_ECDSA: return "ECDSA";
    case ALG_ECDH: return "ECDH";
    case ALG_ED25519: return "Ed25519";
    case ALG_X25519: return "X25519";
    case ALG_ML_KEM_768: return "ML-KEM-768";
    case ALG_ML_KEM_1024: return "ML-KEM-1024";
    default: return "";
  }
}

// WebCrypto spells the digests with the hyphen node's `createHash` leaves out,
// and only these four are in the specification: no MD5 and no SHA-224.

static const EVP_MD *md_of(TsString *s) {
  if (!s) return NULL;
  const char *n = ts_str_flatten(s);
  int64_t len = s->len;
#define H(lit, md)                                                  \
  if (len == (int64_t)(sizeof(lit) - 1) && ascii_same(n, lit, len)) return md
  H("SHA-256", EVP_sha256());
  H("SHA-384", EVP_sha384());
  H("SHA-512", EVP_sha512());
  H("SHA-1", EVP_sha1());
#undef H
  return NULL;
}

static const char *md_name(const EVP_MD *md) {
  if (md == EVP_sha256()) return "SHA-256";
  if (md == EVP_sha384()) return "SHA-384";
  if (md == EVP_sha512()) return "SHA-512";
  if (md == EVP_sha1()) return "SHA-1";
  return "SHA-256";
}

static int curve_of(TsString *s) {
  if (!s) return NID_undef;
  const char *n = ts_str_flatten(s);
  int64_t len = s->len;
#define C(lit, nid)                                                 \
  if (len == (int64_t)(sizeof(lit) - 1) && memcmp(n, lit, sizeof(lit) - 1) == 0) return nid
  C("P-256", NID_X9_62_prime256v1);
  C("P-384", NID_secp384r1);
  C("P-521", NID_secp521r1);
#undef C
  return NID_undef;
}

static const char *curve_name(int nid) {
  switch (nid) {
    case NID_secp384r1: return "P-384";
    case NID_secp521r1: return "P-521";
    default: return "P-256";
  }
}

// The signature half of an EC curve, which is the field size rounded up to a
// byte and doubled. WebCrypto's ECDSA signature is the raw pair, where
// BoringSSL's is DER, so the conversion needs the width.
static size_t ec_field_bytes(int nid) {
  switch (nid) {
    case NID_secp384r1: return 48;
    case NID_secp521r1: return 66;
    default: return 32;
  }
}

// ----------------------------------------------------------------- the key

enum { KEY_SECRET = 0, KEY_PUBLIC = 1, KEY_PRIVATE = 2 };

typedef struct TsCryptoKey {
  int32_t rc;
  int32_t kind;
  int32_t type;
  int32_t extractable;
  int32_t alg;
  int32_t curve;
  const EVP_MD *md;
  // A secret key is its bytes; an asymmetric one is the `EVP_PKEY`. Exactly
  // one of the two is set.
  uint8_t *raw;
  size_t raw_len;
  EVP_PKEY *pkey;
  // What the call said the key is for, comma-separated. The specification
  // enumerates them and the runtime does not act on them: what an operation
  // may be handed is checked against the key's algorithm, which is a stronger
  // statement than the list. Keeping them is so `key.usages` can answer.
  char usages[96];
} TsCryptoKey;

void ts_cryptokey_dup(void *p) {
  TsCryptoKey *k = p;
  if (!k || k->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (k->rc < 0) rc_fail("dup of a key whose count is already negative", k);
  if (k->kind != TS_OBJ_CRYPTOKEY)
    rc_fail("dup of a key with a corrupt kind, probably already freed", k);
#endif
  k->rc++;
}

void ts_cryptokey_drop(void *p) {
  TsCryptoKey *k = p;
  if (!k || k->rc == TS_RC_PERSISTENT) return;
#ifdef TS_RC_CHECK
  if (k->rc < 0) rc_fail("drop of a key whose count is already negative", k);
  if (k->kind != TS_OBJ_CRYPTOKEY)
    rc_fail("drop of a key with a corrupt kind, probably already freed", k);
#endif
  if (--k->rc > 0) return;
  if (k->raw) {
    // Wiped rather than freed as it stands. A released key's bytes staying in
    // the heap is what a core dump or a reused block would hand to whoever
    // looks, and `OPENSSL_cleanse` is what BoringSSL uses for the same reason.
    OPENSSL_cleanse(k->raw, k->raw_len);
    free(k->raw);
  }
  if (k->pkey) EVP_PKEY_free(k->pkey);
  ts_free(k, (int64_t)sizeof(TsCryptoKey));
}

TS_ELEM_OPS(ts_elem_cryptokey, void, ts_cryptokey_dup, ts_cryptokey_drop);

// A second key over the same material, which is what a structured clone of one
// is: node answers a distinct `CryptoKey` with the same algorithm, the same
// usages and the same `extractable`, and a *non*-extractable key clones too.
// That is not a hole in the flag: what `extractable` governs is `exportKey`,
// and a clone hands the material to another thread rather than to the program.
//
// The bytes are copied and the `EVP_PKEY` is reference counted, because
// OpenSSL has no deep copy for one and needs none: a key is never written
// after it is made.
static TsCryptoKey *cryptokey_copy(const TsCryptoKey *k) {
  TsCryptoKey *d = ts_alloc((int64_t)sizeof(TsCryptoKey));
  memcpy(d, k, sizeof *d);
  d->rc = 1;
  d->raw = NULL;
  d->pkey = NULL;
  if (k->raw && k->raw_len) {
    d->raw = malloc(k->raw_len);
    if (!d->raw) trap("out of memory copying a key");
    memcpy(d->raw, k->raw, k->raw_len);
  } else {
    d->raw_len = 0;
  }
  if (k->pkey) {
    EVP_PKEY_up_ref(k->pkey);
    d->pkey = k->pkey;
  }
  return d;
}

// The same through the memo, which is what a `postMessage` and a
// `structuredClone` reach. Here rather than in `clone.c` because a
// `TsCryptoKey` is this file's and opaque everywhere else.
void *ts_clone_cryptokey(void *p, void *memo) {
  if (!p) return NULL;
  void *hit = ts_clone_find(memo, p);
  if (hit) {
    ts_cryptokey_dup(hit);
    return hit;
  }
  TsCryptoKey *d = cryptokey_copy(p);
  ts_clone_add(memo, p, d);
  return d;
}

static TsCryptoKey *key_alloc(int type, int alg) {
  TsCryptoKey *k = ts_alloc((int64_t)sizeof(TsCryptoKey));
  memset(k, 0, sizeof *k);
  k->rc = 1;
  k->kind = TS_OBJ_CRYPTOKEY;
  k->type = type;
  k->alg = alg;
  return k;
}

TsString *ts_cryptokey_type(TsCryptoKey *k) {
  return ts_str_new_lit(k->type == KEY_SECRET ? "secret"
                        : k->type == KEY_PUBLIC ? "public"
                                                : "private");
}

int32_t ts_cryptokey_extractable(TsCryptoKey *k) { return k->extractable; }

TsString *ts_cryptokey_algorithm(TsCryptoKey *k) {
  return ts_str_new_lit(alg_name(k->alg));
}

// The digest a key was made for, which HMAC and the RSA families carry and
// the rest do not: an empty string is what a key with no hash answers.
TsString *ts_cryptokey_hash(TsCryptoKey *k) {
  return ts_str_new_lit(k->md ? md_name(k->md) : "");
}

// The list, as the array of strings node answers.
//
// Built here rather than joined and split in the compiled code, because an
// array of strings needs no shape the runtime cannot name: every one of them
// walks `ts_elem_str`, which is `collections.h`'s own.
TsArray *ts_cryptokey_usages(TsCryptoKey *k) {
  TsArray *out = ts_array_new(TS_PTR, 0, &ts_elem_str);
  const char *p = k->usages;
  while (*p) {
    const char *comma = strchr(p, ',');
    size_t n = comma ? (size_t)(comma - p) : strlen(p);
    char *copy = tsi_bump_k(n + 1, TS_K_STR_DATA);
    memcpy(copy, p, n);
    copy[n] = 0;
    TsString *s = tsi_str_known(copy, (int64_t)n, (int64_t)n);
    ts_store_ptr(ts_array_push_slot(out), s);
    if (!comma) break;
    p = comma + 1;
  }
  return out;
}

TsString *ts_cryptokey_curve(TsCryptoKey *k) {
  return ts_str_new_lit(k->curve == NID_undef ? "" : curve_name(k->curve));
}

// The key's length in bits, which is what `key.algorithm.length` answers for
// a secret key and `modulusLength` for RSA.
int64_t ts_cryptokey_length(TsCryptoKey *k) {
  if (k->raw) return (int64_t)k->raw_len * 8;
  if (k->pkey) return (int64_t)EVP_PKEY_bits(k->pkey);
  return 0;
}

static void map_put_unk_str(TsMap *m, const char *key, const char *val) {
  TsString *k = ts_str_new_lit(key);
  TsString *v = ts_str_new_lit(val);
  ts_map_set_str(m, k, tsi_ptr_word(tsi_unknown(v, TSI_UNK_STR)));
  ts_str_drop(v);
  ts_str_drop(k);
}

static void map_put_unk_num(TsMap *m, const char *key, double val) {
  TsString *k = ts_str_new_lit(key);
  void *boxed = tsi_num_put(val, tsi_unknown_tag[TSI_UNK_NUM]);
  ts_map_set_str(m, k, tsi_ptr_word(boxed));
  if (tsi_unknown_ops && tsi_unknown_ops->drop) tsi_unknown_ops->drop(boxed);
  ts_str_drop(k);
}

static void map_put_unk_hash(TsMap *m, const EVP_MD *md) {
  TsMap *h = ts_map_new(1, NULL, tsi_unknown_ops);
  map_put_unk_str(h, "name", md_name(md));
  TsString *k = ts_str_new_lit("hash");
  ts_map_set_str(m, k, tsi_ptr_word(tsi_unknown(h, TSI_UNK_REC)));
  ts_map_drop(h);
  ts_str_drop(k);
}

// `key.algorithm` as a normal-prototype `Record<string, unknown>`, populated
// with the WebCrypto fields for the key's algorithm family. For RSA keys,
// `publicExponent` is attached by the lowering via `ts_cryptokey_public_exponent`
// because boxing a `Uint8Array` into `unknown` uses its compiler-assigned desc id.
TsMap *ts_cryptokey_algorithm_obj(TsCryptoKey *k) {
  if (!tsi_unknown_ready()) {
    trap("ts_cryptokey_algorithm_obj requires Flag::UNKNOWN");
  }
  TsMap *m = ts_map_new(1, NULL, tsi_unknown_ops);
  if (!k) return m;
  map_put_unk_str(m, "name", alg_name(k->alg));
  switch (k->alg) {
    case ALG_AES_GCM:
    case ALG_AES_CBC:
    case ALG_AES_CTR:
    case ALG_AES_KW:
      map_put_unk_num(m, "length", (double)ts_cryptokey_length(k));
      break;
    case ALG_HMAC:
      map_put_unk_hash(m, k->md);
      map_put_unk_num(m, "length", (double)ts_cryptokey_length(k));
      break;
    case ALG_ECDSA:
    case ALG_ECDH:
      map_put_unk_str(m, "namedCurve", k->curve == NID_undef ? "" : curve_name(k->curve));
      break;
    case ALG_RSA_OAEP:
    case ALG_RSA_PSS:
    case ALG_RSA_PKCS1:
      map_put_unk_num(m, "modulusLength", (double)ts_cryptokey_length(k));
      map_put_unk_hash(m, k->md);
      break;
    default:
      break;
  }
  return m;
}

// Big-endian public exponent bytes for RSA keys, or NULL for non-RSA keys.
TsArray *ts_cryptokey_public_exponent(TsCryptoKey *k) {
  if (!k || !k->pkey) return NULL;
  const RSA *rsa = EVP_PKEY_get0_RSA(k->pkey);
  if (!rsa) return NULL;
  const BIGNUM *e = RSA_get0_e(rsa);
  if (!e) return NULL;
  size_t n = (size_t)BN_num_bytes(e);
  TsArray *out = ts_array_new(1, (int64_t)n, NULL);
  if (n > 0) BN_bn2bin(e, (uint8_t *)out->data);
  return out;
}

// ---------------------------------------------------------------- the work

enum {
  OP_DIGEST = 0,
  OP_ENCRYPT,
  OP_DECRYPT,
  OP_SIGN,
  OP_VERIFY,
  OP_DERIVE,
  OP_GENERATE,
  OP_IMPORT,
  OP_EXPORT,
};

// One work item for every operation.
//
// The alternative was nine of them and nine copies of the submit, the failure
// and the completion, which is three lines of difference and thirty of the
// same. What varies is inside `run`.
typedef struct SubtleWork {
  TsWork w;
  TsPromise *promise;
  int op;
  int alg;
  int curve;
  int format;
  int extractable;
  const EVP_MD *md;
  // Plain bytes, owned here, copied before submission. `data` is the message,
  // `aux` the iv, counter, salt, label or signature, and `info` the additional
  // data or the HKDF info.
  uint8_t *data; size_t data_len;
  uint8_t *aux; size_t aux_len;
  uint8_t *info; size_t info_len;
  // The key, which is a counted object and so is dup'd on the loop thread and
  // dropped in the completion. `run` reads its bytes and never counts it.
  TsCryptoKey *key;
  // The second key an ECDH derivation needs.
  TsCryptoKey *peer;
  double n0, n1;
  // What `run` produced: bytes for most and a boolean for `verify`.
  uint8_t *out; size_t out_len;
  int flag;
  // And, for `generateKey` and `importKey`, the plain material a key is made
  // of. The completion is what turns these into `TsCryptoKey`s: the bump
  // allocator is one global with no lock, so nothing counted may be built on a
  // pool thread. `pkey[0]` is the public half or the only key, `pkey[1]` the
  // private half of a pair.
  EVP_PKEY *pkey[2];
  int pkey_type[2];
  uint8_t *secret; size_t secret_len;
  char usages[96];
  // `deriveKey`, which is `deriveBits` and then `importKey` over what came
  // out. One work item rather than two so the bits never become a value the
  // program could have held: they are the key and nothing else.
  int to_alg;
  const EVP_MD *to_md;
  // The failure, as the message the promise rejects with. Node's own wording
  // where it is short enough to be worth matching, and this file's otherwise.
  char err[192];
  // The `DOMException` a failure is where the standard names one, and null
  // where it is a plain `Error`: an algorithm name nothing here has is a
  // `NotSupportedError`.
  const char *dom;
  // When >= 0, `key_done` and `pair_done` tag the settled pointer with this
  // sum tag so `generateKey` can settle a `Promise<CryptoKey | CryptoKeyPair>`.
  int32_t result_tag;
} SubtleWork;

static void fail(SubtleWork *s, const char *msg) {
  // The first failure wins: a run that has already given up does not overwrite
  // the reason with whatever the cleanup path said next.
  if (!s->err[0]) snprintf(s->err, sizeof s->err, "%s", msg);
}

static void work_free(SubtleWork *s) {
  free(s->data);
  free(s->aux);
  free(s->info);
  if (s->out) {
    OPENSSL_cleanse(s->out, s->out_len);
    free(s->out);
  }
  if (s->secret) {
    OPENSSL_cleanse(s->secret, s->secret_len);
    free(s->secret);
  }
  EVP_PKEY_free(s->pkey[0]);
  EVP_PKEY_free(s->pkey[1]);
  free(s);
}

// The bytes of an array, copied so the pool thread has something that is not a
// counted object. A null or empty array answers a null pointer and zero, which
// is what every caller here checks for.
static uint8_t *copy_bytes(TsArray *a, size_t *len) {
  if (!a || a->len <= 0) {
    *len = 0;
    return NULL;
  }
  uint8_t *p = malloc((size_t)a->len);
  if (!p) trap("out of memory starting a crypto operation");
  memcpy(p, a->data, (size_t)a->len);
  *len = (size_t)a->len;
  return p;
}

static SubtleWork *work_new(int op) {
  SubtleWork *s = calloc(1, sizeof *s);
  if (!s) trap("out of memory starting a crypto operation");
  s->op = op;
  s->result_tag = -1;
  return s;
}

// The usage list a call named, copied where the key it makes can answer it.
static void set_usages(SubtleWork *s, TsString *usages) {
  if (usages && usages->len > 0) {
    snprintf(s->usages, sizeof s->usages, "%s", tsi_cstr(usages));
  }
}

// Common tail: settle the promise with whatever `run` left, and let go of
// everything the work held.
static void bytes_done(TsWork *w) {
  SubtleWork *s = (SubtleWork *)w;
  if (s->err[0] && s->dom) {
    tsi_promise_reject_owned(s->promise, tsi_dom_exception(s->dom, s->err));
  } else if (s->err[0]) {
    tsi_promise_settle_error(s->promise, s->err);
  } else {
    tsi_promise_settle_ptr(s->promise, tsi_buffer_of(s->out, (int64_t)s->out_len));
  }
  ts_promise_drop(s->promise);
  if (s->key) ts_cryptokey_drop(s->key);
  if (s->peer) ts_cryptokey_drop(s->peer);
  work_free(s);
}

static void flag_done(TsWork *w) {
  SubtleWork *s = (SubtleWork *)w;
  if (s->err[0]) {
    tsi_promise_settle_error(s->promise, s->err);
  } else {
    tsi_promise_settle_num(s->promise, s->flag ? 1.0 : 0.0);
  }
  ts_promise_drop(s->promise);
  if (s->key) ts_cryptokey_drop(s->key);
  if (s->peer) ts_cryptokey_drop(s->peer);
  work_free(s);
}

// The key a completion builds out of what `run` left, taking the material
// with it: the work's own `EVP_PKEY` and secret are cleared so `work_free`
// does not free what the key now owns.
// Which half of a pair a usage belongs to.
//
// The specification partitions the list rather than giving both keys all of
// it: a private key may sign and a public one may verify, and a pair asked for
// `["sign", "verify"]` ends up with one each. A secret key is not a half of
// anything and keeps the lot.
static int usage_is_public(const char *name, size_t n) {
  static const char *const PUB[] = {
      "encrypt", "verify", "wrapKey", "encapsulateBits", "encapsulateKey",
  };
  for (size_t i = 0; i < sizeof PUB / sizeof *PUB; i++) {
    if (strlen(PUB[i]) == n && memcmp(PUB[i], name, n) == 0) return 1;
  }
  return 0;
}

static void split_usages(char *out, size_t cap, const char *all, int type) {
  size_t at = 0;
  out[0] = 0;
  const char *p = all;
  while (*p) {
    const char *comma = strchr(p, ',');
    size_t n = comma ? (size_t)(comma - p) : strlen(p);
    int keep = type == KEY_SECRET
               || (type == KEY_PUBLIC) == (usage_is_public(p, n) != 0);
    if (keep && at + n + 2 < cap) {
      if (at) out[at++] = ',';
      memcpy(out + at, p, n);
      at += n;
      out[at] = 0;
    }
    if (!comma) break;
    p = comma + 1;
  }
}

static TsCryptoKey *take_key(SubtleWork *s, int which) {
  TsCryptoKey *k = key_alloc(s->pkey_type[which], s->alg);
  split_usages(k->usages, sizeof k->usages, s->usages, s->pkey_type[which]);
  k->extractable = which == 0 && s->pkey[1] ? 1 : s->extractable;
  k->md = s->md;
  k->curve = s->curve;
  if (s->pkey[which]) {
    k->pkey = s->pkey[which];
    s->pkey[which] = NULL;
    if (s->alg == ALG_ECDSA || s->alg == ALG_ECDH) {
      const EC_KEY *ec = EVP_PKEY_get0_EC_KEY(k->pkey);
      if (ec) k->curve = EC_GROUP_get_curve_name(EC_KEY_get0_group(ec));
    }
  } else {
    k->raw = s->secret;
    k->raw_len = s->secret_len;
    s->secret = NULL;
    s->secret_len = 0;
  }
  return k;
}

static void key_done(TsWork *w) {
  SubtleWork *s = (SubtleWork *)w;
  if (s->err[0] && s->dom) {
    tsi_promise_reject_owned(s->promise, tsi_dom_exception(s->dom, s->err));
  } else if (s->err[0]) {
    tsi_promise_settle_error(s->promise, s->err);
  } else {
    void *v = take_key(s, 0);
    if (s->result_tag >= 0) {
      v = (void *)((uintptr_t)v | ((uintptr_t)s->result_tag & 7u));
    }
    tsi_promise_settle_ptr(s->promise, v);
  }
  ts_promise_drop(s->promise);
  if (s->key) ts_cryptokey_drop(s->key);
  work_free(s);
}

// The fields in layout order, which is alphabetical and is not the order node
// enumerates them in. `abi-check` holds both halves to `crates/ferrits/src/api/record.rs`.
typedef struct {
  TsCryptoKey *privateKey;
  TsCryptoKey *publicKey;
} TsRecCryptoKeyPair;

static void pair_done(TsWork *w) {
  SubtleWork *s = (SubtleWork *)w;
  if (s->err[0]) {
    tsi_promise_settle_error(s->promise, s->err);
  } else {
    TsRecCryptoKeyPair *r = ts_alloc((int64_t)sizeof *r);
    r->publicKey = take_key(s, 0);
    r->privateKey = take_key(s, 1);
    void *v = r;
    if (s->result_tag >= 0) {
      v = (void *)((uintptr_t)v | ((uintptr_t)s->result_tag & 7u));
    }
    tsi_promise_settle_ptr(s->promise, v);
  }
  ts_promise_drop(s->promise);
  if (s->key) ts_cryptokey_drop(s->key);
  work_free(s);
}

static void tagged_cryptokey_dup(void *p) {
  ts_cryptokey_dup((void *)((uintptr_t)p & ~(uintptr_t)7u));
}

static void tagged_cryptokey_drop(void *p) {
  ts_cryptokey_drop((void *)((uintptr_t)p & ~(uintptr_t)7u));
}

static const TsElemOps elem_tagged_cryptokey = {
  tagged_cryptokey_dup, tagged_cryptokey_drop, TSI_ANY_NONE, TS_CHILD_NONE, 0, -1
};

static void tagged_pair_dup(void *p) {
  void *bare = (void *)((uintptr_t)p & ~(uintptr_t)7u);
  if (bare) ts_obj_dup(bare);
}

static void tagged_pair_drop(void *p) {
  void *bare = (void *)((uintptr_t)p & ~(uintptr_t)7u);
  if (!bare) return;
  if (ts_obj_release(bare)) {
    TsRecCryptoKeyPair *r = (TsRecCryptoKeyPair *)bare;
    if (r->privateKey) ts_cryptokey_drop(r->privateKey);
    if (r->publicKey) ts_cryptokey_drop(r->publicKey);
    ts_free(r, (int64_t)sizeof *r);
  }
}

static const TsElemOps elem_tagged_pair = {
  tagged_pair_dup, tagged_pair_drop, TSI_ANY_NONE, TS_CHILD_NONE, 0, -1
};

static TsPromise *start(SubtleWork *s, const TsElemOps *ops, void (*run)(TsWork *),
                        void (*done)(TsWork *)) {
  TsPromise *p = ops ? tsi_promise_for(ops) : tsi_promise_for_num();
  s->promise = p;
  ts_promise_dup(p);
  s->w.run = run;
  s->w.done = done;
  if (!tsi_loop_submit(&s->w)) {
    tsi_promise_settle_error(p, "could not start a crypto operation");
    ts_promise_drop(p);
    if (s->key) ts_cryptokey_drop(s->key);
    if (s->peer) ts_cryptokey_drop(s->peer);
    work_free(s);
  }
  return p;
}

static TsPromise *start_bytes(SubtleWork *s, void (*run)(TsWork *)) {
  return start(s, &ts_elem_buffer, run, bytes_done);
}

// ------------------------------------------------------------- the digest

static void run_digest(SubtleWork *s) {
  unsigned char d[EVP_MAX_MD_SIZE];
  unsigned int n = 0;
  if (!s->md) return;
  if (!EVP_Digest(s->data, s->data_len, d, &n, s->md, NULL)) {
    fail(s, "digest failed");
    return;
  }
  s->out = malloc(n ? n : 1);
  if (!s->out) trap("out of memory hashing");
  memcpy(s->out, d, n);
  s->out_len = n;
}

// -------------------------------------------------------------- the ciphers

// The AEAD for a key of this length. WebCrypto allows 128, 192 and 256 bits,
// and BoringSSL has a dedicated implementation of each.
static const EVP_AEAD *gcm_for(size_t key_len) {
  switch (key_len) {
    case 16: return EVP_aead_aes_128_gcm();
    case 24: return EVP_aead_aes_192_gcm();
    case 32: return EVP_aead_aes_256_gcm();
    default: return NULL;
  }
}

static const EVP_CIPHER *cbc_for(size_t key_len) {
  switch (key_len) {
    case 16: return EVP_aes_128_cbc();
    case 24: return EVP_aes_192_cbc();
    case 32: return EVP_aes_256_cbc();
    default: return NULL;
  }
}

static const EVP_CIPHER *ctr_for(size_t key_len) {
  switch (key_len) {
    case 16: return EVP_aes_128_ctr();
    case 24: return EVP_aes_192_ctr();
    case 32: return EVP_aes_256_ctr();
    default: return NULL;
  }
}

// AES-GCM. WebCrypto puts the tag on the end of the ciphertext, which is what
// BoringSSL's AEAD does, so there is nothing to move here.
static void run_gcm(SubtleWork *s, int decrypt) {
  if (s->err[0]) return;
  const EVP_AEAD *aead = gcm_for(s->key->raw_len);
  if (!aead) {
    fail(s, "an AES key is 128, 192 or 256 bits");
    return;
  }
  // `tagLength` is in bits and defaults to 128. The specification allows 32,
  // 64, 96, 104, 112, 120 and 128, and BoringSSL takes any of them.
  size_t tag = s->n0 > 0 ? (size_t)s->n0 / 8 : 16;
  EVP_AEAD_CTX ctx;
  if (!EVP_AEAD_CTX_init(&ctx, aead, s->key->raw, s->key->raw_len, tag, NULL)) {
    fail(s, "the tag length is not one AES-GCM allows");
    return;
  }
  size_t max = decrypt ? s->data_len : s->data_len + tag;
  uint8_t *out = malloc(max ? max : 1);
  if (!out) trap("out of memory encrypting");
  size_t n = 0;
  int ok = decrypt
      ? EVP_AEAD_CTX_open(&ctx, out, &n, max, s->aux, s->aux_len, s->data,
                          s->data_len, s->info, s->info_len)
      : EVP_AEAD_CTX_seal(&ctx, out, &n, max, s->aux, s->aux_len, s->data,
                          s->data_len, s->info, s->info_len);
  EVP_AEAD_CTX_cleanup(&ctx);
  if (!ok) {
    free(out);
    // Node's wording for a tag that does not check out, which is the one
    // failure here a program is expected to handle.
    fail(s, decrypt ? "Cipher job failed" : "encryption failed");
    return;
  }
  s->out = out;
  s->out_len = n;
}

// AES-CBC and AES-CTR, which are the block modes with no tag.
static void run_block(SubtleWork *s, int decrypt) {
  if (s->err[0]) return;
  const EVP_CIPHER *c = s->alg == ALG_AES_CBC ? cbc_for(s->key->raw_len)
                                              : ctr_for(s->key->raw_len);
  if (!c) {
    fail(s, "an AES key is 128, 192 or 256 bits");
    return;
  }
  if (s->aux_len != 16) {
    fail(s, s->alg == ALG_AES_CBC ? "the AES-CBC iv is 16 bytes"
                                  : "the AES-CTR counter is 16 bytes");
    return;
  }
  // The counter block wraps within its low `length` bits, and BoringSSL's CTR
  // counts the whole 128. Where the message is short enough that the counter
  // cannot reach the wrap the two agree exactly; where it is not, this refuses
  // rather than producing a keystream that diverges partway through.
  if (s->alg == ALG_AES_CTR) {
    double bits = s->n0 > 0 ? s->n0 : 128;
    uint64_t blocks = (uint64_t)((s->data_len + 15) / 16);
    if (bits < 64 && blocks > ((uint64_t)1 << (unsigned)bits)) {
      fail(s, "this AES-CTR message wraps its counter, which is not built here");
      return;
    }
  }
  EVP_CIPHER_CTX *ctx = EVP_CIPHER_CTX_new();
  if (!ctx) {
    fail(s, "encryption failed");
    return;
  }
  size_t max = s->data_len + 32;
  uint8_t *out = malloc(max);
  if (!out) trap("out of memory encrypting");
  int n = 0, extra = 0, ok = 1;
  ok = ok && EVP_CipherInit_ex(ctx, c, NULL, s->key->raw, s->aux, !decrypt);
  // CTR has no padding to ask about and CBC always pads, which is what
  // WebCrypto says: there is no unpadded CBC in the specification.
  ok = ok && EVP_CipherUpdate(ctx, out, &n, s->data, (int)s->data_len);
  ok = ok && EVP_CipherFinal_ex(ctx, out + n, &extra);
  EVP_CIPHER_CTX_free(ctx);
  if (!ok) {
    free(out);
    fail(s, decrypt ? "Cipher job failed" : "encryption failed");
    return;
  }
  s->out = out;
  s->out_len = (size_t)n + (size_t)extra;
}

// RSA-OAEP, which is the one public-key cipher WebCrypto has.
static void run_oaep(SubtleWork *s, int decrypt) {
  if (s->err[0]) return;
  EVP_PKEY_CTX *ctx = EVP_PKEY_CTX_new(s->key->pkey, NULL);
  if (!ctx) {
    fail(s, "encryption failed");
    return;
  }
  const EVP_MD *md = s->key->md ? s->key->md : EVP_sha256();
  int ok = decrypt ? EVP_PKEY_decrypt_init(ctx) : EVP_PKEY_encrypt_init(ctx);
  ok = ok && EVP_PKEY_CTX_set_rsa_padding(ctx, RSA_PKCS1_OAEP_PADDING);
  ok = ok && EVP_PKEY_CTX_set_rsa_oaep_md(ctx, md);
  ok = ok && EVP_PKEY_CTX_set_rsa_mgf1_md(ctx, md);
  if (ok && s->aux_len) {
    // The label, which the context takes ownership of and frees itself.
    uint8_t *label = OPENSSL_memdup(s->aux, s->aux_len);
    if (!label || !EVP_PKEY_CTX_set0_rsa_oaep_label(ctx, label, s->aux_len)) {
      OPENSSL_free(label);
      ok = 0;
    }
  }
  size_t n = 0;
  ok = ok && (decrypt ? EVP_PKEY_decrypt(ctx, NULL, &n, s->data, s->data_len)
                      : EVP_PKEY_encrypt(ctx, NULL, &n, s->data, s->data_len));
  uint8_t *out = ok ? malloc(n ? n : 1) : NULL;
  if (ok && !out) trap("out of memory encrypting");
  ok = ok && (decrypt ? EVP_PKEY_decrypt(ctx, out, &n, s->data, s->data_len)
                      : EVP_PKEY_encrypt(ctx, out, &n, s->data, s->data_len));
  EVP_PKEY_CTX_free(ctx);
  if (!ok) {
    free(out);
    fail(s, decrypt ? "Cipher job failed" : "encryption failed");
    return;
  }
  s->out = out;
  s->out_len = n;
}

// The three AES modes, which share a key shape and nothing else. RSA-OAEP is
// not here: it is `run_oaep` on its own, so a program that only does symmetric
// work never reaches an `EVP_PKEY`.
static void run_block_or_gcm(SubtleWork *s, int decrypt) {
  if (s->alg == ALG_AES_GCM) {
    run_gcm(s, decrypt);
  } else {
    run_block(s, decrypt);
  }
}

// ---------------------------------------------------------- sign and verify

// An ECDSA signature is DER in BoringSSL and the raw `r || s` pair in
// WebCrypto, each half padded to the field width. These two are the
// conversion, and they are the only place this file rewrites what the library
// produced.
static uint8_t *ecdsa_der_to_raw(const uint8_t *der, size_t der_len, size_t half,
                                 size_t *out_len) {
  ECDSA_SIG *sig = ECDSA_SIG_from_bytes(der, der_len);
  if (!sig) return NULL;
  uint8_t *out = calloc(1, half * 2);
  if (!out) trap("out of memory signing");
  const BIGNUM *r = NULL, *ss = NULL;
  ECDSA_SIG_get0(sig, &r, &ss);
  if (!BN_bn2bin_padded(out, half, r) || !BN_bn2bin_padded(out + half, half, ss)) {
    free(out);
    ECDSA_SIG_free(sig);
    return NULL;
  }
  ECDSA_SIG_free(sig);
  *out_len = half * 2;
  return out;
}

static uint8_t *ecdsa_raw_to_der(const uint8_t *raw, size_t raw_len, size_t half,
                                 size_t *out_len) {
  if (raw_len != half * 2) return NULL;
  ECDSA_SIG *sig = ECDSA_SIG_new();
  if (!sig) return NULL;
  BIGNUM *r = BN_bin2bn(raw, half, NULL);
  BIGNUM *ss = BN_bin2bn(raw + half, half, NULL);
  if (!r || !ss || !ECDSA_SIG_set0(sig, r, ss)) {
    BN_free(r);
    BN_free(ss);
    ECDSA_SIG_free(sig);
    return NULL;
  }
  uint8_t *der = NULL;
  size_t n = 0;
  int ok = ECDSA_SIG_to_bytes(&der, &n, sig);
  ECDSA_SIG_free(sig);
  if (!ok) return NULL;
  uint8_t *out = malloc(n);
  if (!out) trap("out of memory verifying");
  memcpy(out, der, n);
  OPENSSL_free(der);
  *out_len = n;
  return out;
}

// The padding an RSA signature uses, and the salt where it is PSS.
static int rsa_sign_ctx(SubtleWork *s, EVP_PKEY_CTX *pctx) {
  if (s->alg == ALG_RSA_PKCS1) {
    return EVP_PKEY_CTX_set_rsa_padding(pctx, RSA_PKCS1_PADDING);
  }
  const EVP_MD *md = s->key->md ? s->key->md : EVP_sha256();
  // `saltLength` has no default in the specification: the caller always writes
  // one, and the lowering refuses a `RSA-PSS` without it.
  int salt = (int)s->n0;
  return EVP_PKEY_CTX_set_rsa_padding(pctx, RSA_PKCS1_PSS_PADDING)
      && EVP_PKEY_CTX_set_rsa_pss_saltlen(pctx, salt)
      && EVP_PKEY_CTX_set_rsa_mgf1_md(pctx, md);
}

static void run_hmac_sign(SubtleWork *s) {
  unsigned char out[EVP_MAX_MD_SIZE];
  unsigned int n = 0;
  const EVP_MD *md = s->key->md ? s->key->md : EVP_sha256();
  if (!HMAC(md, s->key->raw, s->key->raw_len, s->data, s->data_len, out, &n)) {
    fail(s, "signing failed");
    return;
  }
  s->out = malloc(n);
  if (!s->out) trap("out of memory signing");
  memcpy(s->out, out, n);
  s->out_len = n;
}

static void run_hmac_verify(SubtleWork *s) {
  unsigned char out[EVP_MAX_MD_SIZE];
  unsigned int n = 0;
  const EVP_MD *md = s->key->md ? s->key->md : EVP_sha256();
  if (!HMAC(md, s->key->raw, s->key->raw_len, s->data, s->data_len, out, &n)) {
    fail(s, "verification failed");
    return;
  }
  s->flag = s->aux_len == n && CRYPTO_memcmp(s->aux, out, n) == 0;
}

static void run_pkey_sign(SubtleWork *s) {
  EVP_MD_CTX *ctx = EVP_MD_CTX_new();
  if (!ctx) {
    fail(s, "signing failed");
    return;
  }
  uint8_t *sig = NULL;
  size_t n = 0;
  int ok;
  if (s->alg == ALG_ED25519) {
    // Ed25519 hashes internally, so it is the one-shot rather than the
    // streaming form and takes no digest.
    ok = EVP_DigestSignInit(ctx, NULL, NULL, NULL, s->key->pkey)
      && EVP_DigestSign(ctx, NULL, &n, s->data, s->data_len);
    sig = ok ? malloc(n) : NULL;
    if (ok && !sig) trap("out of memory signing");
    ok = ok && EVP_DigestSign(ctx, sig, &n, s->data, s->data_len);
  } else {
    EVP_PKEY_CTX *pctx = NULL;
    const EVP_MD *md = s->md ? s->md : (s->key->md ? s->key->md : EVP_sha256());
    ok = EVP_DigestSignInit(ctx, &pctx, md, NULL, s->key->pkey);
    if (ok && (s->alg == ALG_RSA_PKCS1 || s->alg == ALG_RSA_PSS)) {
      ok = rsa_sign_ctx(s, pctx);
    }
    ok = ok && EVP_DigestSignUpdate(ctx, s->data, s->data_len)
            && EVP_DigestSignFinal(ctx, NULL, &n);
    sig = ok ? malloc(n) : NULL;
    if (ok && !sig) trap("out of memory signing");
    ok = ok && EVP_DigestSignFinal(ctx, sig, &n);
  }
  EVP_MD_CTX_free(ctx);
  if (!ok) {
    free(sig);
    fail(s, "signing failed");
    return;
  }
  if (s->alg == ALG_ECDSA) {
    size_t raw_len = 0;
    uint8_t *raw = ecdsa_der_to_raw(sig, n, ec_field_bytes(s->key->curve), &raw_len);
    free(sig);
    if (!raw) {
      fail(s, "signing failed");
      return;
    }
    s->out = raw;
    s->out_len = raw_len;
    return;
  }
  s->out = sig;
  s->out_len = n;
}

static void run_pkey_verify(SubtleWork *s) {
  // The signature, in whatever encoding the library expects. Only ECDSA
  // differs from what the caller handed over.
  uint8_t *sig = s->aux;
  size_t sig_len = s->aux_len;
  uint8_t *owned = NULL;
  if (s->alg == ALG_ECDSA) {
    owned = ecdsa_raw_to_der(s->aux, s->aux_len, ec_field_bytes(s->key->curve), &sig_len);
    if (!owned) {
      // A signature that is not the right width is not this key's, which is
      // `false` rather than a failure: node answers the same.
      s->flag = 0;
      return;
    }
    sig = owned;
  }
  EVP_MD_CTX *ctx = EVP_MD_CTX_new();
  if (!ctx) {
    free(owned);
    fail(s, "verification failed");
    return;
  }
  int ok;
  if (s->alg == ALG_ED25519) {
    ok = EVP_DigestVerifyInit(ctx, NULL, NULL, NULL, s->key->pkey)
      && EVP_DigestVerify(ctx, sig, sig_len, s->data, s->data_len);
  } else {
    EVP_PKEY_CTX *pctx = NULL;
    const EVP_MD *md = s->md ? s->md : (s->key->md ? s->key->md : EVP_sha256());
    ok = EVP_DigestVerifyInit(ctx, &pctx, md, NULL, s->key->pkey);
    if (ok && (s->alg == ALG_RSA_PKCS1 || s->alg == ALG_RSA_PSS)) {
      ok = rsa_sign_ctx(s, pctx);
    }
    ok = ok && EVP_DigestVerifyUpdate(ctx, s->data, s->data_len)
            && EVP_DigestVerifyFinal(ctx, sig, sig_len);
  }
  EVP_MD_CTX_free(ctx);
  free(owned);
  // A signature that does not check out is `false`, not a rejection, so the
  // error queue is emptied rather than reported.
  ERR_clear_error();
  s->flag = ok ? 1 : 0;
}

// ------------------------------------------------------------ the derivations

// HKDF and PBKDF2, which stretch a secret this runtime already holds as bytes.
static void run_kdf(SubtleWork *s) {
  size_t bits = (size_t)s->n1;
  if (bits == 0 || bits % 8 != 0) {
    fail(s, "a derived length is a whole number of bytes");
    return;
  }
  size_t n = bits / 8;
  uint8_t *out = malloc(n);
  if (!out) trap("out of memory deriving");
  const EVP_MD *md = s->md ? s->md : EVP_sha256();
  int ok = s->alg == ALG_HKDF
      ? HKDF(out, n, md, s->key->raw, s->key->raw_len, s->aux, s->aux_len,
             s->info, s->info_len)
      : PKCS5_PBKDF2_HMAC((const char *)s->key->raw, s->key->raw_len,
                          s->aux, s->aux_len, (uint32_t)s->n0, md, n, out);
  if (!ok) {
    free(out);
    fail(s, "derivation failed");
    return;
  }
  s->out = out;
  s->out_len = n;
}

// ECDH and X25519, whose derived material is the shared secret and whose
// length is a cut of it rather than a parameter to the agreement.
static void run_agree(SubtleWork *s) {
  size_t bits = (size_t)s->n1;
  uint8_t *secret = NULL;
  size_t secret_len = 0;
  if (s->alg == ALG_X25519) {
    secret = malloc(32);
    if (!secret) trap("out of memory deriving");
    secret_len = 32;
    size_t priv = 32, pub = 32;
    uint8_t privk[32], pubk[32];
    if (!EVP_PKEY_get_raw_private_key(s->key->pkey, privk, &priv)
        || !EVP_PKEY_get_raw_public_key(s->peer->pkey, pubk, &pub)
        || !X25519(secret, privk, pubk)) {
      OPENSSL_cleanse(privk, sizeof privk);
      free(secret);
      fail(s, "derivation failed");
      return;
    }
    OPENSSL_cleanse(privk, sizeof privk);
  } else {
    EVP_PKEY_CTX *ctx = EVP_PKEY_CTX_new(s->key->pkey, NULL);
    int ok = ctx && EVP_PKEY_derive_init(ctx)
             && EVP_PKEY_derive_set_peer(ctx, s->peer->pkey)
             && EVP_PKEY_derive(ctx, NULL, &secret_len);
    secret = ok ? malloc(secret_len) : NULL;
    if (ok && !secret) trap("out of memory deriving");
    ok = ok && EVP_PKEY_derive(ctx, secret, &secret_len);
    EVP_PKEY_CTX_free(ctx);
    if (!ok) {
      free(secret);
      fail(s, "derivation failed");
      return;
    }
  }
  // `deriveBits(alg, key, null)` takes the whole agreement, which is what the
  // specification added for ECDH and X25519; a length asks for a prefix of it.
  size_t want = bits == 0 ? secret_len : bits / 8;
  if (bits % 8 != 0 || want > secret_len) {
    OPENSSL_cleanse(secret, secret_len);
    free(secret);
    fail(s, "the derived length is longer than the agreement");
    return;
  }
  s->out = secret;
  s->out_len = want;
}

// ------------------------------------------------------------ key generation

// The default HMAC key length is the digest's block size, which is what the
// specification says and what node produces.
static size_t hmac_default_len(const EVP_MD *md) {
  return EVP_MD_block_size(md);
}

// The public half of a key pair, as a key of its own: marshalled out and
// parsed back, which is the one operation BoringSSL offers for it and is what
// keeps a `public` key unable to sign.
static EVP_PKEY *pkey_public_half(EVP_PKEY *priv) {
  CBB cbb;
  uint8_t *der = NULL;
  size_t der_len = 0;
  if (!CBB_init(&cbb, 512) || !EVP_marshal_public_key(&cbb, priv)
      || !CBB_finish(&cbb, &der, &der_len)) {
    CBB_cleanup(&cbb);
    return NULL;
  }
  CBS cbs;
  CBS_init(&cbs, der, der_len);
  EVP_PKEY *pub = EVP_parse_public_key(&cbs);
  OPENSSL_free(der);
  return pub;
}

// A secret key is random bytes and nothing else, so it reaches none of the
// key machinery below.
static void run_gen_secret(SubtleWork *s) {
  if (s->err[0]) return;
  size_t n = s->alg == ALG_HMAC
      ? (s->n0 > 0 ? (size_t)s->n0 / 8 : hmac_default_len(s->md ? s->md : EVP_sha256()))
      : (size_t)s->n0 / 8;
  if (s->alg != ALG_HMAC && n != 16 && n != 24 && n != 32) {
    fail(s, "an AES key is 128, 192 or 256 bits");
    return;
  }
  s->secret = malloc(n ? n : 1);
  if (!s->secret) trap("out of memory generating a key");
  s->secret_len = n;
  s->pkey_type[0] = KEY_SECRET;
  if (n && !RAND_bytes(s->secret, n)) fail(s, "random bytes are not available");
}

// One family each. Each answers non-zero and fills both halves, or answers
// zero having freed whatever it made; `crypto.subtle` reaches them through the
// switch below and `crypto.generateKeyPairSync` reaches one directly.
//
// **The split buys no size here, which is worth writing down because the rest
// of this file's splits do.** An Ed25519 program is 778,096 bytes and an RSA
// one 778,288, against 61,320 for a program whose only key is a secret one:
// what costs is `EVP_PKEY` at all. Constructing one goes through the method
// table, and that table names every key method BoringSSL has, which is the
// same mechanism the note about `EVP_parse_public_key` describes. Getting the
// 717 KB back would mean an Ed25519 key that is 32 bytes rather than an
// `EVP_PKEY`, and then it is not the key the other API hands out.
//
// What the split is still for is that the algorithm is chosen where every
// other algorithm here is chosen: at the call, by the name written there.

// The public half is a key of its own rather than a second reference to the
// private one. Sharing an `EVP_PKEY` would let a key of type `public` sign,
// which is the whole of what the split is for.
static int gen_rsa(double bits, double exponent, EVP_PKEY **pub, EVP_PKEY **priv) {
  RSA *rsa = RSA_new();
  BIGNUM *e = BN_new();
  // `publicExponent` arrives as the number the caller wrote, which is 65537 in
  // every program anybody has written and 3 in the rest.
  int ok = rsa && e && BN_set_word(e, (BN_ULONG)(exponent > 0 ? exponent : 65537))
           && RSA_generate_key_ex(rsa, (int)bits, e, NULL);
  BN_free(e);
  if (!ok) {
    RSA_free(rsa);
    return 0;
  }
  EVP_PKEY *sk = EVP_PKEY_new();
  EVP_PKEY_assign_RSA(sk, rsa);
  EVP_PKEY *pk = pkey_public_half(sk);
  if (!pk) {
    EVP_PKEY_free(sk);
    return 0;
  }
  *pub = pk;
  *priv = sk;
  return 1;
}

static int gen_ec(int curve, EVP_PKEY **pub, EVP_PKEY **priv) {
  EC_KEY *ec = EC_KEY_new_by_curve_name(curve);
  if (!ec || !EC_KEY_generate_key(ec)) {
    EC_KEY_free(ec);
    return 0;
  }
  EVP_PKEY *sk = EVP_PKEY_new();
  EVP_PKEY_assign_EC_KEY(sk, ec);
  EC_KEY *pubec = EC_KEY_new_by_curve_name(curve);
  EVP_PKEY *pk = EVP_PKEY_new();
  if (!pubec || !pk || !EC_KEY_set_public_key(pubec, EC_KEY_get0_public_key(ec))) {
    EC_KEY_free(pubec);
    EVP_PKEY_free(pk);
    EVP_PKEY_free(sk);
    return 0;
  }
  EVP_PKEY_assign_EC_KEY(pk, pubec);
  *pub = pk;
  *priv = sk;
  return 1;
}

static int gen_25519(int ed, EVP_PKEY **pub, EVP_PKEY **priv) {
  uint8_t pubk[32], privk[64];
  int type = ed ? EVP_PKEY_ED25519 : EVP_PKEY_X25519;
  if (ed) {
    ED25519_keypair(pubk, privk);
  } else {
    X25519_keypair(pubk, privk);
  }
  EVP_PKEY *sk = EVP_PKEY_new_raw_private_key(type, NULL, privk, 32);
  EVP_PKEY *pk = EVP_PKEY_new_raw_public_key(type, NULL, pubk, 32);
  OPENSSL_cleanse(privk, sizeof privk);
  if (!sk || !pk) {
    EVP_PKEY_free(sk);
    EVP_PKEY_free(pk);
    return 0;
  }
  *pub = pk;
  *priv = sk;
  return 1;
}

static int gen_mlkem(int level, EVP_PKEY **pub, EVP_PKEY **priv) {
  const EVP_PKEY_ALG *ka =
      (level == 1024) ? EVP_pkey_ml_kem_1024() : EVP_pkey_ml_kem_768();
  EVP_PKEY *sk = EVP_PKEY_generate_from_alg(ka);
  if (!sk) return 0;
  EVP_PKEY *pk = pkey_public_half(sk);
  if (!pk) {
    EVP_PKEY_free(sk);
    return 0;
  }
  *pub = pk;
  *priv = sk;
  return 1;
}

static void run_gen_pair(SubtleWork *s) {
  if (s->err[0]) return;
  EVP_PKEY *pub = NULL, *priv = NULL;
  int ok;
  switch (s->alg) {
    case ALG_AES_GCM:
    case ALG_AES_CBC:
    case ALG_AES_CTR:
    case ALG_HMAC: fail(s, "this algorithm has one key, not a pair"); return;
    case ALG_RSA_OAEP:
    case ALG_RSA_PKCS1:
    case ALG_RSA_PSS: ok = gen_rsa(s->n0, s->n1, &pub, &priv); break;
    case ALG_ECDSA:
    case ALG_ECDH: ok = gen_ec(s->curve, &pub, &priv); break;
    case ALG_ED25519:
    case ALG_X25519: ok = gen_25519(s->alg == ALG_ED25519, &pub, &priv); break;
    case ALG_ML_KEM_768: ok = gen_mlkem(768, &pub, &priv); break;
    case ALG_ML_KEM_1024: ok = gen_mlkem(1024, &pub, &priv); break;
    default: fail(s, "this algorithm has no key to generate"); return;
  }
  if (!ok) {
    fail(s, "key generation failed");
    return;
  }
  s->pkey[0] = pub;
  s->pkey_type[0] = KEY_PUBLIC;
  s->pkey[1] = priv;
  s->pkey_type[1] = KEY_PRIVATE;
}

// -------------------------------------------------------- import and export

enum { FMT_RAW = 0, FMT_SPKI = 1, FMT_PKCS8 = 2, FMT_RAW_PUBLIC = 3, FMT_RAW_SEED = 4 };

double ts_subtle_format_of(TsString *fmt) {
  if (!fmt) return -1.0;
  const char *n = ts_str_flatten(fmt);
  int64_t len = fmt->len;
  if (len == 3 && memcmp(n, "raw", 3) == 0) return (double)FMT_RAW;
  if (len == 4 && memcmp(n, "spki", 4) == 0) return (double)FMT_SPKI;
  if (len == 5 && memcmp(n, "pkcs8", 5) == 0) return (double)FMT_PKCS8;
  if (len == 10 && memcmp(n, "raw-public", 10) == 0) return (double)FMT_RAW_PUBLIC;
  if (len == 8 && memcmp(n, "raw-seed", 8) == 0) return (double)FMT_RAW_SEED;
  return -1.0;
}

TsPromise *ts_subtle_reject(TsString *msg) {
  TsPromise *p = tsi_promise_for_void();
  const char *text = msg ? tsi_cstr(msg) : "crypto.subtle operation failed";
  tsi_promise_settle_error(p, text);
  return p;
}

double ts_subtle_bytes_to_u32(TsArray *arr) {
  if (!arr || !arr->data || arr->len <= 0) return 0.0;
  const uint8_t *p = (const uint8_t *)arr->data;
  int64_t i = 0, n = arr->len;
  while (i < n && p[i] == 0) i++;
  if (i == n || n - i > 4) return 0.0;
  uint32_t v = 0;
  for (; i < n; i++) v = (v << 8) | p[i];
  return (double)v;
}

// The `EVP_PKEY` type a name implies, for the raw formats that carry no
// algorithm identifier of their own.
static int raw_pkey_type(int alg) {
  switch (alg) {
    case ALG_ED25519: return EVP_PKEY_ED25519;
    case ALG_X25519: return EVP_PKEY_X25519;
    default: return 0;
  }
}

// A secret key, which is its bytes and nothing else. Separate so that a
// program importing one never reaches a key parser.
static void run_import_secret(SubtleWork *s) {
  if (s->err[0]) return;
  s->secret = malloc(s->data_len ? s->data_len : 1);
  if (!s->secret) trap("out of memory importing a key");
  memcpy(s->secret, s->data, s->data_len);
  s->secret_len = s->data_len;
  s->pkey_type[0] = KEY_SECRET;
}

static void run_import_pkey(SubtleWork *s) {
  if (s->err[0]) return;
  if (s->alg == ALG_ML_KEM_768 || s->alg == ALG_ML_KEM_1024) {
    const EVP_PKEY_ALG *ka = (s->alg == ALG_ML_KEM_1024)
                                 ? EVP_pkey_ml_kem_1024()
                                 : EVP_pkey_ml_kem_768();
    EVP_PKEY *p = NULL;
    int ktype = KEY_PUBLIC;
    if (s->format == FMT_RAW_PUBLIC || s->format == FMT_RAW) {
      p = EVP_PKEY_from_raw_public_key(ka, s->data, s->data_len);
      ktype = KEY_PUBLIC;
    } else if (s->format == FMT_RAW_SEED) {
      p = EVP_PKEY_from_private_seed(ka, s->data, s->data_len);
      ktype = KEY_PRIVATE;
    } else if (s->format == FMT_SPKI) {
      p = EVP_PKEY_from_subject_public_key_info(s->data, s->data_len, &ka, 1);
      ktype = KEY_PUBLIC;
    } else if (s->format == FMT_PKCS8) {
      p = EVP_PKEY_from_private_key_info(s->data, s->data_len, &ka, 1);
      ktype = KEY_PRIVATE;
    } else {
      fail(s, "unsupported key format");
      return;
    }
    if (!p) {
      ERR_clear_error();
      fail(s, "this is not a valid key");
      return;
    }
    s->pkey[0] = p;
    s->pkey_type[0] = ktype;
    return;
  }
  if (s->format == FMT_RAW_SEED) {
    fail(s, "unsupported key format");
    return;
  }
  if (s->format == FMT_RAW || s->format == FMT_RAW_PUBLIC) {
    int raw_type = raw_pkey_type(s->alg);
    if (raw_type) {
      // Ed25519 and X25519 raw: the 32-byte public key. The private half has
      // no raw format in WebCrypto, which spells it as pkcs8.
      EVP_PKEY *p = EVP_PKEY_new_raw_public_key(raw_type, NULL, s->data, s->data_len);
      if (!p) {
        ERR_clear_error();
        fail(s, "this is not a valid key");
        return;
      }
      s->pkey[0] = p;
      s->pkey_type[0] = KEY_PUBLIC;
      return;
    }
    // The uncompressed point, which is what WebCrypto's raw EC format is.
    EC_KEY *ec = EC_KEY_new_by_curve_name(s->curve);
    if (!ec || !EC_KEY_oct2key(ec, s->data, s->data_len, NULL)) {
      EC_KEY_free(ec);
      ERR_clear_error();
      fail(s, "this is not a valid key");
      return;
    }
    EVP_PKEY *p = EVP_PKEY_new();
    EVP_PKEY_assign_EC_KEY(p, ec);
    s->pkey[0] = p;
    s->pkey_type[0] = KEY_PUBLIC;
    return;
  }
  CBS cbs;
  CBS_init(&cbs, s->data, s->data_len);
  EVP_PKEY *p = s->format == FMT_SPKI ? EVP_parse_public_key(&cbs)
                                      : EVP_parse_private_key(&cbs);
  if (!p || CBS_len(&cbs) != 0) {
    EVP_PKEY_free(p);
    ERR_clear_error();
    fail(s, "this is not a valid key");
    return;
  }
  s->pkey[0] = p;
  s->pkey_type[0] = s->format == FMT_SPKI ? KEY_PUBLIC : KEY_PRIVATE;
}

// The raw form: a secret key's bytes, an EC public point, or a 32-byte
// Ed25519 or X25519 public key, or an ML-KEM raw-public / raw-seed.
static void run_export_raw(SubtleWork *s) {
  if (s->err[0]) return;
  TsCryptoKey *k = s->key;
  if (!k->extractable) {
    fail(s, "key is not extractable");
    return;
  }
  if (s->format == FMT_RAW_SEED) {
    if (!k->pkey || k->type != KEY_PRIVATE) {
      fail(s, "raw-seed export requires a private key");
      return;
    }
    size_t n = 0;
    if (!EVP_PKEY_get_private_seed(k->pkey, NULL, &n) || n == 0) {
      fail(s, "this key has no raw-seed form");
      return;
    }
    uint8_t *out = malloc(n);
    if (!out) trap("out of memory exporting a key");
    if (!EVP_PKEY_get_private_seed(k->pkey, out, &n)) {
      free(out);
      fail(s, "export failed");
      return;
    }
    s->out = out;
    s->out_len = n;
    return;
  }
  if (k->raw) {
    s->out = malloc(k->raw_len ? k->raw_len : 1);
    if (!s->out) trap("out of memory exporting a key");
    memcpy(s->out, k->raw, k->raw_len);
    s->out_len = k->raw_len;
    return;
  }
  if (k->type != KEY_PUBLIC) {
    fail(s, "a private key has no raw form; export it as pkcs8");
    return;
  }
  if (k->alg == ALG_ED25519 || k->alg == ALG_X25519
      || k->alg == ALG_ML_KEM_768 || k->alg == ALG_ML_KEM_1024) {
    size_t n = 0;
    if (!EVP_PKEY_get_raw_public_key(k->pkey, NULL, &n) || n == 0) {
      fail(s, "export failed");
      return;
    }
    uint8_t *out = malloc(n);
    if (!out) trap("out of memory exporting a key");
    if (!EVP_PKEY_get_raw_public_key(k->pkey, out, &n)) {
      free(out);
      fail(s, "export failed");
      return;
    }
    s->out = out;
    s->out_len = n;
    return;
  }
  const EC_KEY *ec = EVP_PKEY_get0_EC_KEY(k->pkey);
  if (!ec) {
    fail(s, "this key has no raw form");
    return;
  }
  size_t n = EC_POINT_point2oct(EC_KEY_get0_group(ec), EC_KEY_get0_public_key(ec),
                                POINT_CONVERSION_UNCOMPRESSED, NULL, 0, NULL);
  uint8_t *out = malloc(n ? n : 1);
  if (!out) trap("out of memory exporting a key");
  if (!EC_POINT_point2oct(EC_KEY_get0_group(ec), EC_KEY_get0_public_key(ec),
                          POINT_CONVERSION_UNCOMPRESSED, out, n, NULL)) {
    free(out);
    fail(s, "export failed");
    return;
  }
  s->out = out;
  s->out_len = n;
}

// SubjectPublicKeyInfo and PrivateKeyInfo, which is where the key marshallers
// are reached and nowhere else.
static void run_export_der(SubtleWork *s) {
  if (s->err[0]) return;
  TsCryptoKey *k = s->key;
  if (!k->extractable) {
    fail(s, "key is not extractable");
    return;
  }
  if (!k->pkey) {
    fail(s, "a secret key has only a raw form");
    return;
  }
  CBB cbb;
  uint8_t *der = NULL;
  size_t der_len = 0;
  int ok = CBB_init(&cbb, 512)
           && (s->format == FMT_SPKI ? EVP_marshal_public_key(&cbb, k->pkey)
                                     : EVP_marshal_private_key(&cbb, k->pkey))
           && CBB_finish(&cbb, &der, &der_len);
  if (!ok) {
    CBB_cleanup(&cbb);
    fail(s, "export failed");
    return;
  }
  s->out = malloc(der_len);
  if (!s->out) trap("out of memory exporting a key");
  memcpy(s->out, der, der_len);
  s->out_len = der_len;
  OPENSSL_free(der);
}

// The completion of a derivation whose bits become a key rather than an
// answer. Shared by the two derive-to-key entries below.
static void derived_to_key(SubtleWork *s) {
  if (s->err[0]) return;
  s->secret = s->out;
  s->secret_len = s->out_len;
  s->out = NULL;
  s->out_len = 0;
  s->alg = s->to_alg;
  s->md = s->to_md;
  s->pkey_type[0] = KEY_SECRET;
}

// One `run` per entry point rather than one switch over all of them, which is
// the whole of what keeps a program's size to what it uses.
//
// A switch on a field is a branch the linker cannot resolve, so a single
// dispatcher makes every algorithm reachable from every call: an AES-GCM
// program linked ML-KEM and ML-DSA, because `EVP_parse_public_key` walks every
// key method there is and one arm of that switch reached it. 929,512 bytes for
// an encrypt and a raw import. The algorithm is written out at the call in
// every case, so the choice belongs where the rest of the compile-time
// decisions are, and each of these pulls in exactly its own.
//
// Each clears BoringSSL's error queue on the way out: the queue is per-thread,
// and a pool thread that keeps one poisons the next operation that looks.
#define TS_SUBTLE_RUN(name, body)                     \
  static void name(TsWork *w) {                       \
    SubtleWork *s = (SubtleWork *)w;                  \
    body;                                             \
    ERR_clear_error();                                \
  }

// ---------------------------------------------------------- wrap and unwrap
//
// A wrap is an export and an encrypt; an unwrap is a decrypt and an import.
// Both run in one work item rather than as two chained promises: the second
// half would otherwise go on the loop behind whatever was queued when the
// first settled, and nothing between them is observable. The pieces are the
// ones each half already uses, called in order; what is new is only the order.

// AES-KW, RFC 3394, which is the wrapping algorithm neither cipher above
// reaches: a key wrap is not a cipher over a message and has no iv, its input
// must be a multiple of eight bytes, and its output is eight longer.
static void run_kw(SubtleWork *s, int unwrap) {
  if (s->err[0]) return;
  AES_KEY ak;
  if (!s->key->raw) {
    fail(s, "AES-KW needs a secret key");
    return;
  }
  unsigned bits = (unsigned)s->key->raw_len * 8;
  int ok = unwrap ? AES_set_decrypt_key(s->key->raw, bits, &ak) == 0
                  : AES_set_encrypt_key(s->key->raw, bits, &ak) == 0;
  if (!ok) {
    fail(s, "AES-KW needs a 128, 192 or 256 bit key");
    return;
  }
  if (s->data_len % 8 != 0 || s->data_len < (unwrap ? 24u : 16u)) {
    fail(s, "AES-KW wraps a whole number of eight-byte blocks");
    return;
  }
  size_t cap = unwrap ? s->data_len - 8 : s->data_len + 8;
  uint8_t *out = malloc(cap);
  if (!out) trap("out of memory wrapping a key");
  int n = unwrap ? AES_unwrap_key(&ak, NULL, out, s->data, s->data_len)
                 : AES_wrap_key(&ak, NULL, out, s->data, s->data_len);
  if (n < 0) {
    free(out);
    fail(s, unwrap ? "the wrapped key did not verify" : "wrap failed");
    return;
  }
  s->out = out;
  s->out_len = (size_t)n;
}

// What one half produced, as what the next half reads. `data` is the input
// everywhere here and `out` the result, so a composition is one move.
static int carry_over(SubtleWork *s) {
  if (s->err[0]) return 0;
  free(s->data);
  s->data = s->out;
  s->data_len = s->out_len;
  s->out = NULL;
  s->out_len = 0;
  return 1;
}

// The key being wrapped is `peer`; `key` is the one doing the wrapping, which
// is what the cipher half reads. Swapped around the export rather than given a
// field of its own, because every export here reads `s->key`.
static int wrap_export(SubtleWork *s) {
  if (s->err[0]) return 0;
  TsCryptoKey *outer = s->key;
  s->key = s->peer;
  if (s->format == FMT_RAW) {
    run_export_raw(s);
  } else {
    run_export_der(s);
  }
  s->key = outer;
  return carry_over(s);
}

// The unwrapped key is not the one that unwrapped it: what it is made of comes
// from the algorithm the call named for it, which travels in `to_alg` and
// `to_md` exactly as a derived key's does.
static int unwrap_arrived(SubtleWork *s) {
  if (!carry_over(s)) return 0;
  s->alg = s->to_alg;
  s->md = s->to_md;
  return 1;
}

TS_SUBTLE_RUN(run_wrap_aes_w, (wrap_export(s) && (run_block_or_gcm(s, 0), 1)))
TS_SUBTLE_RUN(run_wrap_oaep_w, (wrap_export(s) && (run_oaep(s, 0), 1)))
TS_SUBTLE_RUN(run_wrap_kw_w, (wrap_export(s) && (run_kw(s, 0), 1)))

// One per cipher family and per kind of key that comes out, because a program
// unwrapping an AES key must not link the key parser `run_import_pkey` reaches.
TS_SUBTLE_RUN(run_unwrap_aes_secret_w,
              (run_block_or_gcm(s, 1), unwrap_arrived(s) && (run_import_secret(s), 1)))
TS_SUBTLE_RUN(run_unwrap_aes_pkey_w,
              (run_block_or_gcm(s, 1), unwrap_arrived(s) && (run_import_pkey(s), 1)))
TS_SUBTLE_RUN(run_unwrap_oaep_secret_w,
              (run_oaep(s, 1), unwrap_arrived(s) && (run_import_secret(s), 1)))
TS_SUBTLE_RUN(run_unwrap_oaep_pkey_w,
              (run_oaep(s, 1), unwrap_arrived(s) && (run_import_pkey(s), 1)))
TS_SUBTLE_RUN(run_unwrap_kw_secret_w,
              (run_kw(s, 1), unwrap_arrived(s) && (run_import_secret(s), 1)))
TS_SUBTLE_RUN(run_unwrap_kw_pkey_w,
              (run_kw(s, 1), unwrap_arrived(s) && (run_import_pkey(s), 1)))

TS_SUBTLE_RUN(run_digest_w, run_digest(s))
TS_SUBTLE_RUN(run_aes_w, run_block_or_gcm(s, s->op == OP_DECRYPT))
TS_SUBTLE_RUN(run_oaep_w, run_oaep(s, s->op == OP_DECRYPT))
TS_SUBTLE_RUN(run_hmac_sign_w, run_hmac_sign(s))
TS_SUBTLE_RUN(run_hmac_verify_w, run_hmac_verify(s))
TS_SUBTLE_RUN(run_pkey_sign_w, run_pkey_sign(s))
TS_SUBTLE_RUN(run_pkey_verify_w, run_pkey_verify(s))
TS_SUBTLE_RUN(run_kdf_w, run_kdf(s))
TS_SUBTLE_RUN(run_kdf_key_w, (run_kdf(s), derived_to_key(s)))
TS_SUBTLE_RUN(run_agree_w, run_agree(s))
TS_SUBTLE_RUN(run_agree_key_w, (run_agree(s), derived_to_key(s)))
TS_SUBTLE_RUN(run_gen_secret_w, run_gen_secret(s))
TS_SUBTLE_RUN(run_gen_pair_w, run_gen_pair(s))
TS_SUBTLE_RUN(run_import_secret_w, run_import_secret(s))
TS_SUBTLE_RUN(run_import_pkey_w, run_import_pkey(s))
TS_SUBTLE_RUN(run_export_raw_w, run_export_raw(s))
TS_SUBTLE_RUN(run_export_der_w, run_export_der(s))

// -------------------------------------------------------------- the entries
//
// One per member of `crypto.subtle`. Each takes the parameters that member's
// algorithms need, in fixed positions, because `crates/ferrits/src/build/lower/subtle.rs` has
// read the options object at the call and knows which of them the name it
// found actually uses. A parameter an algorithm has no use for arrives as null
// or zero.

TsPromise *ts_subtle_digest(TsString *alg, TsArray *data) {
  SubtleWork *s = work_new(OP_DIGEST);
  s->md = md_of(alg);
  s->data = copy_bytes(data, &s->data_len);
  if (!s->md) {
    s->dom = "NotSupportedError";
    fail(s, "Unrecognized algorithm name");
  }
  return start_bytes(s, run_digest_w);
}

// The one work item every cipher shares. `run` is what the caller picked, and
// what it picked is what decides which of BoringSSL the program links.
static SubtleWork *cipher_work(TsString *alg, TsCryptoKey *key, TsArray *data,
                               TsArray *iv, TsArray *aad, double n0,
                               int32_t decrypt) {
  SubtleWork *s = work_new(decrypt ? OP_DECRYPT : OP_ENCRYPT);
  s->alg = alg_of(alg);
  s->n0 = n0;
  s->data = copy_bytes(data, &s->data_len);
  s->aux = copy_bytes(iv, &s->aux_len);
  s->info = copy_bytes(aad, &s->info_len);
  s->key = key;
  ts_cryptokey_dup(key);
  if (key->alg != s->alg) fail(s, "the key is for a different algorithm");
  return s;
}

TsPromise *ts_subtle_aes(TsString *alg, TsCryptoKey *key, TsArray *data,
                         TsArray *iv, TsArray *aad, double n0, int32_t decrypt) {
  SubtleWork *s = cipher_work(alg, key, data, iv, aad, n0, decrypt);
  return start_bytes(s, run_aes_w);
}

TsPromise *ts_subtle_rsa_cipher(TsString *alg, TsCryptoKey *key, TsArray *data,
                                TsArray *label, int32_t decrypt) {
  SubtleWork *s = cipher_work(alg, key, data, label, NULL, 0, decrypt);
  return start_bytes(s, run_oaep_w);
}

static SubtleWork *sign_work(int op, TsString *alg, TsString *hash,
                             TsCryptoKey *key, TsArray *sig, TsArray *data,
                             double n0) {
  SubtleWork *s = work_new(op);
  s->alg = alg_of(alg);
  s->md = md_of(hash);
  s->n0 = n0;
  s->aux = copy_bytes(sig, &s->aux_len);
  s->data = copy_bytes(data, &s->data_len);
  s->key = key;
  ts_cryptokey_dup(key);
  if (key->alg != s->alg) fail(s, "the key is for a different algorithm");
  return s;
}

TsPromise *ts_subtle_hmac_sign(TsString *alg, TsCryptoKey *key, TsArray *data) {
  SubtleWork *s = sign_work(OP_SIGN, alg, NULL, key, NULL, data, 0);
  return start_bytes(s, run_hmac_sign_w);
}

TsPromise *ts_subtle_hmac_verify(TsString *alg, TsCryptoKey *key, TsArray *sig,
                                 TsArray *data) {
  SubtleWork *s = sign_work(OP_VERIFY, alg, NULL, key, sig, data, 0);
  return start(s, NULL, run_hmac_verify_w, flag_done);
}

TsPromise *ts_subtle_pkey_sign(TsString *alg, TsString *hash, TsCryptoKey *key,
                               TsArray *data, double n0) {
  SubtleWork *s = sign_work(OP_SIGN, alg, hash, key, NULL, data, n0);
  if (key->type == KEY_PUBLIC) fail(s, "a public key cannot sign");
  return start_bytes(s, run_pkey_sign_w);
}

TsPromise *ts_subtle_pkey_verify(TsString *alg, TsString *hash, TsCryptoKey *key,
                                 TsArray *sig, TsArray *data, double n0) {
  SubtleWork *s = sign_work(OP_VERIFY, alg, hash, key, sig, data, n0);
  return start(s, NULL, run_pkey_verify_w, flag_done);
}

static SubtleWork *derive_work(TsString *alg, TsString *hash, TsCryptoKey *key,
                               TsCryptoKey *peer, TsArray *salt, TsArray *info,
                               double n0, double bits, TsString *to_alg,
                               TsString *to_hash, int32_t extractable) {
  SubtleWork *s = work_new(OP_DERIVE);
  s->alg = alg_of(alg);
  s->md = md_of(hash);
  s->n0 = n0;
  s->n1 = bits;
  s->aux = copy_bytes(salt, &s->aux_len);
  s->info = copy_bytes(info, &s->info_len);
  s->to_alg = alg_of(to_alg);
  s->to_md = md_of(to_hash);
  s->extractable = extractable;
  s->key = key;
  ts_cryptokey_dup(key);
  if (peer) {
    s->peer = peer;
    ts_cryptokey_dup(peer);
    if (peer->alg != s->alg) fail(s, "the peer key is for a different algorithm");
  }
  if (key->alg != s->alg) fail(s, "the key is for a different algorithm");
  return s;
}

TsPromise *ts_subtle_kdf(TsString *alg, TsString *hash, TsCryptoKey *key,
                         TsArray *salt, TsArray *info, double n0, double bits) {
  SubtleWork *s =
      derive_work(alg, hash, key, NULL, salt, info, n0, bits, NULL, NULL, 0);
  return start_bytes(s, run_kdf_w);
}

TsPromise *ts_subtle_kdf_key(TsString *alg, TsString *hash, TsCryptoKey *key,
                             TsArray *salt, TsArray *info, double n0, double bits,
                             TsString *to_alg, TsString *to_hash,
                             int32_t extractable, TsString *usages) {
  SubtleWork *s = derive_work(alg, hash, key, NULL, salt, info, n0, bits, to_alg,
                              to_hash, extractable);
  set_usages(s, usages);
  if (s->to_alg == ALG_NONE) fail(s, "Unrecognized algorithm name");
  return start(s, &ts_elem_cryptokey, run_kdf_key_w, key_done);
}

TsPromise *ts_subtle_agree(TsString *alg, TsCryptoKey *key, TsCryptoKey *peer,
                           double bits) {
  SubtleWork *s =
      derive_work(alg, NULL, key, peer, NULL, NULL, 0, bits, NULL, NULL, 0);
  return start_bytes(s, run_agree_w);
}

TsPromise *ts_subtle_agree_key(TsString *alg, TsCryptoKey *key, TsCryptoKey *peer,
                               double bits, TsString *to_alg, TsString *to_hash,
                               int32_t extractable, TsString *usages) {
  SubtleWork *s = derive_work(alg, NULL, key, peer, NULL, NULL, 0, bits, to_alg,
                              to_hash, extractable);
  set_usages(s, usages);
  if (s->to_alg == ALG_NONE) fail(s, "Unrecognized algorithm name");
  return start(s, &ts_elem_cryptokey, run_agree_key_w, key_done);
}

// The secret-key half of `generateKey`, which answers one key.
TsPromise *ts_subtle_generate_into(TsString *alg, TsString *hash, double n0,
                                   int32_t extractable, TsString *usages,
                                   int32_t result_tag) {
  SubtleWork *s = work_new(OP_GENERATE);
  s->alg = alg_of(alg);
  s->md = md_of(hash);
  s->n0 = n0;
  s->extractable = extractable;
  s->result_tag = result_tag;
  set_usages(s, usages);
  if (s->alg == ALG_NONE) fail(s, "Unrecognized algorithm name");
  const TsElemOps *ops = result_tag >= 0 ? &elem_tagged_cryptokey : &ts_elem_cryptokey;
  return start(s, ops, run_gen_secret_w, key_done);
}

TsPromise *ts_subtle_generate(TsString *alg, TsString *hash, double n0,
                              int32_t extractable, TsString *usages) {
  return ts_subtle_generate_into(alg, hash, n0, extractable, usages, -1);
}

// And the asymmetric half, which answers the pair. Two entries rather than one
// because the promise carries a different thing: a key, or the record holding
// two of them.
TsPromise *ts_subtle_generate_pair_into(TsString *alg, TsString *hash, TsString *curve,
                                        double n0, double n1, int32_t extractable,
                                        TsString *usages, const TsElemOps *ops,
                                        int32_t result_tag) {
  SubtleWork *s = work_new(OP_GENERATE);
  s->alg = alg_of(alg);
  s->md = md_of(hash);
  s->curve = curve_of(curve);
  s->n0 = n0;
  s->n1 = n1;
  s->extractable = extractable;
  s->result_tag = result_tag;
  set_usages(s, usages);
  if ((s->alg == ALG_ECDSA || s->alg == ALG_ECDH) && s->curve == NID_undef) {
    fail(s, "Unrecognized algorithm name");
  }
  const TsElemOps *p_ops = ops;
  if (result_tag >= 0 && (!ops || !(ops->sum & TSI_SUM_TAGGED))) {
    p_ops = &elem_tagged_pair;
  }
  return start(s, p_ops, run_gen_pair_w, pair_done);
}

TsPromise *ts_subtle_generate_pair(TsString *alg, TsString *hash, TsString *curve,
                                   double n0, double n1, int32_t extractable,
                                   TsString *usages, const TsElemOps *ops) {
  return ts_subtle_generate_pair_into(alg, hash, curve, n0, n1, extractable, usages, ops, -1);
}

// The two entries a wrap and an unwrap are, one per cipher family and, for the
// unwrap, per kind of key that comes out. `format` is how the wrapped key was
// exported and `to_alg` what the unwrapped one is for.
static SubtleWork *wrap_work(int op, double format, TsString *wrap_alg,
                             TsCryptoKey *wrapping, TsCryptoKey *subject,
                             TsArray *data, TsArray *iv, TsArray *aad, double n0) {
  SubtleWork *s = work_new(op);
  s->alg = alg_of(wrap_alg);
  s->format = (int)format;
  s->n0 = n0;
  s->aux = copy_bytes(iv, &s->aux_len);
  s->info = copy_bytes(aad, &s->info_len);
  s->data = copy_bytes(data, &s->data_len);
  s->key = wrapping;
  ts_cryptokey_dup(wrapping);
  if (subject) {
    s->peer = subject;
    ts_cryptokey_dup(subject);
  }
  if (s->format < FMT_RAW || s->format > FMT_PKCS8) {
    fail(s, "unsupported key format");
  }
  if (wrapping->alg != s->alg) fail(s, "the key is for a different algorithm");
  return s;
}

// A wrap answers bytes, so its completion is the one every byte-producing
// operation has; what it holds beyond that is the second key.
static void wrap_done(TsWork *w) {
  SubtleWork *s = (SubtleWork *)w;
  if (s->peer) ts_cryptokey_drop(s->peer);
  s->peer = NULL;
  bytes_done(w);
}

static void unwrap_done(TsWork *w) {
  SubtleWork *s = (SubtleWork *)w;
  if (s->peer) ts_cryptokey_drop(s->peer);
  s->peer = NULL;
  key_done(w);
}

TsPromise *ts_subtle_wrap_aes(double format, TsString *wrap_alg, TsCryptoKey *wrapping,
                              TsCryptoKey *subject, TsArray *iv, TsArray *aad, double n0) {
  SubtleWork *s = wrap_work(OP_ENCRYPT, format, wrap_alg, wrapping, subject, NULL, iv, aad, n0);
  return start(s, &ts_elem_buffer, run_wrap_aes_w, wrap_done);
}

TsPromise *ts_subtle_wrap_oaep(double format, TsString *wrap_alg, TsCryptoKey *wrapping,
                               TsCryptoKey *subject, TsArray *label) {
  SubtleWork *s = wrap_work(OP_ENCRYPT, format, wrap_alg, wrapping, subject, NULL, label, NULL, 0);
  return start(s, &ts_elem_buffer, run_wrap_oaep_w, wrap_done);
}

TsPromise *ts_subtle_wrap_kw(double format, TsString *wrap_alg, TsCryptoKey *wrapping,
                             TsCryptoKey *subject) {
  SubtleWork *s = wrap_work(OP_ENCRYPT, format, wrap_alg, wrapping, subject, NULL, NULL, NULL, 0);
  return start(s, &ts_elem_buffer, run_wrap_kw_w, wrap_done);
}

// What the unwrapped key turns out to be, which the call named and the
// lowering read: the algorithm, its digest and its curve, plus the two things
// every imported key carries.
static void unwrap_into(SubtleWork *s, TsString *to_alg, TsString *to_hash,
                        TsString *curve, int32_t extractable, TsString *usages) {
  s->to_alg = alg_of(to_alg);
  s->to_md = md_of(to_hash);
  s->curve = curve_of(curve);
  s->extractable = extractable;
  set_usages(s, usages);
  if (s->to_alg == ALG_NONE) fail(s, "Unrecognized algorithm name");
}

TsPromise *ts_subtle_unwrap_aes(double format, TsArray *data, TsString *wrap_alg,
                                TsCryptoKey *unwrapping, TsArray *iv, TsArray *aad,
                                double n0, TsString *to_alg, TsString *to_hash,
                                TsString *curve, int32_t extractable, TsString *usages,
                                int32_t pkey) {
  SubtleWork *s = wrap_work(OP_DECRYPT, format, wrap_alg, unwrapping, NULL, data, iv, aad, n0);
  unwrap_into(s, to_alg, to_hash, curve, extractable, usages);
  return start(s, &ts_elem_cryptokey,
               pkey ? run_unwrap_aes_pkey_w : run_unwrap_aes_secret_w, unwrap_done);
}

TsPromise *ts_subtle_unwrap_oaep(double format, TsArray *data, TsString *wrap_alg,
                                 TsCryptoKey *unwrapping, TsArray *label,
                                 TsString *to_alg, TsString *to_hash, TsString *curve,
                                 int32_t extractable, TsString *usages, int32_t pkey) {
  SubtleWork *s = wrap_work(OP_DECRYPT, format, wrap_alg, unwrapping, NULL, data, label, NULL, 0);
  unwrap_into(s, to_alg, to_hash, curve, extractable, usages);
  return start(s, &ts_elem_cryptokey,
               pkey ? run_unwrap_oaep_pkey_w : run_unwrap_oaep_secret_w, unwrap_done);
}

TsPromise *ts_subtle_unwrap_kw(double format, TsArray *data, TsString *wrap_alg,
                               TsCryptoKey *unwrapping, TsString *to_alg, TsString *to_hash,
                               TsString *curve, int32_t extractable, TsString *usages,
                               int32_t pkey) {
  SubtleWork *s = wrap_work(OP_DECRYPT, format, wrap_alg, unwrapping, NULL, data, NULL, NULL, 0);
  unwrap_into(s, to_alg, to_hash, curve, extractable, usages);
  return start(s, &ts_elem_cryptokey,
               pkey ? run_unwrap_kw_pkey_w : run_unwrap_kw_secret_w, unwrap_done);
}

static SubtleWork *import_work(double format, TsArray *data, TsString *alg,
                               TsString *hash, TsString *curve,
                               int32_t extractable, TsString *usages) {
  SubtleWork *s = work_new(OP_IMPORT);
  s->format = (int)format;
  s->alg = alg_of(alg);
  s->md = md_of(hash);
  s->curve = curve_of(curve);
  s->extractable = extractable;
  s->data = copy_bytes(data, &s->data_len);
  set_usages(s, usages);
  if (s->format < FMT_RAW || s->format > FMT_RAW_SEED) {
    fail(s, "unsupported key format");
  }
  if (s->alg == ALG_NONE) fail(s, "Unrecognized algorithm name");
  return s;
}

TsPromise *ts_subtle_import_secret(TsArray *data, TsString *alg, TsString *hash,
                                   int32_t extractable, TsString *usages) {
  SubtleWork *s = import_work(0, data, alg, hash, NULL, extractable, usages);
  return start(s, &ts_elem_cryptokey, run_import_secret_w, key_done);
}

TsPromise *ts_subtle_import_pkey(double format, TsArray *data, TsString *alg,
                                 TsString *hash, TsString *curve,
                                 int32_t extractable, TsString *usages) {
  SubtleWork *s = import_work(format, data, alg, hash, curve, extractable, usages);
  return start(s, &ts_elem_cryptokey, run_import_pkey_w, key_done);
}

TsPromise *ts_subtle_export(double format, TsCryptoKey *key) {
  SubtleWork *s = work_new(OP_EXPORT);
  s->format = (int)format;
  s->key = key;
  ts_cryptokey_dup(key);
  if (s->format < FMT_RAW || s->format > FMT_RAW_SEED) {
    fail(s, "unsupported key format");
  }
  int is_raw = (s->format == FMT_RAW || s->format == FMT_RAW_PUBLIC
                || s->format == FMT_RAW_SEED);
  return start_bytes(s, is_raw ? run_export_raw_w : run_export_der_w);
}

// ------------------------------------------------- node's own key objects
//
// `crypto.generateKeyPairSync` and what it hands out. The same `TsCryptoKey`
// `crypto.subtle` uses, because a key is an `EVP_PKEY` or a run of bytes
// whichever API produced it; what differs is the surface over it and the names
// the two APIs give an algorithm. `Hash` and `Hmac` share a struct for the
// same reason.
//
// One entry per family, so a program generating an Ed25519 pair does not link
// RSA and EC: the type is written out at the call and the builder picks the
// entry from it, which is what every other algorithm choice here does.

// The two halves the table declares, in the alphabetical order a layout is in.
// `crates/ferrits/src/api/record.rs` carries why that is not the order they enumerate in.
typedef struct {
  TsCryptoKey *privateKey;
  TsCryptoKey *publicKey;
} TsRecKeyObjectPair;

// A generated pair as the record, taking both `EVP_PKEY`s.
//
// `extractable` is set because node's `KeyObject` has no such concept: every
// key it hands out can be exported, and the flag is `CryptoKey`'s half of the
// struct.
static TsRecKeyObjectPair *pair_rec(EVP_PKEY *pub, EVP_PKEY *priv, int alg, int curve) {
  TsCryptoKey *a = key_alloc(KEY_PUBLIC, alg);
  TsCryptoKey *b = key_alloc(KEY_PRIVATE, alg);
  a->pkey = pub;
  a->curve = curve;
  a->extractable = 1;
  b->pkey = priv;
  b->curve = curve;
  b->extractable = 1;
  TsRecKeyObjectPair *r = ts_alloc((int64_t)sizeof *r);
  r->publicKey = a;
  r->privateKey = b;
  return r;
}

TsRecKeyObjectPair *ts_keyobject_gen_rsa(double bits, double exponent,
                                         const TsElemOps *ops) {
  (void)ops;
  if (!(bits >= 512) || bits > 16384) {
    tsi_throw_named("RangeError", "The value of \"modulusLength\" is out of range");
  }
  EVP_PKEY *pub = NULL, *priv = NULL;
  if (!gen_rsa(bits, exponent, &pub, &priv)) tsi_throw_named("Error", "key generation failed");
  return pair_rec(pub, priv, ALG_RSA_PKCS1, NID_undef);
}

TsRecKeyObjectPair *ts_keyobject_gen_ec(TsString *curve, const TsElemOps *ops) {
  (void)ops;
  int nid = curve_of(curve);
  if (nid == NID_undef) tsi_throw_named("Error", "Unrecognized namedCurve");
  EVP_PKEY *pub = NULL, *priv = NULL;
  if (!gen_ec(nid, &pub, &priv)) tsi_throw_named("Error", "key generation failed");
  return pair_rec(pub, priv, ALG_ECDSA, nid);
}

TsRecKeyObjectPair *ts_keyobject_gen_ed25519(const TsElemOps *ops) {
  (void)ops;
  EVP_PKEY *pub = NULL, *priv = NULL;
  if (!gen_25519(1, &pub, &priv)) tsi_throw_named("Error", "key generation failed");
  return pair_rec(pub, priv, ALG_ED25519, NID_undef);
}

TsRecKeyObjectPair *ts_keyobject_gen_x25519(const TsElemOps *ops) {
  (void)ops;
  EVP_PKEY *pub = NULL, *priv = NULL;
  if (!gen_25519(0, &pub, &priv)) tsi_throw_named("Error", "key generation failed");
  return pair_rec(pub, priv, ALG_X25519, NID_undef);
}

TsRecKeyObjectPair *ts_keyobject_gen_mlkem(int32_t level, const TsElemOps *ops) {
  (void)ops;
  if (level != 768 && level != 1024) {
    tsi_throw_named("Error", "Unsupported ML-KEM parameter set");
  }
  EVP_PKEY *pub = NULL, *priv = NULL;
  if (!gen_mlkem(level, &pub, &priv)) tsi_throw_named("Error", "key generation failed");
  return pair_rec(pub, priv, level == 1024 ? ALG_ML_KEM_1024 : ALG_ML_KEM_768, NID_undef);
}

// `createSecretKey`, which is the bytes and nothing else: no algorithm is
// named, because what a secret key is for is decided where it is used.
TsCryptoKey *ts_keyobject_secret(TsArray *bytes) {
  TsCryptoKey *k = key_alloc(KEY_SECRET, ALG_NONE);
  k->extractable = 1;
  k->raw_len = (size_t)bytes->len;
  k->raw = malloc(k->raw_len ? k->raw_len : 1);
  if (!k->raw) trap("out of memory making a key");
  memcpy(k->raw, bytes->data, k->raw_len);
  return k;
}

// node's name for the family, which is not WebCrypto's: `ts_cryptokey_algorithm`
// answers `RSA-OAEP` where this answers `rsa`. Read from the `EVP_PKEY` rather
// than from the algorithm the key was made under, because the two APIs disagree
// about the name and the key itself does not.
TsString *ts_keyobject_asym_type(TsCryptoKey *k) {
  if (!k->pkey) return ts_str_new_lit("");
  switch (EVP_PKEY_id(k->pkey)) {
    case EVP_PKEY_RSA: return ts_str_new_lit("rsa");
    case EVP_PKEY_EC: return ts_str_new_lit("ec");
    case EVP_PKEY_ED25519: return ts_str_new_lit("ed25519");
    case EVP_PKEY_X25519: return ts_str_new_lit("x25519");
    case EVP_PKEY_ML_KEM_768: return ts_str_new_lit("ml-kem-768");
    case EVP_PKEY_ML_KEM_1024: return ts_str_new_lit("ml-kem-1024");
    default: return ts_str_new_lit("");
  }
}

// Zero for an asymmetric key, which is what node reports as `undefined`. The
// surface says `number`, so a program asking a public key its symmetric size
// gets the answer that it has none rather than a type it has to narrow.
double ts_keyobject_size(TsCryptoKey *k) {
  return k->pkey ? 0 : (double)k->raw_len;
}

int32_t ts_keyobject_equals(TsCryptoKey *a, TsCryptoKey *b) {
  if (a == b) return 1;
  if (a->type != b->type) return 0;
  if (a->pkey && b->pkey) return EVP_PKEY_cmp(a->pkey, b->pkey) == 1;
  if (a->pkey || b->pkey) return 0;
  if (a->raw_len != b->raw_len) return 0;
  return CRYPTO_memcmp(a->raw, b->raw, a->raw_len) == 0;
}

// The DER of a key, in the encoding its own half implies: SPKI for a public
// key and PKCS#8 for a private one, which are the two node names `spki` and
// `pkcs8`. The lowering holds the written `type` to that, so a mismatch is a
// compile error naming it rather than an encoding nobody asked for.
static uint8_t *key_der(TsCryptoKey *k, size_t *len) {
  if (!k->pkey) tsi_throw_named("Error", "a secret key has no DER encoding");
  CBB cbb;
  uint8_t *der = NULL;
  size_t n = 0;
  int ok = CBB_init(&cbb, 512)
           && (k->type == KEY_PUBLIC ? EVP_marshal_public_key(&cbb, k->pkey)
                                     : EVP_marshal_private_key(&cbb, k->pkey))
           && CBB_finish(&cbb, &der, &n);
  if (!ok) {
    CBB_cleanup(&cbb);
    tsi_throw_named("Error", "export failed");
  }
  *len = n;
  return der;
}

// A `Buffer` is the byte array `ts_crypto_pbkdf2` answers and not the
// `TsBuffer` an `ArrayBuffer` is: `crypto.subtle` exports the second and
// `node:crypto` the first, which is the two APIs disagreeing rather than one
// of them being wrong.
TsArray *ts_keyobject_export_der(TsCryptoKey *k) {
  size_t n = 0;
  uint8_t *der = key_der(k, &n);
  TsArray *out = ts_array_new(1, (int64_t)n, NULL);
  memcpy(out->data, der, n);
  OPENSSL_free(der);
  return out;
}

// PEM is the same DER, base64 in lines of 64, between the two labels the
// encoding implies. Written here rather than through BoringSSL's PEM layer,
// which brings its BIO machinery with it for what is a base64 and two strings.
TsString *ts_keyobject_export_pem(TsCryptoKey *k) {
  size_t n = 0;
  uint8_t *der = key_der(k, &n);
  const char *label = k->type == KEY_PUBLIC ? "PUBLIC KEY" : "PRIVATE KEY";
  size_t b64_cap = ((n + 2) / 3) * 4 + 1;
  uint8_t *b64 = malloc(b64_cap);
  if (!b64) trap("out of memory exporting a key");
  size_t b64_len = EVP_EncodeBlock(b64, der, n);
  OPENSSL_free(der);
  size_t label_len = strlen(label);
  // The base64 and one newline per line of it, the two labels twice over, and
  // room to spare for the dashes and the terminator. Counted loosely on
  // purpose: `snprintf` truncates rather than overruns, and a PEM three bytes
  // short of its own end line is a wrong answer that reads like a right one.
  size_t lines = (b64_len + 63) / 64;
  size_t cap = b64_len + lines + 2 * label_len + 64;
  char *out = malloc(cap);
  if (!out) trap("out of memory exporting a key");
  size_t at = 0;
  at += (size_t)snprintf(out + at, cap - at, "-----BEGIN %s-----\n", label);
  for (size_t i = 0; i < b64_len; i += 64) {
    size_t take = b64_len - i < 64 ? b64_len - i : 64;
    memcpy(out + at, b64 + i, take);
    at += take;
    out[at++] = '\n';
  }
  at += (size_t)snprintf(out + at, cap - at, "-----END %s-----\n", label);
  free(b64);
  // `tsi_str_own` and not `tsi_str_alloc`: the buffer came from `malloc`, and
  // the release for a string over one is what frees it that way. Handing a
  // `malloc` block to `tsi_str_alloc` had `--rc-check` reading an allocation
  // header that was never written.
  //
  // PEM is base64, dashes and newlines, so its UTF-16 length is its byte
  // length and the scan `tsi_str_alloc` would do has a known answer.
  return tsi_str_own(out, (int64_t)at, (int64_t)at);
}

// `createPrivateKey` and `createPublicKey` over PEM, which is read back here
// for the reason it is written here: the DER between two labels, in base64.
//
// What no decoder reads is node's error, which is OpenSSL 3's wording rather
// than BoringSSL's, so a program matching on it matches what node throws.
[[noreturn]] static void key_unsupported(void) {
  tsi_throw_coded("Error", "ERR_OSSL_UNSUPPORTED",
                  "error:1E08010C:DECODER routines::unsupported");
}

static const char *find_text(const char *s, size_t n, const char *what) {
  size_t m = strlen(what);
  for (size_t i = 0; m <= n && i <= n - m; i++)
    if (memcmp(s + i, what, m) == 0) return s + i;
  return NULL;
}

// The DER of the first PEM block in `text`, and the label it carried.
static uint8_t *pem_block(const char *text, size_t n, char label[64],
                          size_t *der_len) {
  const char *p = find_text(text, n, "-----BEGIN ");
  if (!p) return NULL;
  p += 11;
  const char *tail = find_text(p, (size_t)(text + n - p), "-----");
  if (!tail || tail - p >= 64) return NULL;
  memcpy(label, p, (size_t)(tail - p));
  label[tail - p] = '\0';
  const char *body = tail + 5;
  char close[96];
  snprintf(close, sizeof close, "-----END %s-----", label);
  const char *stop = find_text(body, (size_t)(text + n - body), close);
  if (!stop) return NULL;
  size_t m = 0, out_cap = 0;
  uint8_t *b64 = malloc((size_t)(stop - body) + 1);
  if (!b64) trap("out of memory reading a key");
  for (const char *q = body; q < stop; q++)
    if (*q != '\n' && *q != '\r' && *q != ' ' && *q != '\t') b64[m++] = (uint8_t)*q;
  uint8_t *der = NULL;
  if (EVP_DecodedLength(&out_cap, m)) {
    der = malloc(out_cap ? out_cap : 1);
    if (!der) trap("out of memory reading a key");
    if (!EVP_DecodeBase64(der, der_len, out_cap, b64, m)) {
      free(der);
      der = NULL;
    }
  }
  free(b64);
  return der;
}

static EVP_PKEY *wrap_rsa(RSA *r) {
  if (!r) return NULL;
  EVP_PKEY *k = EVP_PKEY_new();
  if (!k || !EVP_PKEY_assign_RSA(k, r)) {
    RSA_free(r);
    EVP_PKEY_free(k);
    return NULL;
  }
  return k;
}

// PKCS#8, and the two encodings a family writes on its own: PKCS#1 for RSA
// and SEC 1 for an EC key.
static EVP_PKEY *parse_private(const char *label, const uint8_t *der,
                               size_t n) {
  CBS cbs;
  CBS_init(&cbs, der, n);
  EVP_PKEY *k = NULL;
  if (strcmp(label, "PRIVATE KEY") == 0) {
    k = EVP_parse_private_key(&cbs);
  } else if (strcmp(label, "RSA PRIVATE KEY") == 0) {
    k = wrap_rsa(RSA_parse_private_key(&cbs));
  } else if (strcmp(label, "EC PRIVATE KEY") == 0) {
    EC_KEY *e = EC_KEY_parse_private_key(&cbs, NULL);
    k = e ? EVP_PKEY_new() : NULL;
    if (k && !EVP_PKEY_assign_EC_KEY(k, e)) {
      EVP_PKEY_free(k);
      k = NULL;
    }
    if (!k) EC_KEY_free(e);
  }
  if (k && CBS_len(&cbs) != 0) {
    EVP_PKEY_free(k);
    k = NULL;
  }
  return k;
}

// SPKI, PKCS#1's public form, a certificate's key, and a private key, which
// node reads as its public half.
static EVP_PKEY *parse_public(const char *label, const uint8_t *der,
                              size_t n) {
  CBS cbs;
  CBS_init(&cbs, der, n);
  if (strcmp(label, "PUBLIC KEY") == 0) {
    EVP_PKEY *k = EVP_parse_public_key(&cbs);
    if (k && CBS_len(&cbs) != 0) {
      EVP_PKEY_free(k);
      return NULL;
    }
    return k;
  }
  if (strcmp(label, "RSA PUBLIC KEY") == 0) return wrap_rsa(RSA_parse_public_key(&cbs));
  if (strcmp(label, "CERTIFICATE") == 0) {
    const uint8_t *p = der;
    X509 *x = d2i_X509(NULL, &p, (long)n);
    EVP_PKEY *k = x ? X509_get_pubkey(x) : NULL;
    X509_free(x);
    return k;
  }
  return parse_private(label, der, n);
}

static TsCryptoKey *key_from_pem(const char *text, size_t n, int type) {
  char label[64];
  size_t der_len = 0;
  uint8_t *der = pem_block(text, n, label, &der_len);
  if (!der) key_unsupported();
  EVP_PKEY *pkey = type == KEY_PRIVATE ? parse_private(label, der, der_len)
                                       : parse_public(label, der, der_len);
  free(der);
  if (!pkey) key_unsupported();
  int alg = ALG_NONE, curve = NID_undef;
  switch (EVP_PKEY_id(pkey)) {
    case EVP_PKEY_RSA: alg = ALG_RSA_PKCS1; break;
    case EVP_PKEY_EC:
      alg = ALG_ECDSA;
      curve = EC_GROUP_get_curve_name(EC_KEY_get0_group(EVP_PKEY_get0_EC_KEY(pkey)));
      break;
    case EVP_PKEY_ED25519: alg = ALG_ED25519; break;
    case EVP_PKEY_X25519: alg = ALG_X25519; break;
    case EVP_PKEY_ML_KEM_768: alg = ALG_ML_KEM_768; break;
    case EVP_PKEY_ML_KEM_1024: alg = ALG_ML_KEM_1024; break;
    default:
      EVP_PKEY_free(pkey);
      key_unsupported();
  }
  TsCryptoKey *k = key_alloc(type, alg);
  k->pkey = pkey;
  k->curve = curve;
  k->extractable = 1;
  return k;
}

TsCryptoKey *ts_keyobject_private(TsArray *pem) {
  return key_from_pem((const char *)pem->data, (size_t)pem->len, KEY_PRIVATE);
}

TsCryptoKey *ts_keyobject_private_str(TsString *pem) {
  return key_from_pem(ts_str_flatten(pem), (size_t)pem->len, KEY_PRIVATE);
}

TsCryptoKey *ts_keyobject_public(TsArray *pem) {
  return key_from_pem((const char *)pem->data, (size_t)pem->len, KEY_PUBLIC);
}

TsCryptoKey *ts_keyobject_public_str(TsString *pem) {
  return key_from_pem(ts_str_flatten(pem), (size_t)pem->len, KEY_PUBLIC);
}

TsCryptoKey *ts_keyobject_from_cryptokey(TsCryptoKey *k) {
  if (!k) tsi_throw_named("TypeError", "Expected a CryptoKey or KeyObject");
  ts_cryptokey_dup(k);
  return k;
}

static const EVP_MD *node_md_of(TsString *s) {
  if (!s || s->len == 0) return NULL;
  const char *n = ts_str_flatten(s);
  int64_t len = s->len;
#define NM(lit, md) \
  if (len == (int64_t)(sizeof(lit) - 1) && ascii_same(n, lit, len)) return md
  NM("sha256", EVP_sha256());
  NM("sha-256", EVP_sha256());
  NM("rsa-sha256", EVP_sha256());
  NM("sha384", EVP_sha384());
  NM("sha-384", EVP_sha384());
  NM("rsa-sha384", EVP_sha384());
  NM("sha512", EVP_sha512());
  NM("sha-512", EVP_sha512());
  NM("rsa-sha512", EVP_sha512());
  NM("sha1", EVP_sha1());
  NM("sha-1", EVP_sha1());
  NM("rsa-sha1", EVP_sha1());
  NM("sha224", EVP_sha224());
  NM("sha-224", EVP_sha224());
  NM("rsa-sha224", EVP_sha224());
  NM("md5", EVP_md5());
  NM("rsa-md5", EVP_md5());
#undef NM
  tsi_throw_named("Error", "Unknown message digest");
}

TsArray *ts_crypto_sign_key(TsString *alg, TsArray *data, TsCryptoKey *key) {
  if (!key || !key->pkey) tsi_throw_named("TypeError", "Invalid private key");
  const EVP_MD *md = (alg && alg->len > 0) ? node_md_of(alg) : NULL;
  EVP_MD_CTX *ctx = EVP_MD_CTX_new();
  if (!ctx) trap("out of memory in crypto.sign");
  const uint8_t *buf = (data && data->data) ? (const uint8_t *)data->data : (const uint8_t *)"";
  size_t len = data ? (size_t)data->len : 0;
  size_t sig_len = 0;
  int is_ed = (EVP_PKEY_id(key->pkey) == EVP_PKEY_ED25519);
  int ok;
  if (is_ed) {
    ok = EVP_DigestSignInit(ctx, NULL, NULL, NULL, key->pkey)
         && EVP_DigestSign(ctx, NULL, &sig_len, buf, len);
  } else {
    ok = EVP_DigestSignInit(ctx, NULL, md ? md : EVP_sha256(), NULL, key->pkey)
         && EVP_DigestSignUpdate(ctx, buf, len)
         && EVP_DigestSignFinal(ctx, NULL, &sig_len);
  }
  if (!ok) {
    EVP_MD_CTX_free(ctx);
    ERR_clear_error();
    tsi_throw_named("Error", "Signing failed");
  }
  TsArray *out = ts_array_new(1, (int64_t)sig_len, NULL);
  if (is_ed) {
    ok = EVP_DigestSign(ctx, (uint8_t *)out->data, &sig_len, buf, len);
  } else {
    ok = EVP_DigestSignFinal(ctx, (uint8_t *)out->data, &sig_len);
  }
  EVP_MD_CTX_free(ctx);
  if (!ok) {
    ts_array_drop(out);
    ERR_clear_error();
    tsi_throw_named("Error", "Signing failed");
  }
  out->len = (int64_t)sig_len;
  return out;
}

int32_t ts_crypto_verify_key(TsString *alg, TsArray *data, TsCryptoKey *key, TsArray *sig) {
  if (!key || !key->pkey) tsi_throw_named("TypeError", "Invalid public key");
  const EVP_MD *md = (alg && alg->len > 0) ? node_md_of(alg) : NULL;
  EVP_MD_CTX *ctx = EVP_MD_CTX_new();
  if (!ctx) trap("out of memory in crypto.verify");
  const uint8_t *buf = (data && data->data) ? (const uint8_t *)data->data : (const uint8_t *)"";
  size_t len = data ? (size_t)data->len : 0;
  const uint8_t *sbuf = (sig && sig->data) ? (const uint8_t *)sig->data : (const uint8_t *)"";
  size_t slen = sig ? (size_t)sig->len : 0;
  int is_ed = (EVP_PKEY_id(key->pkey) == EVP_PKEY_ED25519);
  int ok;
  if (is_ed) {
    ok = EVP_DigestVerifyInit(ctx, NULL, NULL, NULL, key->pkey)
         && EVP_DigestVerify(ctx, sbuf, slen, buf, len) == 1;
  } else {
    ok = EVP_DigestVerifyInit(ctx, NULL, md ? md : EVP_sha256(), NULL, key->pkey)
         && EVP_DigestVerifyUpdate(ctx, buf, len)
         && EVP_DigestVerifyFinal(ctx, sbuf, slen) == 1;
  }
  EVP_MD_CTX_free(ctx);
  ERR_clear_error();
  return ok ? 1 : 0;
}

TsArray *ts_crypto_diffie_hellman(TsCryptoKey *priv, TsCryptoKey *pub) {
  if (!priv || !priv->pkey || !pub || !pub->pkey) {
    tsi_throw_named("TypeError", "Invalid key pair for diffieHellman");
  }
  EVP_PKEY_CTX *ctx = EVP_PKEY_CTX_new(priv->pkey, NULL);
  size_t secret_len = 0;
  int ok = ctx && EVP_PKEY_derive_init(ctx)
           && EVP_PKEY_derive_set_peer(ctx, pub->pkey)
           && EVP_PKEY_derive(ctx, NULL, &secret_len);
  if (!ok) {
    if (ctx) EVP_PKEY_CTX_free(ctx);
    ERR_clear_error();
    tsi_throw_named("Error", "Diffie-Hellman key derivation failed");
  }
  TsArray *out = ts_array_new(1, (int64_t)secret_len, NULL);
  ok = EVP_PKEY_derive(ctx, (uint8_t *)out->data, &secret_len);
  EVP_PKEY_CTX_free(ctx);
  if (!ok) {
    ts_array_drop(out);
    ERR_clear_error();
    tsi_throw_named("Error", "Diffie-Hellman key derivation failed");
  }
  out->len = (int64_t)secret_len;
  return out;
}

static int ecdh_nid_of(TsString *s) {
  if (!s) return NID_undef;
  const char *n = ts_str_flatten(s);
  int64_t len = s->len;
#define EC(lit, nid) \
  if (len == (int64_t)(sizeof(lit) - 1) && ascii_same(n, lit, len)) return nid
  EC("prime256v1", NID_X9_62_prime256v1);
  EC("secp256r1", NID_X9_62_prime256v1);
  EC("P-256", NID_X9_62_prime256v1);
  EC("secp384r1", NID_secp384r1);
  EC("P-384", NID_secp384r1);
  EC("secp521r1", NID_secp521r1);
  EC("P-521", NID_secp521r1);
#undef EC
  tsi_throw_named("Error", "Invalid EC curve name");
}

static point_conversion_form_t ecdh_form_of(int32_t form) {
  if (form == 1) return POINT_CONVERSION_COMPRESSED;
  if (form == 2) return POINT_CONVERSION_HYBRID;
  return POINT_CONVERSION_UNCOMPRESSED;
}

TsArray *ts_ecdh_gen_priv(TsString *curve) {
  int nid = ecdh_nid_of(curve);
  EC_KEY *ek = EC_KEY_new_by_curve_name(nid);
  if (!ek || !EC_KEY_generate_key(ek)) {
    if (ek) EC_KEY_free(ek);
    ERR_clear_error();
    tsi_throw_named("Error", "ECDH key generation failed");
  }
  const BIGNUM *priv = EC_KEY_get0_private_key(ek);
  size_t n = (size_t)BN_num_bytes(priv);
  TsArray *out = ts_array_new(1, (int64_t)n, NULL);
  BN_bn2bin(priv, (uint8_t *)out->data);
  EC_KEY_free(ek);
  return out;
}

TsArray *ts_ecdh_pub_from_priv(TsString *curve, TsArray *priv_arr, int32_t form) {
  int nid = ecdh_nid_of(curve);
  EC_GROUP *grp = EC_GROUP_new_by_curve_name(nid);
  BIGNUM *priv = BN_bin2bn((const uint8_t *)priv_arr->data, (size_t)priv_arr->len, NULL);
  EC_POINT *pub = grp ? EC_POINT_new(grp) : NULL;
  if (!grp || !priv || !pub || !EC_POINT_mul(grp, pub, priv, NULL, NULL, NULL)) {
    if (pub) EC_POINT_free(pub);
    if (priv) BN_free(priv);
    if (grp) EC_GROUP_free(grp);
    ERR_clear_error();
    tsi_throw_named("Error", "Failed to derive ECDH public key");
  }
  point_conversion_form_t pform = ecdh_form_of(form);
  size_t n = EC_POINT_point2oct(grp, pub, pform, NULL, 0, NULL);
  TsArray *out = ts_array_new(1, (int64_t)n, NULL);
  EC_POINT_point2oct(grp, pub, pform, (uint8_t *)out->data, n, NULL);
  EC_POINT_free(pub);
  BN_free(priv);
  EC_GROUP_free(grp);
  return out;
}

TsArray *ts_ecdh_compute(TsString *curve, TsArray *priv_arr, TsArray *other_pub) {
  int nid = ecdh_nid_of(curve);
  EC_KEY *ek = EC_KEY_new_by_curve_name(nid);
  const EC_GROUP *grp = ek ? EC_KEY_get0_group(ek) : NULL;
  BIGNUM *priv = BN_bin2bn((const uint8_t *)priv_arr->data, (size_t)priv_arr->len, NULL);
  EC_POINT *peer = grp ? EC_POINT_new(grp) : NULL;
  if (!ek || !grp || !priv || !peer
      || !EC_KEY_set_private_key(ek, priv)
      || !EC_POINT_oct2point(grp, peer, (const uint8_t *)other_pub->data, (size_t)other_pub->len, NULL)) {
    if (peer) EC_POINT_free(peer);
    if (priv) BN_free(priv);
    if (ek) EC_KEY_free(ek);
    ERR_clear_error();
    tsi_throw_named("Error", "ECDH computeSecret failed");
  }
  size_t field_len = (EC_GROUP_get_degree(grp) + 7) / 8;
  TsArray *out = ts_array_new(1, (int64_t)field_len, NULL);
  int got = ECDH_compute_key(out->data, field_len, peer, ek, NULL);
  EC_POINT_free(peer);
  BN_free(priv);
  EC_KEY_free(ek);
  if (got <= 0) {
    ts_array_drop(out);
    ERR_clear_error();
    tsi_throw_named("Error", "ECDH computeSecret failed");
  }
  out->len = (int64_t)got;
  return out;
}

TsArray *ts_ecdh_convert(TsArray *key_arr, TsString *curve, int32_t form) {
  int nid = ecdh_nid_of(curve);
  EC_GROUP *grp = EC_GROUP_new_by_curve_name(nid);
  EC_POINT *pt = grp ? EC_POINT_new(grp) : NULL;
  if (!grp || !pt || !EC_POINT_oct2point(grp, pt, (const uint8_t *)key_arr->data, (size_t)key_arr->len, NULL)) {
    if (pt) EC_POINT_free(pt);
    if (grp) EC_GROUP_free(grp);
    ERR_clear_error();
    tsi_throw_named("Error", "Failed to convert ECDH key");
  }
  point_conversion_form_t pform = ecdh_form_of(form);
  size_t n = EC_POINT_point2oct(grp, pt, pform, NULL, 0, NULL);
  TsArray *out = ts_array_new(1, (int64_t)n, NULL);
  EC_POINT_point2oct(grp, pt, pform, (uint8_t *)out->data, n, NULL);
  EC_POINT_free(pt);
  EC_GROUP_free(grp);
  return out;
}

static X509 *x509_from_bytes(TsArray *arr) {
  if (!arr || !arr->data || arr->len <= 0) return NULL;
  BIO *bio = BIO_new_mem_buf(arr->data, (int)arr->len);
  X509 *x = bio ? PEM_read_bio_X509(bio, NULL, NULL, NULL) : NULL;
  if (bio) BIO_free(bio);
  if (!x) {
    ERR_clear_error();
    const uint8_t *p = (const uint8_t *)arr->data;
    x = d2i_X509(NULL, &p, (long)arr->len);
  }
  return x;
}

typedef struct {
  char *data;
  size_t len, cap;
} X509Buf;

static void x509_buf_put(X509Buf *b, const char *s, size_t n) {
  if (n == 0) return;
  if (b->len + n + 1 > b->cap) {
    size_t nc = b->cap ? b->cap * 2 : 256;
    while (nc < b->len + n + 1) nc *= 2;
    b->data = realloc(b->data, nc);
    if (!b->data) trap("out of memory in x509");
    b->cap = nc;
  }
  memcpy(b->data + b->len, s, n);
  b->len += n;
  b->data[b->len] = 0;
}

static void x509_json_escape(X509Buf *b, const char *s, size_t n) {
  x509_buf_put(b, "\"", 1);
  for (size_t i = 0; i < n; i++) {
    unsigned char c = (unsigned char)s[i];
    if (c == '"' || c == '\\') {
      x509_buf_put(b, "\\", 1);
      x509_buf_put(b, (const char *)&c, 1);
    } else if (c == '\n') {
      x509_buf_put(b, "\\n", 2);
    } else if (c == '\r') {
      x509_buf_put(b, "\\r", 2);
    } else if (c == '\t') {
      x509_buf_put(b, "\\t", 2);
    } else if (c < 0x20) {
      char u[8];
      snprintf(u, sizeof u, "\\u%04x", c);
      x509_buf_put(b, u, 6);
    } else {
      x509_buf_put(b, (const char *)&c, 1);
    }
  }
  x509_buf_put(b, "\"", 1);
}

static void x509_append_fp(X509Buf *b, X509 *x, const EVP_MD *md) {
  uint8_t dig[64];
  unsigned int n = 0;
  X509_digest(x, md, dig, &n);
  char hex[200];
  size_t pos = 0;
  static const char *H = "0123456789ABCDEF";
  for (unsigned int i = 0; i < n && pos + 3 < sizeof hex; i++) {
    if (i > 0) hex[pos++] = ':';
    hex[pos++] = H[(dig[i] >> 4) & 0xf];
    hex[pos++] = H[dig[i] & 0xf];
  }
  x509_json_escape(b, hex, pos);
}

static void x509_append_name(X509Buf *b, X509_NAME *name) {
  if (!name) {
    x509_buf_put(b, "\"\"", 2);
    return;
  }
  BIO *bio = BIO_new(BIO_s_mem());
  X509_NAME_print_ex(bio, name, 0, XN_FLAG_SEP_MULTILINE);
  char *ptr = NULL;
  long len = BIO_get_mem_data(bio, &ptr);
  x509_json_escape(b, ptr ? ptr : "", len > 0 ? (size_t)len : 0);
  BIO_free(bio);
}

static void x509_append_time(X509Buf *b, const ASN1_TIME *t) {
  if (!t) {
    x509_buf_put(b, "\"\"", 2);
    return;
  }
  BIO *bio = BIO_new(BIO_s_mem());
  ASN1_TIME_print(bio, t);
  char *ptr = NULL;
  long len = BIO_get_mem_data(bio, &ptr);
  x509_json_escape(b, ptr ? ptr : "", len > 0 ? (size_t)len : 0);
  BIO_free(bio);
}

TsString *ts_x509_info(TsArray *cert_bytes) {
  X509 *x = x509_from_bytes(cert_bytes);
  if (!x) {
    ERR_clear_error();
    tsi_throw_named("Error", "Invalid X.509 certificate");
  }
  X509Buf b = {0};
  x509_buf_put(&b, "{\"subject\":", 11);
  x509_append_name(&b, X509_get_subject_name(x));
  x509_buf_put(&b, ",\"issuer\":", 10);
  x509_append_name(&b, X509_get_issuer_name(x));
  x509_buf_put(&b, ",\"validFrom\":", 13);
  x509_append_time(&b, X509_get0_notBefore(x));
  x509_buf_put(&b, ",\"validTo\":", 11);
  x509_append_time(&b, X509_get0_notAfter(x));
  x509_buf_put(&b, ",\"fingerprint\":", 15);
  x509_append_fp(&b, x, EVP_sha1());
  x509_buf_put(&b, ",\"fingerprint256\":", 18);
  x509_append_fp(&b, x, EVP_sha256());
  x509_buf_put(&b, ",\"fingerprint512\":", 18);
  x509_append_fp(&b, x, EVP_sha512());

  x509_buf_put(&b, ",\"serialNumber\":", 16);
  const ASN1_INTEGER *ser = X509_get0_serialNumber(x);
  BIGNUM *ser_bn = ser ? ASN1_INTEGER_to_BN(ser, NULL) : NULL;
  char *ser_hex = ser_bn ? BN_bn2hex(ser_bn) : NULL;
  if (ser_hex) {
    x509_json_escape(&b, ser_hex, strlen(ser_hex));
    OPENSSL_free(ser_hex);
  } else {
    x509_buf_put(&b, "\"\"", 2);
  }
  if (ser_bn) BN_free(ser_bn);

  x509_buf_put(&b, ",\"ca\":", 6);
  int is_ca = X509_check_ca(x) > 0;
  x509_buf_put(&b, is_ca ? "true" : "false", is_ca ? 4 : 5);

  x509_buf_put(&b, ",\"signatureAlgorithmOid\":", 25);
  const X509_ALGOR *sig_alg = X509_get0_tbs_sigalg(x);
  char oid_buf[128] = {0};
  if (sig_alg && sig_alg->algorithm) {
    OBJ_obj2txt(oid_buf, sizeof oid_buf, sig_alg->algorithm, 1);
  }
  x509_json_escape(&b, oid_buf, strlen(oid_buf));

  x509_buf_put(&b, ",\"signatureAlgorithm\":", 22);
  const char *alg_name = NULL;
  if (sig_alg && sig_alg->algorithm) {
    int nid = OBJ_obj2nid(sig_alg->algorithm);
    if (nid != NID_undef) alg_name = OBJ_nid2ln(nid);
  }
  if (alg_name) x509_json_escape(&b, alg_name, strlen(alg_name));
  else x509_buf_put(&b, "null", 4);

  x509_buf_put(&b, ",\"subjectAltName\":", 18);
  GENERAL_NAMES *sans = X509_get_ext_d2i(x, NID_subject_alt_name, NULL, NULL);
  if (sans && sk_GENERAL_NAME_num(sans) > 0) {
    X509Buf sb = {0};
    for (size_t i = 0; i < sk_GENERAL_NAME_num(sans); i++) {
      GENERAL_NAME *gn = sk_GENERAL_NAME_value(sans, i);
      if (sb.len > 0) x509_buf_put(&sb, ", ", 2);
      if (gn->type == GEN_DNS) {
        x509_buf_put(&sb, "DNS:", 4);
        x509_buf_put(&sb, (const char *)ASN1_STRING_get0_data(gn->d.dNSName),
                    (size_t)ASN1_STRING_length(gn->d.dNSName));
      } else if (gn->type == GEN_EMAIL) {
        x509_buf_put(&sb, "email:", 6);
        x509_buf_put(&sb, (const char *)ASN1_STRING_get0_data(gn->d.rfc822Name),
                    (size_t)ASN1_STRING_length(gn->d.rfc822Name));
      } else if (gn->type == GEN_URI) {
        x509_buf_put(&sb, "URI:", 4);
        x509_buf_put(&sb, (const char *)ASN1_STRING_get0_data(gn->d.uniformResourceIdentifier),
                    (size_t)ASN1_STRING_length(gn->d.uniformResourceIdentifier));
      } else if (gn->type == GEN_IPADD) {
        const uint8_t *ip = ASN1_STRING_get0_data(gn->d.iPAddress);
        int iplen = ASN1_STRING_length(gn->d.iPAddress);
        char ipstr[64] = {0};
        if (iplen == 4) {
          snprintf(ipstr, sizeof ipstr, "IP Address:%u.%u.%u.%u", ip[0], ip[1], ip[2], ip[3]);
          x509_buf_put(&sb, ipstr, strlen(ipstr));
        }
      }
    }
    x509_json_escape(&b, sb.data ? sb.data : "", sb.len);
    free(sb.data);
  } else {
    x509_buf_put(&b, "null", 4);
  }
  if (sans) GENERAL_NAMES_free(sans);

  x509_buf_put(&b, ",\"rawB64\":", 10);
  uint8_t *der = NULL;
  int der_len = i2d_X509(x, &der);
  if (der_len > 0 && der) {
    size_t b64_cap = (((size_t)der_len + 2) / 3) * 4 + 1;
    uint8_t *b64 = malloc(b64_cap);
    size_t b64_len = EVP_EncodeBlock(b64, der, (size_t)der_len);
    x509_json_escape(&b, (const char *)b64, b64_len);
    free(b64);
    OPENSSL_free(der);
  } else {
    x509_buf_put(&b, "\"\"", 2);
  }

  x509_buf_put(&b, ",\"publicKeyPem\":", 16);
  EVP_PKEY *pk = X509_get_pubkey(x);
  if (pk) {
    BIO *pbio = BIO_new(BIO_s_mem());
    PEM_write_bio_PUBKEY(pbio, pk);
    char *pptr = NULL;
    long plen = BIO_get_mem_data(pbio, &pptr);
    x509_json_escape(&b, pptr ? pptr : "", plen > 0 ? (size_t)plen : 0);
    BIO_free(pbio);
    EVP_PKEY_free(pk);
  } else {
    x509_buf_put(&b, "\"\"", 2);
  }

  x509_buf_put(&b, ",\"pem\":", 7);
  BIO *cbio = BIO_new(BIO_s_mem());
  PEM_write_bio_X509(cbio, x);
  char *cptr = NULL;
  long clen = BIO_get_mem_data(cbio, &cptr);
  x509_json_escape(&b, cptr ? cptr : "", clen > 0 ? (size_t)clen : 0);
  BIO_free(cbio);

  x509_buf_put(&b, "}", 1);
  X509_free(x);
  TsString *out = ts_str_new_lit(b.data ? b.data : "{}");
  free(b.data);
  return out;
}

int32_t ts_x509_verify(TsArray *cert_bytes, TsCryptoKey *pub_key) {
  if (!pub_key || !pub_key->pkey) return 0;
  X509 *x = x509_from_bytes(cert_bytes);
  if (!x) return 0;
  int ok = X509_verify(x, pub_key->pkey) == 1;
  X509_free(x);
  ERR_clear_error();
  return ok ? 1 : 0;
}

int32_t ts_x509_check_private_key(TsArray *cert_bytes, TsCryptoKey *priv_key) {
  if (!priv_key || !priv_key->pkey) return 0;
  X509 *x = x509_from_bytes(cert_bytes);
  if (!x) return 0;
  int ok = X509_check_private_key(x, priv_key->pkey) == 1;
  X509_free(x);
  ERR_clear_error();
  return ok ? 1 : 0;
}

TsPromise *ts_subtle_get_public_key(TsCryptoKey *key, TsString *usages) {
  TsPromise *pr = tsi_promise_for(&ts_elem_cryptokey);
  if (!key || key->type != KEY_PRIVATE || !key->pkey) {
    tsi_promise_settle_error(pr, "The key must be a private key");
    return pr;
  }
  EVP_PKEY *pub = pkey_public_half(key->pkey);
  if (!pub) {
    tsi_promise_settle_error(pr, "failed to derive public key");
    return pr;
  }
  TsCryptoKey *out = ts_alloc((int64_t)sizeof(TsCryptoKey));
  memset(out, 0, sizeof *out);
  out->rc = 1;
  out->kind = TS_OBJ_CRYPTOKEY;
  out->type = KEY_PUBLIC;
  out->extractable = 1;
  out->alg = key->alg;
  out->curve = key->curve;
  out->md = key->md;
  out->pkey = pub;
  if (usages) {
    snprintf(out->usages, sizeof out->usages, "%s", tsi_cstr(usages));
  }
  tsi_promise_settle_ptr(pr, out);
  return pr;
}

// ------------------------------------------------------------ parsePKCS12

// Parse a PKCS #12 bundle via BoringSSL and return a JSON payload carrying the
// unencrypted PKCS #8 private key PEM (or null), matching certificate PEM (or
// null), and additional CA certificate PEMs. `lib/node/crypto.ts` turns these
// into `KeyObject` and `X509Certificate` instances with Node 27's exact shape.
TsString *ts_crypto_parse_pkcs12(TsArray *bundle, TsString *passphrase,
                                 int32_t has_pass) {
  if (!bundle || !bundle->data || bundle->len <= 0) {
    tsi_throw_coded("Error", "ERR_CRYPTO_OPERATION_FAILED",
                    "Input is not a valid PKCS#12 structure");
  }
  const uint8_t *p = (const uint8_t *)bundle->data;
  PKCS12 *p12 = d2i_PKCS12(NULL, &p, (size_t)bundle->len);
  if (!p12) {
    ERR_clear_error();
    tsi_throw_coded("Error", "ERR_CRYPTO_OPERATION_FAILED",
                    "Input is not a valid PKCS#12 structure");
  }
  const char *pw = (has_pass && passphrase) ? tsi_cstr(passphrase) : "";
  EVP_PKEY *pkey = NULL;
  X509 *cert = NULL;
  STACK_OF(X509) *ca = NULL;
  int ok = PKCS12_parse(p12, pw, &pkey, &cert, &ca);
  if (!ok && !has_pass) {
    // When no passphrase was passed, try NULL as well (PKCS#12 empty-byte-string
    // password vs two-zero-byte BMPString empty password).
    ERR_clear_error();
    ok = PKCS12_parse(p12, NULL, &pkey, &cert, &ca);
  }
  if (!ok) {
    uint32_t err = ERR_peek_last_error();
    int reason = ERR_GET_REASON(err);
    ERR_clear_error();
    PKCS12_free(p12);
    if (pkey) EVP_PKEY_free(pkey);
    if (cert) X509_free(cert);
    if (ca) sk_X509_pop_free(ca, X509_free);
    if (reason == PKCS8_R_INCORRECT_PASSWORD) {
      tsi_throw_coded("Error", "ERR_OSSL_PKCS12_MAC_VERIFY_FAILURE",
                      "error:11800071:PKCS12 routines::mac verify failure");
    }
    tsi_throw_coded("Error", "ERR_CRYPTO_OPERATION_FAILED",
                    "Input is not a valid PKCS#12 structure");
  }
  PKCS12_free(p12);

  X509Buf b = {0};
  x509_buf_put(&b, "{\"privateKeyPem\":", 17);
  if (pkey) {
    BIO *bio = BIO_new(BIO_s_mem());
    if (bio && PEM_write_bio_PKCS8PrivateKey(bio, pkey, NULL, NULL, 0, NULL, NULL)) {
      char *ptr = NULL;
      long len = BIO_get_mem_data(bio, &ptr);
      x509_json_escape(&b, ptr ? ptr : "", len > 0 ? (size_t)len : 0);
    } else {
      x509_buf_put(&b, "null", 4);
    }
    if (bio) BIO_free(bio);
    EVP_PKEY_free(pkey);
  } else {
    x509_buf_put(&b, "null", 4);
  }

  x509_buf_put(&b, ",\"certificatePem\":", 18);
  if (cert) {
    BIO *bio = BIO_new(BIO_s_mem());
    if (bio && PEM_write_bio_X509(bio, cert)) {
      char *ptr = NULL;
      long len = BIO_get_mem_data(bio, &ptr);
      x509_json_escape(&b, ptr ? ptr : "", len > 0 ? (size_t)len : 0);
    } else {
      x509_buf_put(&b, "null", 4);
    }
    if (bio) BIO_free(bio);
    X509_free(cert);
  } else {
    x509_buf_put(&b, "null", 4);
  }

  x509_buf_put(&b, ",\"additionalCertificatesPem\":[", 30);
  if (ca) {
    size_t n = sk_X509_num(ca);
    for (size_t i = 0; i < n; i++) {
      X509 *c = sk_X509_value(ca, i);
      if (i > 0) x509_buf_put(&b, ",", 1);
      BIO *bio = BIO_new(BIO_s_mem());
      if (bio && PEM_write_bio_X509(bio, c)) {
        char *ptr = NULL;
        long len = BIO_get_mem_data(bio, &ptr);
        x509_json_escape(&b, ptr ? ptr : "", len > 0 ? (size_t)len : 0);
      } else {
        x509_buf_put(&b, "\"\"", 2);
      }
      if (bio) BIO_free(bio);
    }
    sk_X509_pop_free(ca, X509_free);
  }
  x509_buf_put(&b, "]}", 2);
  ERR_clear_error();
  TsString *out = ts_str_new_lit(b.data ? b.data : "{}");
  free(b.data);
  return out;
}

// -------------------------------------------------- node:crypto KEM (encap/decap)

// RFC 9180 Section 4.1 DHKEM ExtractAndExpand:
//   suite_id = "KEM" || I2OSP(kem_id, 2)
//   eae_prk = LabeledExtract("", "eae_prk", dh)
//   shared_secret = LabeledExpand(eae_prk, "shared_secret", kem_context, Nsecret)
static int dhkem_extract_and_expand(uint8_t *out, size_t nsecret,
                                    uint16_t kem_id, const EVP_MD *md,
                                    const uint8_t *dh, size_t dh_len,
                                    const uint8_t *enc, size_t enc_len,
                                    const uint8_t *pk_rm, size_t pk_rm_len) {
  uint8_t suite_id[5] = {
      'K', 'E', 'M', (uint8_t)(kem_id >> 8), (uint8_t)(kem_id & 0xffu),
  };
  // labeled_ikm = "HPKE-v1" (7) || suite_id (5) || "eae_prk" (7) || dh
  size_t ikm_len = 7 + 5 + 7 + dh_len;
  uint8_t *ikm = malloc(ikm_len);
  if (!ikm) return 0;
  size_t pos = 0;
  memcpy(ikm + pos, "HPKE-v1", 7); pos += 7;
  memcpy(ikm + pos, suite_id, 5); pos += 5;
  memcpy(ikm + pos, "eae_prk", 7); pos += 7;
  memcpy(ikm + pos, dh, dh_len);

  uint8_t prk[EVP_MAX_MD_SIZE];
  size_t prk_len = 0;
  uint8_t zero_salt[EVP_MAX_MD_SIZE];
  memset(zero_salt, 0, sizeof zero_salt);
  size_t hash_len = EVP_MD_size(md);
  int ok = HKDF_extract(prk, &prk_len, md, ikm, ikm_len, zero_salt, hash_len);
  OPENSSL_cleanse(ikm, ikm_len);
  free(ikm);
  if (!ok) {
    OPENSSL_cleanse(prk, sizeof prk);
    return 0;
  }

  // labeled_info = I2OSP(Nsecret, 2) || "HPKE-v1" (7) || suite_id (5) ||
  //                "shared_secret" (13) || enc || pkRm
  size_t info_len = 2 + 7 + 5 + 13 + enc_len + pk_rm_len;
  uint8_t *info = malloc(info_len);
  if (!info) {
    OPENSSL_cleanse(prk, sizeof prk);
    return 0;
  }
  pos = 0;
  info[pos++] = (uint8_t)(nsecret >> 8);
  info[pos++] = (uint8_t)(nsecret & 0xffu);
  memcpy(info + pos, "HPKE-v1", 7); pos += 7;
  memcpy(info + pos, suite_id, 5); pos += 5;
  memcpy(info + pos, "shared_secret", 13); pos += 13;
  memcpy(info + pos, enc, enc_len); pos += enc_len;
  memcpy(info + pos, pk_rm, pk_rm_len);

  ok = HKDF_expand(out, nsecret, md, prk, prk_len, info, info_len);
  OPENSSL_cleanse(prk, sizeof prk);
  free(info);
  return ok;
}

static int ec_dhkem_params(int nid, uint16_t *kem_id, const EVP_MD **md,
                           size_t *nsecret, size_t *field_len, size_t *nenc) {
  switch (nid) {
    case NID_X9_62_prime256v1:
      *kem_id = 0x0010;
      *md = EVP_sha256();
      *nsecret = 32;
      *field_len = 32;
      *nenc = 65;
      return 1;
    case NID_secp384r1:
      *kem_id = 0x0011;
      *md = EVP_sha384();
      *nsecret = 48;
      *field_len = 48;
      *nenc = 97;
      return 1;
    case NID_secp521r1:
      *kem_id = 0x0012;
      *md = EVP_sha512();
      *nsecret = 64;
      *field_len = 66;
      *nenc = 133;
      return 1;
    default:
      return 0;
  }
}

// Pack `[u32_le sk_len][sk][ct]` into a single `Buffer` for `lib/node/crypto.ts`.
static TsArray *pack_kem_output(const uint8_t *sk, size_t sk_len,
                                const uint8_t *ct, size_t ct_len) {
  TsArray *out = ts_array_new(1, (int64_t)(4 + sk_len + ct_len), NULL);
  uint8_t *dst = (uint8_t *)out->data;
  uint32_t sl = (uint32_t)sk_len;
  dst[0] = (uint8_t)(sl & 0xffu);
  dst[1] = (uint8_t)((sl >> 8) & 0xffu);
  dst[2] = (uint8_t)((sl >> 16) & 0xffu);
  dst[3] = (uint8_t)((sl >> 24) & 0xffu);
  memcpy(dst + 4, sk, sk_len);
  memcpy(dst + 4 + sk_len, ct, ct_len);
  return out;
}

TsArray *ts_crypto_encapsulate(TsCryptoKey *key) {
  if (!key || key->kind != TS_OBJ_CRYPTOKEY || !key->pkey) {
    tsi_throw_named("TypeError", "Invalid key for encapsulate");
  }
  int id = EVP_PKEY_id(key->pkey);
  if (id == EVP_PKEY_ML_KEM_768 || id == EVP_PKEY_ML_KEM_1024) {
    EVP_PKEY_CTX *ctx = EVP_PKEY_CTX_new(key->pkey, NULL);
    size_t ct_len = 0, sk_len = 0;
    int ok = ctx && EVP_PKEY_encapsulate_init(ctx, NULL)
             && EVP_PKEY_encapsulate(ctx, NULL, &ct_len, NULL, &sk_len);
    uint8_t *ct = ok ? malloc(ct_len) : NULL;
    uint8_t *sk = ok ? malloc(sk_len) : NULL;
    ok = ok && ct && sk && EVP_PKEY_encapsulate(ctx, ct, &ct_len, sk, &sk_len);
    if (ctx) EVP_PKEY_CTX_free(ctx);
    if (!ok) {
      if (sk) { OPENSSL_cleanse(sk, sk_len); free(sk); }
      free(ct);
      ERR_clear_error();
      tsi_throw_named("Error", "KEM encapsulation failed");
    }
    TsArray *out = pack_kem_output(sk, sk_len, ct, ct_len);
    OPENSSL_cleanse(sk, sk_len);
    free(sk);
    free(ct);
    return out;
  }

  if (id == EVP_PKEY_RSA) {
    // RFC 5990 RSASVE: pick uniform z in [2, n - 1), c = z^e mod n.
    RSA *rsa = EVP_PKEY_get0_RSA(key->pkey);
    unsigned k = rsa ? RSA_size(rsa) : 0;
    const BIGNUM *n = rsa ? RSA_get0_n(rsa) : NULL;
    if (!rsa || k == 0 || !n) {
      tsi_throw_named("Error", "Invalid RSA key for encapsulate");
    }
    BIGNUM *bound = BN_dup(n);
    BIGNUM *z = BN_new();
    uint8_t *sk = malloc(k);
    uint8_t *ct = malloc(k);
    int ok = bound && z && sk && ct && BN_sub_word(bound, 3) && BN_rand_range(z, bound)
             && BN_add_word(z, 2) && BN_bn2bin_padded(sk, k, z)
             && RSA_public_encrypt(k, sk, ct, rsa, RSA_NO_PADDING) == (int)k;
    BN_free(bound);
    BN_clear_free(z);
    if (!ok) {
      if (sk) { OPENSSL_cleanse(sk, k); free(sk); }
      free(ct);
      ERR_clear_error();
      tsi_throw_named("Error", "RSA encapsulation failed");
    }
    TsArray *out = pack_kem_output(sk, k, ct, k);
    OPENSSL_cleanse(sk, k);
    free(sk);
    free(ct);
    return out;
  }

  if (id == EVP_PKEY_X25519) {
    uint8_t pk_rm[32], enc[32], sk_e[32], dh[32], ss[32];
    size_t pk_len = sizeof pk_rm;
    if (!EVP_PKEY_get_raw_public_key(key->pkey, pk_rm, &pk_len) || pk_len != 32) {
      ERR_clear_error();
      tsi_throw_named("Error", "Failed to read X25519 public key");
    }
    X25519_keypair(enc, sk_e);
    int ok = X25519(dh, sk_e, pk_rm)
             && dhkem_extract_and_expand(ss, 32, 0x0020, EVP_sha256(),
                                         dh, 32, enc, 32, pk_rm, 32);
    OPENSSL_cleanse(sk_e, sizeof sk_e);
    OPENSSL_cleanse(dh, sizeof dh);
    if (!ok) {
      OPENSSL_cleanse(ss, sizeof ss);
      ERR_clear_error();
      tsi_throw_named("Error", "X25519 encapsulation failed");
    }
    TsArray *out = pack_kem_output(ss, 32, enc, 32);
    OPENSSL_cleanse(ss, sizeof ss);
    return out;
  }

  if (id == EVP_PKEY_EC) {
    EC_KEY *ec = EVP_PKEY_get0_EC_KEY(key->pkey);
    const EC_GROUP *grp = ec ? EC_KEY_get0_group(ec) : NULL;
    int nid = grp ? EC_GROUP_get_curve_name(grp) : NID_undef;
    uint16_t kem_id = 0;
    const EVP_MD *md = NULL;
    size_t nsecret = 0, field_len = 0, nenc = 0;
    if (!ec || !grp || !ec_dhkem_params(nid, &kem_id, &md, &nsecret, &field_len, &nenc)) {
      tsi_throw_named("Error", "Unsupported EC curve for encapsulate");
    }
    uint8_t pk_rm[133], enc[133], dh[66], ss[64];
    size_t pk_len = EC_POINT_point2oct(grp, EC_KEY_get0_public_key(ec),
                                       POINT_CONVERSION_UNCOMPRESSED, pk_rm, nenc, NULL);
    EC_KEY *eph = EC_KEY_new_by_curve_name(nid);
    int ok = pk_len == nenc && eph && EC_KEY_generate_key(eph);
    size_t enc_len = ok ? EC_POINT_point2oct(grp, EC_KEY_get0_public_key(eph),
                                             POINT_CONVERSION_UNCOMPRESSED, enc, nenc, NULL)
                        : 0;
    int dh_got = (ok && enc_len == nenc)
                     ? ECDH_compute_key(dh, field_len, EC_KEY_get0_public_key(ec), eph, NULL)
                     : -1;
    if (eph) EC_KEY_free(eph);
    ok = ok && dh_got == (int)field_len
         && dhkem_extract_and_expand(ss, nsecret, kem_id, md,
                                     dh, field_len, enc, nenc, pk_rm, nenc);
    OPENSSL_cleanse(dh, sizeof dh);
    if (!ok) {
      OPENSSL_cleanse(ss, sizeof ss);
      ERR_clear_error();
      tsi_throw_named("Error", "EC encapsulation failed");
    }
    TsArray *out = pack_kem_output(ss, nsecret, enc, nenc);
    OPENSSL_cleanse(ss, sizeof ss);
    return out;
  }

  tsi_throw_named("Error", "Unsupported key type for encapsulate");
}

TsArray *ts_crypto_decapsulate(TsCryptoKey *key, TsArray *ciphertext) {
  if (!key || key->kind != TS_OBJ_CRYPTOKEY || !key->pkey || key->type != KEY_PRIVATE) {
    tsi_throw_named("TypeError", "Key must be a private key for decapsulate");
  }
  const uint8_t *ct = (ciphertext && ciphertext->data) ? (const uint8_t *)ciphertext->data
                                                       : (const uint8_t *)"";
  size_t ct_len = (ciphertext && ciphertext->len > 0) ? (size_t)ciphertext->len : 0;
  int id = EVP_PKEY_id(key->pkey);

  if (id == EVP_PKEY_ML_KEM_768 || id == EVP_PKEY_ML_KEM_1024) {
    EVP_PKEY_CTX *ctx = EVP_PKEY_CTX_new(key->pkey, NULL);
    size_t sk_len = 0;
    int ok = ctx && EVP_PKEY_decapsulate_init(ctx, NULL)
             && EVP_PKEY_decapsulate(ctx, NULL, &sk_len, ct, ct_len);
    TsArray *out = ok ? ts_array_new(1, (int64_t)sk_len, NULL) : NULL;
    ok = ok && out && EVP_PKEY_decapsulate(ctx, (uint8_t *)out->data, &sk_len, ct, ct_len);
    if (ctx) EVP_PKEY_CTX_free(ctx);
    if (!ok) {
      if (out) ts_array_drop(out);
      ERR_clear_error();
      tsi_throw_named("Error", "KEM decapsulation failed");
    }
    out->len = (int64_t)sk_len;
    return out;
  }

  if (id == EVP_PKEY_RSA) {
    RSA *rsa = EVP_PKEY_get0_RSA(key->pkey);
    unsigned k = rsa ? RSA_size(rsa) : 0;
    if (!rsa || k == 0 || ct_len != k) {
      tsi_throw_named("Error", "Invalid RSA ciphertext length");
    }
    TsArray *out = ts_array_new(1, (int64_t)k, NULL);
    int n = RSA_private_decrypt(k, ct, (uint8_t *)out->data, rsa, RSA_NO_PADDING);
    if (n != (int)k) {
      ts_array_drop(out);
      ERR_clear_error();
      tsi_throw_named("Error", "RSA decapsulation failed");
    }
    return out;
  }

  if (id == EVP_PKEY_X25519) {
    if (ct_len != 32) {
      tsi_throw_named("Error", "Invalid X25519 ciphertext length");
    }
    uint8_t sk_r[32], pk_rm[32], dh[32], ss[32];
    size_t sk_len = sizeof sk_r, pk_len = sizeof pk_rm;
    int ok = EVP_PKEY_get_raw_private_key(key->pkey, sk_r, &sk_len) && sk_len == 32
             && EVP_PKEY_get_raw_public_key(key->pkey, pk_rm, &pk_len) && pk_len == 32
             && X25519(dh, sk_r, ct)
             && dhkem_extract_and_expand(ss, 32, 0x0020, EVP_sha256(),
                                         dh, 32, ct, 32, pk_rm, 32);
    OPENSSL_cleanse(sk_r, sizeof sk_r);
    OPENSSL_cleanse(dh, sizeof dh);
    if (!ok) {
      OPENSSL_cleanse(ss, sizeof ss);
      ERR_clear_error();
      tsi_throw_named("Error", "X25519 decapsulation failed");
    }
    TsArray *out = ts_array_new(1, 32, NULL);
    memcpy(out->data, ss, 32);
    OPENSSL_cleanse(ss, sizeof ss);
    return out;
  }

  if (id == EVP_PKEY_EC) {
    EC_KEY *ec = EVP_PKEY_get0_EC_KEY(key->pkey);
    const EC_GROUP *grp = ec ? EC_KEY_get0_group(ec) : NULL;
    int nid = grp ? EC_GROUP_get_curve_name(grp) : NID_undef;
    uint16_t kem_id = 0;
    const EVP_MD *md = NULL;
    size_t nsecret = 0, field_len = 0, nenc = 0;
    if (!ec || !grp || !ec_dhkem_params(nid, &kem_id, &md, &nsecret, &field_len, &nenc)) {
      tsi_throw_named("Error", "Unsupported EC curve for decapsulate");
    }
    if (ct_len != nenc) {
      tsi_throw_named("Error", "Invalid EC ciphertext length");
    }
    uint8_t pk_rm[133], dh[66], ss[64];
    size_t pk_len = EC_POINT_point2oct(grp, EC_KEY_get0_public_key(ec),
                                       POINT_CONVERSION_UNCOMPRESSED, pk_rm, nenc, NULL);
    EC_POINT *peer = EC_POINT_new(grp);
    int ok = pk_len == nenc && peer && EC_POINT_oct2point(grp, peer, ct, ct_len, NULL);
    int dh_got = ok ? ECDH_compute_key(dh, field_len, peer, ec, NULL) : -1;
    if (peer) EC_POINT_free(peer);
    ok = ok && dh_got == (int)field_len
         && dhkem_extract_and_expand(ss, nsecret, kem_id, md,
                                     dh, field_len, ct, ct_len, pk_rm, nenc);
    OPENSSL_cleanse(dh, sizeof dh);
    if (!ok) {
      OPENSSL_cleanse(ss, sizeof ss);
      ERR_clear_error();
      tsi_throw_named("Error", "EC decapsulation failed");
    }
    TsArray *out = ts_array_new(1, (int64_t)nsecret, NULL);
    memcpy(out->data, ss, nsecret);
    OPENSSL_cleanse(ss, sizeof ss);
    return out;
  }

  tsi_throw_named("Error", "Unsupported key type for decapsulate");
}

// ---------------------------------------------- SubtleCrypto WebCrypto KEM

// Alphabetical layout matching `intern_shape([sharedKey, ciphertext])` /
// `intern_shape([ciphertext, sharedKey])` in `crates/ferrits-core/src/api/crypto.rs`.
typedef struct {
  TsBuffer *ciphertext;
  TsBuffer *sharedKey;
} TsSubtleEncapBits;

typedef struct {
  TsBuffer *ciphertext;
  TsCryptoKey *sharedKey;
} TsSubtleEncapKey;

static int subtle_is_mlkem(int alg) {
  return alg == ALG_ML_KEM_768 || alg == ALG_ML_KEM_1024;
}

static int subtle_is_kem_target(int alg) {
  return alg == ALG_AES_GCM || alg == ALG_AES_CBC || alg == ALG_AES_CTR
         || alg == ALG_AES_KW || alg == ALG_HMAC || alg == ALG_HKDF
         || alg == ALG_PBKDF2;
}

static void run_subtle_encap(SubtleWork *s) {
  if (s->err[0]) return;
  EVP_PKEY_CTX *ctx = EVP_PKEY_CTX_new(s->key->pkey, NULL);
  size_t ct_len = 0, sk_len = 0;
  int ok = ctx && EVP_PKEY_encapsulate_init(ctx, NULL)
           && EVP_PKEY_encapsulate(ctx, NULL, &ct_len, NULL, &sk_len);
  uint8_t *ct = ok ? malloc(ct_len) : NULL;
  uint8_t *sk = ok ? malloc(sk_len) : NULL;
  if (ok && (!ct || !sk)) trap("out of memory encapsulating");
  ok = ok && EVP_PKEY_encapsulate(ctx, ct, &ct_len, sk, &sk_len);
  if (ctx) EVP_PKEY_CTX_free(ctx);
  if (!ok) {
    if (sk) { OPENSSL_cleanse(sk, sk_len); free(sk); }
    free(ct);
    s->dom = "OperationError";
    fail(s, "encapsulation failed");
    return;
  }
  s->out = ct;
  s->out_len = ct_len;
  s->secret = sk;
  s->secret_len = sk_len;
}

static void run_subtle_decap(SubtleWork *s) {
  if (s->err[0]) return;
  EVP_PKEY_CTX *ctx = EVP_PKEY_CTX_new(s->key->pkey, NULL);
  size_t sk_len = 0;
  int ok = ctx && EVP_PKEY_decapsulate_init(ctx, NULL)
           && EVP_PKEY_decapsulate(ctx, NULL, &sk_len, s->data, s->data_len);
  uint8_t *sk = ok ? malloc(sk_len) : NULL;
  if (ok && !sk) trap("out of memory decapsulating");
  ok = ok && EVP_PKEY_decapsulate(ctx, sk, &sk_len, s->data, s->data_len);
  if (ctx) EVP_PKEY_CTX_free(ctx);
  if (!ok) {
    if (sk) { OPENSSL_cleanse(sk, sk_len); free(sk); }
    s->dom = "OperationError";
    fail(s, "decapsulation failed");
    return;
  }
  s->out = sk;
  s->out_len = sk_len;
}

static void encap_to_key(SubtleWork *s) {
  if (s->err[0]) return;
  s->alg = s->to_alg;
  s->md = s->to_md;
  s->pkey_type[0] = KEY_SECRET;
}

TS_SUBTLE_RUN(run_subtle_encap_bits_w, run_subtle_encap(s))
TS_SUBTLE_RUN(run_subtle_encap_key_w, (run_subtle_encap(s), encap_to_key(s)))
TS_SUBTLE_RUN(run_subtle_decap_bits_w, run_subtle_decap(s))
TS_SUBTLE_RUN(run_subtle_decap_key_w, (run_subtle_decap(s), derived_to_key(s)))

static void encap_bits_done(TsWork *w) {
  SubtleWork *s = (SubtleWork *)w;
  if (s->err[0] && s->dom) {
    tsi_promise_reject_owned(s->promise, tsi_dom_exception(s->dom, s->err));
  } else if (s->err[0]) {
    tsi_promise_settle_error(s->promise, s->err);
  } else {
    TsSubtleEncapBits *r = ts_alloc((int64_t)sizeof *r);
    r->ciphertext = tsi_buffer_of(s->out, (int64_t)s->out_len);
    r->sharedKey = tsi_buffer_of(s->secret, (int64_t)s->secret_len);
    tsi_promise_settle_ptr(s->promise, r);
  }
  ts_promise_drop(s->promise);
  if (s->key) ts_cryptokey_drop(s->key);
  work_free(s);
}

static void encap_key_done(TsWork *w) {
  SubtleWork *s = (SubtleWork *)w;
  if (s->err[0] && s->dom) {
    tsi_promise_reject_owned(s->promise, tsi_dom_exception(s->dom, s->err));
  } else if (s->err[0]) {
    tsi_promise_settle_error(s->promise, s->err);
  } else {
    TsSubtleEncapKey *r = ts_alloc((int64_t)sizeof *r);
    r->ciphertext = tsi_buffer_of(s->out, (int64_t)s->out_len);
    r->sharedKey = take_key(s, 0);
    tsi_promise_settle_ptr(s->promise, r);
  }
  ts_promise_drop(s->promise);
  if (s->key) ts_cryptokey_drop(s->key);
  work_free(s);
}

static void validate_kem_target(SubtleWork *s, TsString *to_alg, TsString *to_hash,
                                int32_t extractable, TsString *usages) {
  s->to_alg = alg_of(to_alg);
  s->to_md = md_of(to_hash);
  s->extractable = extractable;
  set_usages(s, usages);
  if (!subtle_is_kem_target(s->to_alg)) {
    s->dom = "NotSupportedError";
    fail(s, "Unrecognized algorithm name");
    return;
  }
  if ((s->to_alg == ALG_HKDF || s->to_alg == ALG_PBKDF2) && extractable) {
    s->dom = "SyntaxError";
    fail(s, s->to_alg == ALG_HKDF ? "HKDF keys are not extractable"
                                  : "PBKDF2 keys are not extractable");
    return;
  }
  if (s->to_alg == ALG_HMAC && !s->to_md) {
    s->dom = "NotSupportedError";
    fail(s, "Unrecognized hash algorithm name");
  }
}

TsPromise *ts_subtle_encapsulate_bits(TsString *alg, TsCryptoKey *key,
                                      const TsElemOps *ops) {
  SubtleWork *s = work_new(OP_DERIVE);
  s->alg = alg_of(alg);
  s->key = key;
  ts_cryptokey_dup(key);
  if (!subtle_is_mlkem(s->alg)) {
    s->dom = "NotSupportedError";
    fail(s, "Unrecognized algorithm name");
  } else if (!key || !key->pkey || key->alg != s->alg || key->type != KEY_PUBLIC) {
    s->dom = "InvalidAccessError";
    fail(s, "Invalid encapsulation key");
  }
  return start(s, ops, run_subtle_encap_bits_w, encap_bits_done);
}

TsPromise *ts_subtle_encapsulate_key(TsString *alg, TsCryptoKey *key,
                                     TsString *to_alg, TsString *to_hash,
                                     int32_t extractable, TsString *usages,
                                     const TsElemOps *ops) {
  SubtleWork *s = work_new(OP_DERIVE);
  s->alg = alg_of(alg);
  s->key = key;
  ts_cryptokey_dup(key);
  if (!subtle_is_mlkem(s->alg)) {
    s->dom = "NotSupportedError";
    fail(s, "Unrecognized algorithm name");
  } else if (!key || !key->pkey || key->alg != s->alg || key->type != KEY_PUBLIC) {
    s->dom = "InvalidAccessError";
    fail(s, "Invalid encapsulation key");
  } else {
    validate_kem_target(s, to_alg, to_hash, extractable, usages);
  }
  return start(s, ops, run_subtle_encap_key_w, encap_key_done);
}

TsPromise *ts_subtle_decapsulate_bits(TsString *alg, TsCryptoKey *key,
                                      TsArray *ciphertext) {
  SubtleWork *s = work_new(OP_DERIVE);
  s->alg = alg_of(alg);
  s->key = key;
  ts_cryptokey_dup(key);
  s->data = copy_bytes(ciphertext, &s->data_len);
  if (!subtle_is_mlkem(s->alg)) {
    s->dom = "NotSupportedError";
    fail(s, "Unrecognized algorithm name");
  } else if (!key || !key->pkey || key->alg != s->alg || key->type != KEY_PRIVATE) {
    s->dom = "InvalidAccessError";
    fail(s, "Invalid decapsulation key");
  }
  return start_bytes(s, run_subtle_decap_bits_w);
}

TsPromise *ts_subtle_decapsulate_key(TsString *alg, TsCryptoKey *key,
                                     TsArray *ciphertext, TsString *to_alg,
                                     TsString *to_hash, int32_t extractable,
                                     TsString *usages) {
  SubtleWork *s = work_new(OP_DERIVE);
  s->alg = alg_of(alg);
  s->key = key;
  ts_cryptokey_dup(key);
  s->data = copy_bytes(ciphertext, &s->data_len);
  if (!subtle_is_mlkem(s->alg)) {
    s->dom = "NotSupportedError";
    fail(s, "Unrecognized algorithm name");
  } else if (!key || !key->pkey || key->alg != s->alg || key->type != KEY_PRIVATE) {
    s->dom = "InvalidAccessError";
    fail(s, "Invalid decapsulation key");
  } else {
    validate_kem_target(s, to_alg, to_hash, extractable, usages);
  }
  return start(s, &ts_elem_cryptokey, run_subtle_decap_key_w, key_done);
}
