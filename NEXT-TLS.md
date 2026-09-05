# TLS, crypto and Web Crypto: what wolfSSL costs, and what to use instead

**wolfSSL is refused on its licence, before any of the rest matters.** The
finding is in section 1 and it decides the question. Sections 2 onward are
what to build instead, because the surface still has to be covered.

Everything measured on Linux x86-64, clang 22.1.8, 32 cores. Every size is a
stripped binary that completed a real TLS 1.3 handshake against a public host
and read an HTTP response back, so the certificate verifier is in the number
rather than dead-stripped out of it.

## 1. The licence, which ends it

Read from a clone at `0827c4bc`, dated 2026-08-31, not from a summary.

- `LICENSING` is GPLv3. The only exception is a fixed list of named projects
  (MariaDB, OpenVPN, Fetchmail, SWUpdate, RPCS3, VDE, U-Boot from Cisco) that
  may elect GPLv2 instead. It is a version downgrade for those projects, not a
  linking exception, and this one is not on the list.
- `COPYING` is the unmodified GPLv3 text, 674 lines.
- Every source file says "either version 3 of the License, or (at your option)
  any later version." Checked in `src/tls.c`, `wolfcrypt/src/aes.c`,
  `wolfcrypt/src/sha256.c` and `wolfssl/ssl.h`.
- There is no linking exception anywhere in the tree. `grep -riE "exception"` over
  `LICENSING`, `COPYING` and `README` finds the named-project list and nothing
  else.

What that means here is worse than it would be for an application, and the
reason is what this project *is*. tsllvm links `libtsruntime.a` into every
binary it compiles. Vendoring wolfSSL into that archive puts GPLv3 code into
**the output of the compiler**, so every program any user compiles would be a
combined work distributable only under GPLv3, with source. The compiler itself
would be unaffected, which is exactly the trap: the cost lands on users who
never chose it.

This is the problem the GCC Runtime Library Exception exists to solve, and
wolfSSL ships no equivalent. The alternative wolfSSL offers is a commercial
licence, which is a purchase rather than a design decision.

**Rejected.** No performance number was taken, because none would change it.

## 2. What exists today

`crates/tsllvm/src/api/crypto.rs` is sixteen lines and every member is `Lower::Todo`:

```
randomUUID, randomBytes, createHash, timingSafeEqual
```

So a program can do none of it. It compiles to an error naming the member,
which is the contract working, but the surface is empty. There is no `node:tls`
file, no `node:https`, and no `crypto.subtle` anywhere in `crates/tsllvm/src/api/`.
`NEXT-HTTP.md` already says so in as many words: "There is no TLS anywhere in
the tree", and names it as larger than the HTTP client it blocks.

One correction while here: that file's own docstring says OpenSSL "adds 4.55 MB
for one `SSL_CTX_new`". Built static from `openssl-3.6.3` and measured, it is
**6,892,224 bytes stripped**. The note understates it by 2.3 MB.

## 3. The surface, in four parts

### node `crypto`

Hashes, HMAC, random, cipher, sign and verify, PBKDF2,
scrypt, HKDF, key objects. Every candidate below covers the primitives. What
none of them hands over is node's *shape*: `createHash` returning an updatable
stream object, `KeyObject`, and the `crypto.createCipheriv` family's streaming
contract. That is this project's work regardless of the provider.

### node `tls`

`connect`, `createServer`, `TLSSocket`, SNI, ALPN, session
resumption, peer certificate inspection. Covered by every candidate, with
session resumption and client certificates the usual gaps in a minimal
configuration.

### node `https`

Entirely a composition of `tls` and the existing `http`, and
so is `fetch`. Nothing here is a TLS feature; it is the transport swap
`NEXT-HTTP.md`'s client half already needs.

### Web Crypto (`crypto.subtle`)

The one with real gaps, and for two reasons
that are its own rather than a provider's.

Its *shape* is promise-based over `ArrayBuffer` and `CryptoKey`, none of which
maps onto a C API without a layer. This project is better placed than most for
that: `Promise` and `ArrayBuffer` are built and `Await<T>` is a type, so
`subtle.digest` is an ordinary member returning a promise.

