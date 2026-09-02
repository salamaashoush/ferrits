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

**`subtle.wrapKey` and `unwrapKey`, and AES-KW with them.** A wrap is an
export and an encrypt and an unwrap a decrypt and an import, which is what the
specification says each is; both run in one work item rather than as two
chained promises, because nothing between the halves is observable and the
second would otherwise queue behind whatever the first settled in front of.
AES-KW is `AES_wrap_key` and its inverse, which is not a cipher over a message:
no iv, a whole number of eight-byte blocks in, eight bytes more out.

Which algorithms are a run of bytes rather than an `EVP_PKEY` was three lists
before this and is `crypto::is_secret` now. That is not tidying: a name in two
of the three was answered as a key pair by the checker and as one key by the
runtime, and the program then released a record's two pointers out of a single
key. It segfaulted where the key was dropped, several statements after the
call that was wrong.

**`KeyObject`, and node's key API over it.** `generateKeyPairSync` for the four
families BoringSSL has, `createSecretKey`, and `type`, `asymmetricKeyType`,
`symmetricKeySize`, `equals` and `export` on the key. It is a second `Ty` over
the same `TsCryptoKey` rather than a second key: a key is an `EVP_PKEY` or a
run of bytes whichever API produced it, and `Hash` and `Hmac` already share a
struct for that reason. What differs is the surface and the names the two APIs
give an algorithm, `ed25519` here against the `Ed25519` `CryptoKey` answers.

`export` is the member worth reading twice. `format: "pem"` answers a string
and `format: "der"` a `Buffer`, so its *result type* is a question about what
the call wrote. `Ret::written_opt` is what reads it, and it is the same read
`written_name` already did, generalised from `name` to any option rather than
added beside it. A format that is not written out has nothing to read and says
so; PEM is written here as base64 and two labels rather than through
BoringSSL's PEM layer, which brings its BIO machinery for what is a base64.

**Then the gaps that were gaps.** `createCipheriv` and `createDecipheriv` as a
`Cipher`/`Decipher` pair over one `EVP_CIPHER_CTX`; `pbkdf2Sync` and
`randomInt`; `CryptoKey.usages`, partitioned per half of a pair as the
specification says; `zlib`'s `unzip` family; `tls.rootCertificates` and
`getSession`; `Headers.append` and `getSetCookie`; and `process.versions`
reporting each linked library under its own version.

## What is still declared and not built

Everything here needs a type this compiler does not have, a second library, or
a record that cannot hold what node's object holds.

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

**Splitting a key generator by family saves nothing, and the rest of this
file's splits do.** An Ed25519 program is 778,096 bytes and an RSA one 778,288,
against 61,320 for one whose only key is a secret. What costs is `EVP_PKEY` at
all: constructing one goes through the method table and that table names every
key method BoringSSL has, which is the mechanism the `EVP_parse_public_key`
note below describes arriving by another door. The generators are still one per
family, because the algorithm belongs where every other algorithm choice here
is, but do not expect the 717 KB back without an Ed25519 key that is 32 bytes
rather than an `EVP_PKEY` -- and then it is not the key the other API hands out.

**A name bound twice at a module's top level is a `SyntaxError` everywhere and
was accepted here**, which is the direction the contract calls a bug: a program
that does not run in node at all compiled and ran. `var` is the exception and
only against another `var`. An overload set is not one: its signatures have no
body, node never sees them, and counting them made every overload in the corpus
an error.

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
