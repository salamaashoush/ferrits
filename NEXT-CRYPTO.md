# The rest of crypto, and the protocols over it: what got built

The prompt this file used to carry is done. What follows is what is here now,
what is still `Lower::Todo`, and the decisions that were made along the way, so
that the next change starts from them rather than repeating the measurements.

## What is built

**`node:crypto`.** The one-shot `hash`, `randomBytes`, `randomUUID`,
`timingSafeEqual` and `getRandomValues` were already here. Added: `createHash`
and `createHmac`, which are one `TsHash` under two types, with `update`,
`digest` in hex, base64 and base64url, and `copy` on the digest half.

`createHash(a).update(b).digest()` written as one expression never builds the
object. `Builder::one_shot_digest` reads the chain before the receiver is
lowered, which is what allocates the context, and emits the `EVP_Digest`
one-shot instead: two million 64-byte digests are 153 ms against node's 713.

**`crypto.subtle`.** Thirteen algorithms, which is WebCrypto's whole list:
AES-GCM, AES-CBC, AES-CTR, HMAC, HKDF, PBKDF2, RSA-OAEP, RSASSA-PKCS1-v1_5,
RSA-PSS, ECDSA, ECDH, Ed25519 and X25519, with raw, spki and pkcs8 import and
export, and `CryptoKey` as a builtin type.

Two things settle its shape. The algorithm is written out at the call, so
`src/build/lower/subtle.rs` reads it there and what crosses is the parameters
that name uses; an option the algorithm has no use for is an error naming it.
And every operation goes to the threadpool, because node settles a digest after
the microtask queue has drained and a program that interleaves the two can see
the difference.

**`node:tls` and `node:https`.** TLS is a transform on a socket's byte stream
rather than a second kind of socket. `runtime/net.c` keeps the descriptor, the
poller registration and the one-operation-per-direction rule; a watcher gains
one pointer and a table of three functions it calls instead of `recv` and
`send`. `node:https` is `http.serve` with that table under it, so a handler
written for one runs unchanged under the other.

**`node:zlib`.** zlib-ng's portable half. Eighteen names are three operations
and two constants, both carried by the member's own name.

**`node:http2`.** nghttp2, both halves. The client answers a `Response` and
multiplexes; the server takes `http.serve`'s handler unchanged.

**The build split.** The default is `-O1` without cross-module inlining and
`--release` is `-O3` with it. Every gate and every benchmark script passes
`--release`.

**Then the gaps that were gaps.** `createCipheriv` and `createDecipheriv` as a
`Cipher`/`Decipher` pair over one `EVP_CIPHER_CTX`; `pbkdf2Sync` and
`randomInt`; `CryptoKey.usages`, partitioned per half of a pair as the
specification says; `zlib`'s `unzip` family; `tls.rootCertificates` and
`getSession`; `Headers.append` and `getSetCookie`; and `process.versions`
reporting each linked library under its own version.

## What is still declared and not built

Everything here needs a type this compiler does not have, a second library, or
a record that cannot hold what node's object holds.

- `crypto.generateKeyPairSync`, which answers a pair of `KeyObject`s. That is
  node's own key type and is not `CryptoKey`: it carries a PEM or DER encoding
  and the options that produced it, and nothing here has one.
- `subtle.wrapKey` and `unwrapKey`, which are `encrypt` and `decrypt` over an
  exported key, and AES-KW, which is the wrapping algorithm neither reaches.
- `CryptoKey.algorithm`: an object whose fields are a different set per
  algorithm, which no one record can be. The three questions that are the same
  everywhere are properties beside it, which is surface node does not have.
- `zlib`'s brotli and zstd families, each a second library with a second
  format.
- `http2`'s cleartext server and node's event-shaped one. An HTTP/2 response
  whose body is a stream is a 501 rather than a body cut off partway: it needs
  nghttp2's deferred data provider.