Its *algorithm set* is where the providers differ. `deriveBits` with PBKDF2 and
HKDF, `AES-GCM`/`AES-CBC`/`AES-CTR`, `RSA-OAEP`, `RSASSA-PKCS1-v1_5`, `RSA-PSS`,
`ECDSA`, `ECDH`, `Ed25519` and `X25519` are the required set. mbedTLS and
OpenSSL cover all of it. **rustls does not cover any of it**, and that is a
category point rather than a criticism: rustls is a TLS protocol implementation,
not a crypto library. Its provider (`ring` or `aws-lc-rs`) exposes only what the
handshake needs, so Web Crypto over rustls means reaching past rustls to the
provider and finding, in `ring`'s case, that RSA-OAEP and AES-CBC are not there.

Read out of `ring-0.17.14`'s own source rather than assumed: its AEAD exposes
`AES_128_GCM`, `AES_256_GCM` and ChaCha20-Poly1305 and no CBC or CTR at all,
and its `rsa` module is signing and verification with PKCS1 and PSS padding,
with no OAEP anywhere in the crate. Web Crypto requires all four of those.

That asymmetry matters more than the size numbers below.

## 4. The alternatives, weighed

Licences read from each project's own files.

| | licence | size, measured | build |
| --- | --- | --- | --- |
| mbedTLS 3.6.7 | `Apache-2.0 OR GPL-2.0-or-later`, elect Apache | **510,528** | plain clang, 109 units, no cmake |
| rustls 0.23 + ring | `Apache-2.0 OR ISC OR MIT` | 1,561,496 | `cargo build`, 12 s |
| rustls, no embedded roots | same | 1,491,864 | same |
| OpenSSL 3.6.3 | Apache-2.0 | 6,892,224 | perl `Configure` + make |
| BoringSSL | Apache-2.0 | not measured | **needs Go and cmake; neither installed** |
| aws-lc-rs | Apache-2.0 / ISC | not measured | **needs cmake; not installed** |

The rustls figure carries the Mozilla root store, which mbedTLS reads from the
system instead. Isolated by rebuilding with an empty store, those roots are
**69,632 bytes**, so like for like it is 1,491,864 against 510,528: rustls is
**2.92 times larger**. A further 254 KB of the rustls binary is Rust's panic
backtrace machinery, `gimli` and `addr2line` symbolising a backtrace nothing
prints; removing it needs `-Zbuild-std=panic_immediate_abort`, which is
nightly, so it is a real cost rather than a rounding error.

**rustls has the strongest prior argument and it has to be answered properly,
because this project is Rust and a library with no C build step is a genuine
advantage.** It was built and run, not reasoned about: a `staticlib` crate with
a C entry point, linked into a plain C `main`, handshaking against a real host.
It works, it took 12 seconds to build, and it needed no cmake, no Go, no perl
and no configure script. That is the case for it and it is a good one.

It loses on three things, in order of weight.

1. It is the wrong layer for three quarters of the surface. `node:crypto`
   and `crypto.subtle` are most of the work here, and rustls implements
   neither. Reaching past it to `ring` gives a set chosen for TLS handshakes,
   missing RSA-OAEP, AES-CBC and AES-CTR, which section 3 sources. Choosing
   rustls means choosing a second library for crypto, and then the C build step
   is back.
2. The runtime is C, and that is the artifact that ships. The *compiler* is
   Rust; `libtsruntime.a` is not, and it is what goes into every user binary.
   A Rust `staticlib` in it means either `cargo` at the user's compile time or
   a prebuilt archive per target, where mbedTLS compiles from source with the
   same clang invocation, the same flags and the same object cache as the other
   36 units. `runtime_objects` already does exactly that work.
3. It is 2.92 times the size, on a project whose hello world is 17,824 bytes.

**OpenSSL** loses on size (13.5 times mbedTLS), on its provider graph
self-registering and defeating the linker's dead stripping, and on a build
nobody wants to vendor. Its licence is fine.

**BoringSSL** loses before size: it needs Go and cmake, neither of which is on
this machine, it publishes no releases to pin, and it is far more code than the
slice needs. **aws-lc-rs** loses on the cmake requirement for the same reason.
Both are otherwise permissively licensed and would be defensible in a project
that already had those tools.

