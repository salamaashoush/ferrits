# Prompt: the rest of crypto, and the protocols over it

Paste this as the next task. BoringSSL is vendored, building and measured; what
is missing is surface, not a decision about a library. `NEXT-TLS.md` carries why
it rather than the other three, and `runtime/vendor/NOTICE` the numbers.

## Where this stands

`src/api/crypto.rs` has five members built and the rest declared and refused by
name. Built: `hash`, `randomBytes`, `randomUUID`, `timingSafeEqual`, and Web
Crypto's `getRandomValues`. `examples/conformance/crypto.ts` pins them against
node and passes byte for byte.

Everything else in that file, and all of `crypto.subtle`, is `Lower::Todo`.
There is no `node:tls`, no `node:https`, no `node:http2` and no `node:zlib`.

## The measurement that decides what "fast" means here

Every engine runs the same instructions. Measured in C on one harness:

```
                  SHA-256 2M x 64B   SHA-256 bulk   AES-256-GCM
BoringSSL                   105 ms     2573 MB/s     27115 MB/s
OpenSSL 3.6.3               347 ms     2591 MB/s     26799 MB/s
libsodium 1.0.22            451 ms      579 MB/s      2833 MB/s
mbedTLS 3.6.7               427 ms      596 MB/s       586 MB/s
a hand-written SHA-NI kernel     -     2591 MB/s             -
```

BoringSSL, OpenSSL and eighty lines of SHA-NI land within 0.2% of each other on
bulk hashing, because `sha256rnds2` sets the number and SHA-256 on one stream is
serial. **Nobody beats node and bun by a large factor on a bulk primitive.**

Where the room is, measured against the engines' own best APIs:

```
2M x 64-byte digests    node 1176 ms    bun 345 ms    BoringSSL from C 105 ms
AES-256-GCM, 1 MB       node 8255 MB/s  bun 11015     BoringSSL from C 27115
```

bun ships BoringSSL and still loses 3.3x on small digests and 2.5x on GCM to its
own library. That gap is the JavaScript boundary: an object per operation, a
Buffer around the answer, a dispatch through a table. It is the whole of what
there is to win, and `crypto.hash` already collects some of it: 155 ms against
node's 329 and bun's 366 on two million digests.

**So the rule for everything below: no context allocated per call, no Buffer
built that nobody reads, and the one-shot BoringSSL entry point wherever one
exists.** `runtime/crypto.c` shows the shape.

## What to build, in the order the dependencies fall

### 1. `Hash`, `Hmac` and the streaming half of `node:crypto`

`createHash(alg).update(x).digest()` is what most code writes, and it needs a
builtin type this compiler does not have. That is the `ty::BUILTINS` row plus
five arms described in `CLAUDE.md`, and it is the piece everything else waits
on, because `Cipher`, `Decipher`, `Sign`, `Verify` and `CryptoKey` are all the
same shape.

Watch the one-shot path: `createHash("sha256").update(b).digest()` with no
other reference to the object is `EVP_Digest`, and the MIR knows it is dead
after the `digest`. That reduction is worth the 3.4x between node and C.

### 2. `crypto.subtle`

Promise-returning by specification, which this compiler is well placed for:
`Promise` and `ArrayBuffer` are built and `Await<T>` is a type, so
`subtle.digest` is an ordinary member answering a promise.

The algorithm set is the work. Required: `AES-GCM`, `AES-CBC`, `AES-CTR`,
`RSA-OAEP`, `RSASSA-PKCS1-v1_5`, `RSA-PSS`, `ECDSA`, `ECDH`, `Ed25519`,
`X25519`, `HKDF`, `PBKDF2`. BoringSSL has all of them. `CryptoKey` is the
builtin type from item 1 again.

### 3. `node:tls`, then `node:https`

`tls.connect` and `tls.createServer` over the sockets that already exist.
`NEXT-IO.md` has the socket layer and `NEXT-HTTP.md` the server; `https` is
their composition and should add no protocol code of its own.

Two things to settle rather than discover. **Trust anchors:** BoringSSL ships no
default store, and node bundles Mozilla's. Reading the system bundle is one
line and diverges from node on which roots exist; bundling is 69,632 bytes and
does not. Decide it, write it down, and put the choice in `SEMANTICS` terms.
**Nonblocking:** `SSL_ERROR_WANT_READ` and `WANT_WRITE` map onto the readiness
loop, and `runtime/poll.c` is the half to read first.

The size to hold to: a working TLS client links at 1,408,104 bytes, and a
program touching none of it is still 17,824.

### 4. `node:http2` and `node:zlib`

HTTP/2 is HPACK, framing and flow control, and it is a protocol implementation
rather than a binding: BoringSSL gives ALPN and nothing above it. `nghttp2` is
the obvious vendoring, and the licence and size want the same treatment
`NEXT-TLS.md` gave the TLS candidates before anything is written.

zlib is smaller and comes first: `node:zlib` is `deflate`, `inflate`, `gzip`,
`brotli` and the streams over them, and HTTP content encoding wants it anyway.
`zlib-ng` against `zlib` is a measurement, not a preference.

## What is already paid for

- **The build.** BoringSSL is 405 translation units compiled by plain clang, no
  cmake and no Go, from `gen/sources.json`'s own manifest. Adding a unit is a
  line in `BORINGSSL_UNITS`.
- **The size.** `-ffunction-sections`, `-DOPENSSL_SMALL`, hidden visibility and
  `cxxshim.cc` took a TLS client from 2,608,784 bytes to 1,408,104, and a
  program that hashes from 1,551,120 to 30,944. Do not undo these; each has its
  number in `src/main.rs`.
- **No C++ standard library.** BoringSSL is C++ and costs none, because
  `cxxshim.cc` answers the two symbols it needs. If a new dependency drags
  libstdc++ back in, that is 24,792 bytes and 21.6 microseconds on every binary
  and the reason `runtime/personality.c` exists.

## Traps

**A helper answering its receiver must take a reference.** `ts_crypto_random_fill`
returns the array it filled, and without `ts_array_dup` the caller's release
frees what the caller still holds: a corrupted length, then a heap abort.

**BoringSSL is not instrumented under `--sanitize`, and neither is `cxxshim.cc`.**
An instrumented object that is not bitcode collides with the LTO object over
ASan's module-constructor comdat, and every program reaching C++ fails to link
with "defined in discarded section". If a new C++ unit appears, it goes on the
same footing.

**A digest name this runtime does not implement throws.** BoringSSL has no
SHA-3 and no BLAKE2, and node does. `examples/conformance/crypto.ts` tests a
name neither engine knows, on purpose; adding one node has and this does not is
a divergence rather than a gap.

**`--fips-module` keeps BoringSSL's module contiguous** and costs about 1.5 MB.
It is not a validated build and does not claim to be; it is the shape a build
that goes on to BoringSSL's own delocate step needs.

**The compiler carries its runtime inside it.** `build.rs` packs what a compile
reaches for and `runtime_dir()` unpacks it into the cache. A new file under
`runtime/` is picked up automatically; a new *kind* of file needs its extension
in `build.rs`'s filter, or it will be missing on every machine but this one.