- `http2.getPackedSettings` and `getUnpackedSettings`, which are the same eight
  fields through nghttp2's `pack_settings_payload` and a round trip rather than
  a constant. `getDefaultSettings` is built and is the worked example for both:
  what blocked all three was being read as a record, and a record's fields are
  every one eight bytes so that C can lay one out without knowing the shape.
  Two of these eight are booleans, so the object is interned at the call and
  built there instead, which is what `Promise.withResolvers` already does with
  a shape the table cannot spell either.
- `tls.getPeerCertificate`, an object of eighteen fields several of which are
  certificates themselves, and `renegotiate`, which TLS 1.3 does not have and
  this build's floor is 1.2.
- `node:http`'s client. `request` and `get` are still `Todo` there, and
  `https`' are for the same reason: it is a request writer, a response parser
  and a connection pool, and it is a piece of work rather than a transport
  swap. `http2`'s client is the only HTTP client here.

## The decisions, with their reasons

**Trust anchors are the platform's.** Node bundles Mozilla's list at 69,632
bytes in every binary and a list that goes stale between releases;
`runtime/tls.c` reads the store the platform keeps up to date, in the order
every other native toolchain looks. It is a divergence and `ROADMAP.md` names
it; `ca` overrides it and then the two engines agree by construction.

**One entry point per algorithm family, not one dispatcher.** A switch on which
algorithm it is, is a branch the linker cannot resolve, and one arm of it
reached `EVP_parse_public_key`, which walks every key method BoringSSL has: an
AES-GCM program linked ML-KEM and ML-DSA at 929,512 bytes and links 229,448
now. The algorithm is written out at every call, so the choice belongs where
the rest of the compile-time decisions are.

**zlib-ng over zlib, and its portable half over its vector one.** The numbers
and the one place the two libraries disagree are in `runtime/vendor/NOTICE`.

**nghttp2 over writing HTTP/2.** MIT with no linking condition, twenty-six
plain C files, and 151,976 bytes linked. `runtime/vendor/NOTICE` again.

## The traps, which are still traps

- **A helper answering its receiver must take a reference.** `ts_hash_update`
  and `ts_crypto_random_fill` both answer what they were given, and without the
  dup the caller's release frees what the caller still holds.
- **BoringSSL and `cxxshim.cc` are not instrumented under `--sanitize`.** A new
  C++ unit goes on the same footing.
- **A weak definition in an archive member does not pull that member in.**
  `cxxshim.cc`'s third symbol had to be strong, and the comment there says why.
- **`http.c` and `net.c` must not name anything in `tls.c`.** Both are on every
  program's path and `tls.c` reaches 1.2 MB of SSL layer. `http_shut` named
  `ts_tlsctx_drop` for one commit, and a `node:zlib` program was 1,377,784
  bytes rather than 242,808. The tables of function pointers in `net.h` and on
  `TsHttp` are what keep the two apart.
- **`SSL_set1_host` on an address literal matches nothing.** RFC 6066 says SNI
  carries a name and never an address, and the certificate check is against the
  `iPAddress` entries: `X509_VERIFY_PARAM_set1_ip_asc` is the other call.
- **A digest name BoringSSL lacks must not be approximated.** No SHA-3, no
  BLAKE2. Node has them; adding one is a divergence rather than a gap.
- **The compiler carries its runtime inside it.** A new file under `runtime/`
  is picked up by `build.rs`; a new *kind* of file needs its extension in the
  filter. And a stale packed runtime is what a mysterious hang usually is:
  `cargo build` is what repacks it.
- **A header name comparison has to fold both sides.** `fold_eq` folded the
  stored name against a `want` its comment promised was lower case, which was
  true of every caller inside `http.c` and not of `Headers.get`, whose `want`
  is whatever the program wrote: `h.get("CONTENT-TYPE")` answered null.
- **`process.versions` gets a key the day a library is linked and not before.**
  A program reads them to decide whether a codec or a cipher is there. Node
  reports `nghttp3` and `ngtcp2` as the empty string whether or not its build
  has them, which is the same mistake the other way round.
- **The C test scripts read the unit lists from `src/main.rs`.** Both of them
  do now, and the include list and the vendored defines with them; the one that
  kept its own copy stopped every runtime test linking the day zlib-ng arrived.