**Recommendation: vendor mbedTLS 3.6 LTS under Apache-2.0.** It is the smallest
measured, it covers all four parts of the surface including Web Crypto's
algorithm set, it is the only candidate that builds with nothing but the clang
the runtime already uses, and its licence dual is Apache-or-GPL, which is a free
choice rather than wolfSSL's Apache-or-pay.

### What the neighbours chose, and why it is the same split

Two comparable projects were read rather than guessed at.

- **scriptc** vendors mbedTLS 3.6.7 under Apache-2.0, and its runtime is C. Its
  design note in `scr_tls.c` rejects BoringSSL for "no releases/versioning to
  pin, a CMake+Go build, and an order of magnitude more code than the slice
  needs", which is the same finding reached here independently. It also pins
  the **3.6 LTS line specifically**, because 4.x moved the crypto core out into
  a separate TF-PSA-Crypto repository and stopped being self-contained. That is
  worth taking: a clone of mbedTLS `main` here is 4.2.0, has no Makefile at
  all, and needs cmake and a Python framework submodule.
- **perry** uses rustls, with `ring`, `webpki-roots` and `tokio-rustls`, and its
  runtime is Rust.

The choice follows the language of the runtime, not preference. tsllvm's
runtime is C, which puts it with scriptc.

## 5. Build integration

mbedTLS is C, which is the one thing that makes this cheap, and it is worth
saying plainly against question 1: **C is not C++, so this does not put back
what `runtime/personality.c` just removed.** It adds no personality reference,
no `terminate` handler and no demangler. It is 109 more translation units of
exactly the kind the runtime already has.

Concretely:

- `include/` and `library/` vendored under `runtime/vendor/mbedtls/`, with the
  LICENSE beside them and an entry in `runtime/vendor/NOTICE`. Tests, docs,
  programs and cmake machinery are not vendored.
- The stock `mbedtls_config.h` compiles every `library/*.c` standalone. This
  was verified: **109 units, 0 failures**, with `-std=c11 -O3 -flto` and no
  configuration step of any kind.
- A `VENDOR_UNITS` entry per unit, taking `vendor_flags`, which is this
  project's set with the warnings removed. That is already how picohttpparser
  is built.
- `runtime/tls.c` for the surface, `crates/tsllvm/src/rt/tls.c`'s table beside it, and
  `crates/tsllvm/src/api/tls.rs`, `crates/tsllvm/src/api/https.rs` and the `crypto.subtle` half of
  `crates/tsllvm/src/api/crypto.rs`. `MODULES` gains `node:tls` and `node:https`.
- The archive granularity already in `runtime_objects` is what keeps a
  TLS-free program from paying: the linker pulls an archive member only when
  something still needs it, which is why a hello world contains no URL parser
  today.

**Cross compilation** is not a constraint here, because nothing cross compiles
today: `runtime/tests/linux/run.sh` moves the emitted IR into a container and
compiles it there, and `clang()` takes no target. Vendored C follows wherever
clang goes, which is the position scriptc pays for with per-target archives and
this project does not yet have to.

**The object cache** is the thing to watch. `object_cache` hashes every source
and header under `runtime/`, so adding 197 MB of upstream tree would rehash it
on every build. Vendoring `include/` and `library/` only, which is what scriptc
does, keeps that to roughly 8 MB.

## 6. What is rejected, and the reason it lost

- wolfSSL: GPLv3 with no linking exception, and this compiler links its
  runtime into user output. Cost: every compiled program becomes GPLv3.
- OpenSSL: 6,892,224 bytes stripped for one `SSL_CTX_new`, 13.5 times
  mbedTLS, plus a provider graph that self-registers and defeats dead
  stripping.
- BoringSSL: requires Go and cmake, neither installed, and there are no pinnable
  releases.
- aws-lc-rs: requires cmake, which is not installed.
- rustls: 2.92 times mbedTLS like for like, implements none of
  `node:crypto` or `crypto.subtle`, and puts a Rust artifact inside a C archive
  that ships in every user binary. Genuinely the best answer for a Rust
  runtime, which this one is not.
- mbedTLS 4.x: not self-contained, because the crypto core moved to
  TF-PSA-Crypto, and the tree needs cmake and a Python framework submodule.
  The 3.6 LTS line is what a vendored tree wants.
