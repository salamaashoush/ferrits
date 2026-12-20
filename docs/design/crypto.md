# Crypto, TLS and compression

`node:crypto`, `crypto.subtle`, `node:tls`, `node:https` and `node:zlib` are
three vendored C libraries and the surface over them: BoringSSL for the
primitives and the record layer, zlib-ng for deflate and its framings, and
nghttp2 for the HTTP/2 that `node:http2` speaks over TLS. Every one is compiled
from source by the clang that compiles the rest of `runtime/`, with no cmake,
no Go and no configure step, and every one is an archive the linker takes a
member at a time, so a program pays for the algorithms it names and nothing
else. The design decision that runs through all of it is that the primitive is
not where the time goes: every engine runs the same instructions for a SHA-256
block, and what separates them is the object built around each call. So the
algorithm is written out at the call and read there, no context is allocated
for a one-shot, and the dispatch a JIT does at run time is a decision this
compiler makes once.

## The libraries, and why each one

**wolfSSL was refused on its licence before any measurement was taken.** Read
from a clone at `0827c4bc`, dated 2026-08-31: `LICENSING` is GPLv3. Its only
exception is a fixed list of named projects (MariaDB, OpenVPN, Fetchmail,
SWUpdate, RPCS3, VDE, U-Boot from Cisco) allowed to elect GPLv2 instead. That
is a version downgrade for those projects and not a linking exception. Every
source file says "either version 3 of the License, or (at your option) any
later version", checked in `src/tls.c`, `wolfcrypt/src/aes.c`,
`wolfcrypt/src/sha256.c` and `wolfssl/ssl.h`, and a `grep -riE "exception"`
over `LICENSING`, `COPYING` and `README` finds the named-project list and
nothing else. What that means here is worse than it would be for an
application, because of what this project is: the runtime is linked into every
binary this compiler writes, so GPLv3 code in it puts GPLv3 code into the
*output* of the compiler, and every program any user compiles becomes a
combined work distributable only under GPLv3 with source. The compiler itself
would be unaffected, which is the trap: the cost lands on users who never chose
it. This is the problem the GCC Runtime Library Exception exists to solve and
wolfSSL ships no equivalent; its alternative is a commercial licence, which is
a purchase rather than a design decision.

**The candidates were then measured for size**, each as a stripped static
binary that completed a TLS 1.3 handshake against a public host and read an
HTTP response back, so the certificate verifier is in the number rather than
dead-stripped out. Linux x86-64, clang 22.1.8:

    mbedTLS 3.6.7               510,528    Apache-2.0 or GPL-2.0-or-later; plain clang, 109 units
    rustls 0.23 + ring        1,561,496    Apache-2.0 or ISC or MIT; cargo build, 12 s
    rustls, no embedded roots 1,491,864    the same, Mozilla's roots removed
    OpenSSL 3.6.3             6,892,224    Apache-2.0; perl Configure and make

Like for like, rustls is 2.92 times mbedTLS; the 69,632 bytes between its two
rows are Mozilla's root store, which mbedTLS reads from the system instead, and
a further 254 KB of it is Rust's panic backtrace machinery symbolising a
backtrace nothing prints, removable only under nightly's
`-Zbuild-std=panic_immediate_abort`. rustls had the strongest prior argument,
this compiler being Rust, and it was built and run rather than reasoned about:
a `staticlib` with a C entry point linked into a plain C `main`, handshaking
against a real host, twelve seconds to build and no cmake, Go, perl or
configure script. It lost on three things. It is the wrong layer for three
quarters of the surface: rustls is a TLS protocol implementation and not a
crypto library, and its provider exposes what a handshake needs. Read out of
`ring-0.17.14`'s own source, the AEADs are AES-GCM and ChaCha20-Poly1305 with
no CBC and no CTR, and the `rsa` module is PKCS1 and PSS signing with no OAEP
anywhere in the crate, where Web Crypto requires all four. The runtime is C
and it is the artifact that ships, so a Rust `staticlib` inside it means either
`cargo` at the user's compile time or a prebuilt archive per target, where a C
library compiles from source with the same clang invocation, flags and object
cache as every other unit. And it is 2.92 times the size on a project whose
hello world is 17,824 bytes. OpenSSL lost on 13.5 times mbedTLS's size, on a
provider graph that self-registers and defeats dead stripping, and on a build
nobody wants to vendor; the 4.55 MB an earlier note gave for one `SSL_CTX_new`
was 2.3 MB optimistic. mbedTLS 4.x lost to its own 3.6 LTS line because the
crypto core moved out into TF-PSA-Crypto and the tree needs cmake and a Python
framework submodule. BoringSSL and aws-lc-rs were set aside at this stage on
their build requirements, Go and cmake, neither of which was installed.

**mbedTLS was therefore the first choice, and it lost to a second measurement.**
Speed, in C on one harness on the same machine, digests and GCM tags identical
across all four (`runtime/vendor/NOTICE`):

                      SHA-256 2M x 64B   SHA-256 bulk   AES-256-GCM
    BoringSSL                   105 ms     2573 MB/s     27115 MB/s
    OpenSSL 3.6.3               347 ms     2591 MB/s     26799 MB/s
    libsodium 1.0.22            451 ms      579 MB/s      2833 MB/s
    mbedTLS 3.6.7               427 ms      596 MB/s       586 MB/s

mbedTLS is a quarter the size and 4.3x behind on hashing and 46x behind on
AES-GCM, because it has no x86 SHA-NI path at all and its GCM does one
sixteen-byte block per call where the other two interleave eight. Neither is a
configuration mistake and no flag fixes either. libsodium has no SHA-NI and no
TLS. OpenSSL matches BoringSSL on bulk work and is 3.3x slower on small
digests, which is the case that matters below, and is 6.8 MB.

**What made BoringSSL vendorable was reading its tree rather than its build
instructions.** `gen/` already holds the assembly and the error tables its own
build would generate, and `gen/sources.json` lists the files for the `bcm`,
`crypto` and `ssl` targets; that manifest is copied in beside the sources so
the next update regenerates `BORINGSSL_UNITS` in
`crates/ferrits/src/runtime/units.rs` rather than curating it. The result is 282
C++ translation units and 123 assembly files, 405 in all, compiled by plain
clang with no cmake, Go or perl. Every assembly file guards itself by
architecture and object format, so all 123 are compiled on every platform and
the ones that do not apply produce an empty object. The tree is pinned at
`f341ba401f765c8e4b5194e785352d8eea92ba20` (31 August 2026), Apache-2.0 with
some OpenSSL-licensed legacy, the text beside the sources under
`runtime/vendor/boringssl/`.

**It is C++ and it puts no C++ standard library back on the link line.**
`runtime/personality.c` took libstdc++ off it (see
[the C++ standard library](libcxx.md)), and a TLS stack written in C++ is the
obvious way to undo that. Built `-fno-exceptions -fno-rtti`, BoringSSL reaches
for nothing in the standard library by name. What is left is three symbols the
compiler emits calls to on its own, and `runtime/cxxshim.cc` defines them. The
sized `operator delete` every destructor path calls.
`std::__throw_out_of_range_fmt`, which is what libstdc++'s headers compile a
bounds-checked container access into. And `std::__throw_bad_optional_access`,
which the SSL layer reaches when it reads a `std::optional` the handshake
filled and an unoptimised build keeps the check the optimiser would have
folded. The second is weak, because `ada` is C++ that does use the standard
library, so a program that touches a URL links libstdc++ and brings the real
one, and a strong definition was a duplicate symbol that stopped every URL
program linking. The third is strong, and has to be: a weak definition in an
archive member does not cause that member to be linked, so a weak
`__throw_bad_optional_access` in `cxxshim.cc.o` would be found only by a
program that had pulled the object in for something else, which under
`--sanitize` was no program at all. Strong is safe because `libstdc++.a` on
this platform has no `__throw_bad_optional_access`, which is why the reference
was undefined rather than resolved. Measured: a working TLS client is
1,486,424 bytes with libstdc++ statically linked and 1,408,104 with the shim,
and carries no `__cxa_*` symbol.

BoringSSL and `cxxshim.cc` are not instrumented under `--sanitize`, and a new
C++ unit goes on the same footing. Instrumenting puts an ASan module
constructor in each of 405 translation units, and with per-function sections
the linker discards the `.text.asan.module_ctor` section and keeps the
`.init_array` reference to it, so every program that reaches C++ fails to link
with "defined in discarded section". What that gate is for is this project's
own memory operations, and sanitised code calling uninstrumented code is
ordinary; what is lost is coverage of a library the gate never claimed.

## What a program pays, flag by flag and family by family

Every flag in `bssl_flags` was measured against a working TLS client, from the
2,608,784 bytes a stock cmake `Release` build produces down to 1,408,104
(`crates/ferrits/src/runtime/units.rs`, where each number is written beside its
flag):

- `-ffunction-sections -fdata-sections` is most of the story, and on a program
  that only hashes it is 1,551,120 bytes to 30,944. Without it `bcm.cc.o`, the
  module holding every primitive, is one 740 KB translation unit the linker
  must take whole for a single `SHA256`.
- `-DOPENSSL_SMALL` drops the P-256 and curve25519 precomputed tables, 204,800
  bytes, and costs nothing symmetric: AES-GCM measured 27,027 MB/s against
  26,771 without it, and SHA-256 2,605 against 2,579.
- `-fvisibility=hidden` and `-DNDEBUG` are what BoringSSL's own build passes,
  and leaving them out cost 24,584 bytes on the same program.
- `-flto` is deliberately absent even when the rest of the build has it. It is
  worth 4,112 bytes on a hashing program and costs 176,152 on one that opens a
  connection, because inlining across the protocol code grows it faster than
  dead stripping shrinks it.

A hello world is still 17,824 bytes, because the linker takes archive members
and `bcm.cc.o` is no longer one of them. `--fips-module` gives the per-function
sections back: a FIPS module is validated as one contiguous image, so a build
that goes on to BoringSSL's own delocate step needs the linker unable to take
it apart. It pays about 1.5 MB for that and is not a validated build on its
own.

**One entry point per algorithm family, not one dispatcher.** A switch on which
algorithm a call is, is a branch the linker cannot resolve, so a single
dispatcher makes every algorithm reachable from every call. One arm of such a
switch reached `EVP_parse_public_key`, which walks every key method BoringSSL
has, and an AES-GCM program that did nothing but an encrypt and a raw import
linked ML-KEM and ML-DSA at 929,512 bytes; split into `ts_subtle_aes`,
`ts_subtle_rsa_cipher`, `ts_subtle_hmac_sign` and the rest of
`crates/ferrits/src/rt/subtle.rs`, it links 229,448. The algorithm is written
out at every call, so the choice belongs where the rest of the compile-time
decisions are, and each entry pulls in exactly its own. `runtime/subtle.c`
keeps the same rule inside itself, one `run` function per entry point rather
than one switch over all of them.

**Splitting the key generators by family saves nothing, and is kept anyway.**
An Ed25519 program is 778,096 bytes and an RSA one 778,288, against 61,320 for
a program whose only key is a secret one. What costs is `EVP_PKEY` at all:
constructing one goes through the method table, and that table names every key
method BoringSSL has, which is the mechanism above arriving by another door.
The generators are still one per family because the algorithm belongs where
every other algorithm choice here is made, but the 717 KB does not come back
without an Ed25519 key that is 32 bytes rather than an `EVP_PKEY`, and then it
is not the key the other API hands out.

## The boundary is the design point

Every engine runs the same instructions underneath. Measured in C on this
machine, BoringSSL, OpenSSL and eighty lines of hand-written SHA-NI all hash a
megabyte at about 2,590 MB/s, within 0.2% of each other, because `sha256rnds2`
sets the number and SHA-256 on one stream is serial. Nobody beats node and bun
by a large factor on a bulk primitive. Where the room is, measured against the
engines' own best APIs:

    2M x 64-byte digests    node 1,176 ms   bun 345 ms      BoringSSL from C 105 ms
    AES-256-GCM, 1 MB       node 8,255 MB/s bun 11,015      BoringSSL from C 27,115

bun ships BoringSSL and still loses 3.3x on small digests and 2.5x on GCM to
its own library. That gap is the JavaScript boundary: an object per operation,
a Buffer around the answer, a dispatch through a provider table. It is the
whole of what there is to win, and the rule for everything in `runtime/crypto.c`
follows from it: no context allocated per call, no Buffer built that nobody
reads, and the one-shot BoringSSL entry point wherever one exists.
`crypto.hash` is that rule applied once: `ts_crypto_hash_*` runs `EVP_Digest`
into a stack buffer and the only heap object is the answer, and
`benchmarks/crypto/hash.ts` (two million 64-byte digests, warmed) measures it
at 155 ms against node's 329 and bun's 366.

**The streaming half is one struct under two types.** `createHash` and
`createHmac` answer a `TsHash` holding an `EVP_MD_CTX` or an `HMAC_CTX`, with
one `update`, one `digest` and one counting pair over both. They are two types,
`Hash` and `Hmac`, because node gives `copy` to a digest and not to a keyed
one, and declaring them apart is what makes writing `hmac.copy()` an error
naming it. `digest` finalises: node keeps the object and throws on the next
use rather than answering the same bytes again, a program can see the
difference, so the freed context is the flag. `digest()` answers a `Buffer`
and `digest(enc)` its spelling in hex, base64 or base64url; node's other
spellings are refused by name, being either raw bytes under an encoding name
or a decode of a digest as text, neither of which is a string this runtime can
hold faithfully. `update` takes a string, hashed as UTF-8, or a typed array,
and no second encoding argument: that is a second spelling of the same bytes
and writing one is an error rather than an argument accepted and ignored.

**`createHash(a).update(b).digest()` written as one expression never builds
the object.** The chain is what most code writes, and its two intermediates
are anonymous, so nothing can observe them and reducing the chain cannot
change what the program sees. `Builder::one_shot_digest` in
`crates/ferrits/src/build/lower/crypto.rs` reads the whole chain *before the
receiver is lowered*, because lowering the receiver is what allocates the
context the reduction exists to avoid, and emits the `EVP_Digest` one-shot
instead. It fires when the chain is `createHash(alg).update(data).digest()` or
`.digest("hex")` with the encoding written as a literal; only hex has a
one-shot of its own, base64 being the digest followed by the encoder, and a
computed encoding would need a branch here, which is the context path again,
so those build the object and run the ordinary members. Two million 64-byte
digests through the chain are 153 ms against node's 713, measured on this
machine when the reduction landed. That reduction, and not the primitive, is
the 3.4x between node and C.

Two invariants hold the streaming half together. A helper answering its
receiver takes a reference: `ts_hash_update` and `ts_crypto_random_fill` both
answer what they were given, and without the dup the caller's release frees
what the caller still holds. And a digest name BoringSSL lacks is not
approximated: `createHash` and `hash` take `sha256`, `sha512`, `sha384`,
`sha224`, `sha1` and `md5`, and the hyphenated `sha-256`, `sha-512`, `sha-384`
and `sha-1`, and anything else throws `Digest method not supported: <name>`,
which is node's own message for a name its OpenSSL does not know. Node has
SHA-3 and BLAKE2 and BoringSSL does not, so a program writing `sha3-256`
throws here and runs there; adding either under a different algorithm would
be a divergence rather than a gap, and `tests/conformance/crypto.ts` tests a
name neither engine knows on purpose.

**The rest of `node:crypto`'s own shapes** follow the same rules.
`createCipheriv` and `createDecipheriv` are one `EVP_CIPHER_CTX` under two
types, `Cipher` and `Decipher`, for the reason `Hash` and `Hmac` are: a tag is
produced by one and given to the other, so `getAuthTag` on a decipher is an
error naming it rather than a state the runtime refuses at run time. The nine
names are `aes-{128,192,256}-{gcm,cbc,ctr}`, the key and the iv are bytes
(node also reads a string as latin1, a spelling this runtime does not hold),
`setAAD` goes in before any plaintext, `getAuthTag` is answered only after
`final` because the tag authenticates the whole message, and an unknown cipher
throws `Unknown cipher: <name>`. `pbkdf2Sync` is `subtle.deriveBits` without
the promise or the key object, and takes a string password where the other
takes bytes, which is node's own split. `randomInt` draws by rejection above
the largest multiple of the range that fits, because a modulus of a random
word gives the low values one extra draw each whenever the range does not
divide it, a bias a program cannot see or correct for. `randomInt(max)` is the
one-argument form and is `randomInt(0, max)`, which no positional default can
express because the argument left off is the first. `randomBytes` and
`randomUUID` draw from `RAND_bytes`, which is the kernel behind a per-thread
buffered generator with nothing to seed, and the UUID is formatted by a table
lookup rather than `snprintf`, which was 300 of the 340 nanoseconds a UUID
used to cost elsewhere in this runtime. `getRandomValues` fills what it is
given and answers the same array, and keeps the specification's 65,536-byte
cap because throwing past it is observable. `timingSafeEqual` throws when the
lengths differ rather than answering false, as node does, because a length is
not a secret and a mismatch there is a bug.

## Web Crypto: the algorithm is read at the call, and every operation goes to the pool

`crypto.subtle` is thirteen algorithms, which is WebCrypto's whole list: AES-GCM,
AES-CBC, AES-CTR, HMAC, HKDF, PBKDF2, RSA-OAEP, RSASSA-PKCS1-v1_5, RSA-PSS,
ECDSA, ECDH, Ed25519 and X25519, with AES-KW beside them as the wrapping
algorithm that neither `encrypt` nor `decrypt` reaches. Keys import and export
as `raw`, `spki` and `pkcs8`; `jwk` is refused by name. `CryptoKey` is a
builtin type, one `ty::BUILTINS` row, and the twelve members of
`crates/ferrits/src/api/crypto.rs`'s `"crypto.subtle"` block are each
`Lower::Custom` into `crates/ferrits/src/build/lower/subtle.rs`.
`tests/conformance/subtle.ts` holds them against node byte for byte, from fixed
keys and fixed inputs, with a generated key checked by its round trip.

**The algorithm arrives as its name.** WebCrypto spells an algorithm as a string
or as an object whose fields depend on which algorithm it is, `{ name:
"AES-GCM", iv }`, `{ name: "PBKDF2", salt, iterations, hash }`, `{ name:
"ECDSA", hash }`, and there is no type for that. There does not need to be one:
every program writes the name down, so `read_alg` reads it where it is
written and what crosses to the runtime is the parameters that name uses, in
fixed positions, so nothing in `runtime/subtle.c` parses an options bag. A
field the algorithm has no use for is refused rather than ignored, which is
what stops `{ name: "AES-CBC", tagLength: 128 }` compiling into a mode that
has no tag, and a computed name is refused with the reason: what an algorithm
needs beside its name is a different set per algorithm. The table's `from`
rules do the type half of the same reading: `cipher_ty` answers only for the
four algorithms that encrypt, `signs` for the five that sign, `derives` for
the four that derive, and `generate_ty` answers one `CryptoKey` or a
`CryptoKeyPair` record depending on the name.

**Which algorithms are a run of bytes is one predicate.** `crypto::is_secret`
names AES-CBC, AES-CTR, AES-GCM, AES-KW, HKDF, HMAC and PBKDF2, and it decides
three things at once: what `generateKey` answers, which import the lowering
emits, and which half of an unwrap runs. Those were three lists, and a name in
two of the three was answered as a key pair by the checker and as one key by
the runtime; the program then released a record's two pointers out of a single
key and segfaulted where the key was dropped, several statements after the
call that was wrong. A new algorithm goes in that one predicate.

**Every operation answers a promise that settles in a later turn.** Node and bun
both run these on a threadpool, so a `.then` on a digest lands after the
microtask queue has drained, and a program that interleaves the two can see it;
settling here and now would print in the wrong order. So each call is a
`TsWork` submitted through `tsi_loop_submit` exactly as `node:fs/promises` is,
every helper in `crates/ferrits/src/rt/subtle.rs` carries `Flag::LOOP`, and
`subtle.c` is a loop unit. It also happens to be right for the operations that
are slow: an RSA-2048 key pair is about a hundred milliseconds, and it is the
loop thread that would otherwise have held still for it. The pool's rule shapes
the file: `run` executes off the loop thread and may not touch a counted value,
so every input is copied into plain bytes before submission and every counted
answer is built in `done`, on the loop. None of these helpers throws. WebCrypto
reports every failure as a rejection, including an algorithm it does not know,
so a `try` around one would never take anything and the unwind edge would be
dead code; the helpers are `NOUNWIND`. Each `run` clears BoringSSL's error
queue on the way out, because the queue is per thread and a pool thread that
keeps one poisons the next operation that looks. The ordering at the bottom of
`tests/conformance/subtle.ts` is the whole point of this design, pinned.

**A key is one struct under two surfaces.** node's `KeyObject` is a second `Ty`
over the same `TsCryptoKey` rather than a second key: a key is an `EVP_PKEY` or
a run of bytes whichever API produced it, the way `Hash` and `Hmac` share one
struct. What differs is the surface and the names the two APIs give an
algorithm, `ed25519` under `generateKeyPairSync` against the `Ed25519` a
`CryptoKey.algorithmName` answers, and `rsa` under `asymmetricKeyType` against
`RSA-OAEP`. `generateKeyPairSync` builds `rsa`, `ec`, `ed25519` and `x25519`,
the four families BoringSSL has, and needs the type written out because it
decides which generator the program links; `createSecretKey` wraps bytes;
`createPrivateKey` and `createPublicKey` read PEM given as a string or its
bytes, PKCS#8 and SPKI and the per-family PKCS#1 and SEC 1, a public key out
of a private one or a certificate too, and what no decoder reads is node's
OpenSSL 3 `ERR_OSSL_UNSUPPORTED` in its words. The PEM is decoded beside the
export for the reason the export encodes there, BoringSSL's BIO layer being a
stream abstraction for a search and a base64. node's `{ key, format, type,
passphrase }` form is refused by name. The key answers `type`, `asymmetricKeyType`, `symmetricKeySize`, `equals` and
`export`. The public half of a pair is a key of its own rather than a second
reference to the private one, because sharing an `EVP_PKEY` would let a key of
type `public` sign, which is the whole of what the split is for.

`export` is the member worth reading twice. `format: "pem"` answers a string
and `format: "der"` a `Buffer`, so its *result type* is a question about what
the call wrote. `Ret::written_opt` reads it, the same read `written_name`
already did generalised from the algorithm's name to any option, and a format
that is not written out has nothing to read and says so. PEM is written as
base64 between two labels rather than through BoringSSL's PEM layer, which
would bring its BIO machinery for what is a base64.

**A wrap is an export and an encrypt, and an unwrap a decrypt and an import**,
which is what the specification says each is. Both halves run in one work item
rather than as two chained promises, because nothing between them is
observable and the second would otherwise queue behind whatever the first
settled in front of. AES-KW is `AES_wrap_key` and its inverse, which is not a
cipher over a message: no iv, a whole number of eight-byte blocks in, eight
bytes more out. An ECDSA signature is DER in BoringSSL and the raw `r || s`
pair, each half padded to the field width, in WebCrypto, and that conversion
is the only place `runtime/subtle.c` rewrites what the library produced.

**`CryptoKey.algorithm` is refused, and the reason is in the type system.** The
specification's `algorithm` is an object whose *fields* are a different set per
algorithm: `{ name, length }` for AES, `{ name, namedCurve }` for EC, `{ name,
modulusLength, publicExponent, hash }` for RSA, with `hash` itself an object
and `publicExponent` a `Uint8Array`. Unlike `getPeerCertificate`, whose
nineteen keys turned out to be the same on every certificate, these really are
three shapes, and a property rule cannot choose between them: `Ret::recv()`
answers `Ty::CryptoKey`, which does not say which algorithm the key is, so the
shape would have to travel in the type the way `Map<K, V>` carries its two.
That was costed rather than guessed at: `Ty::CryptoKey` is named at 13 sites
across 6 files, parameterising it takes it out of `ty::BUILTINS`, whose rows
hold a bare `Ty`, and the five exhaustive matches in `AGENTS.md` would be paid
twice because `KeyObject.asymmetricKeyType` asks the same question. All of
that to spell an object whose interesting fields are already properties:
`algorithmName`, `hashName`, `namedCurve` and `length`, one call each and no
narrowing to read them, which is surface node does not have. `usages` is the
list the call named; what an operation may be handed is checked against the
key's algorithm, which is the stronger statement.

## TLS is a transform on a socket's byte stream

A TLS socket is the handle a plain one is, with a record layer over its bytes
rather than a second kind of socket. `runtime/tls.c` is a `TsTlsOps` table of
`read`, `write`, `handshake`, `shutdown`, `release`, `pending` and
`session_ready` that the handle calls instead of `recv` and `send`, and two
handles hold one: `runtime/stream_wrap.c`'s, under every `net.Socket` and so
under `node:tls`, and `runtime/net.c`'s `TsWatch`, under `fetch`, a `WebSocket`
client and `net/promises`. A socket with no TLS holds a null there and the
branch is a load and a test. The table is held **by pointer, and `http.c`,
`net.c` and `stream_wrap.c` must not name anything in `tls.c`**: they are on
every program's path and `tls.c` reaches BoringSSL's SSL layer, which is 1.2
MB, so a reference by name would put it into every program that opened a plain
socket. `http_shut` named `ts_tlsctx_drop` for one commit and a `node:zlib`
program was 1,377,784 bytes rather than 242,808. The tables of function
pointers in `runtime/net.h` and on `TsHttp` are what keep them apart, and
`TsBodyOps` in `runtime/http.h` keeps `httpc.c` out of every server for the
same reason.

The nonblocking contract is the whole of the plumbing. `SSL_read` may need to
write and `SSL_write` may need to read, because a record is a unit and a
session ticket can arrive in the middle of either, so an operation carries
which readiness it is waiting for rather than assuming its own direction:
`TS_TLS_WANT_READ` and `TS_TLS_WANT_WRITE` map onto the poller. A server's
handshake can also stop for the program, `TS_TLS_WANT_CERT`, which waits on
nothing until `SNICallback` answers. The `close_notify` this side owes is sent
only if it can go without blocking. A shutdown that would block is dropped,
because the descriptor is about to close and a peer that misses the alert
reads an unexpected end of stream, which is what it would read if the process
had died. Waiting would mean a close that cannot finish.

The record layer has four callers and one implementation. `lib/node/tls.ts`
puts it under a stream handle with `startTls`, as a client or a server. The
socket layer's `tsi_tls_connect` is a TCP connect and a handshake chained in
C, which is what `fetch` and `wss://` open. The handler-shaped server owns its
own descriptors and readiness, so `tsi_tls_new` hands it the state and the
table and none of the socket layer around them, which is what `https.serve` is.
And `runtime/pg.c` is the client version of that call, `tsi_tls_client`:
postgres asks for TLS with one eight-byte packet before the handshake and then
speaks its own protocol underneath (see [postgres](postgres.md)).

**`node:tls` is node's own files over that handle.** `lib/node/tls.ts` is
`internal/tls/wrap.js`, `internal/tls/common.js`, `internal/tls/secure-context.js`
and `tls.js`: a `TLSSocket` is a `net.Socket` whose handle has the record layer
under its descriptor, so its bytes are decrypted before `onread` hears them
and `pipe`, `pipeline` and every `Duplex` rule are the socket's own. `new
TLSSocket(socket)` takes the plain socket's handle over; `tls.Server` is a
`net.Server` that wraps each connection, emits `secureConnection` and reports
a failed handshake as `tlsClientError`; `tls.connect` checks the chain and then
the name with `checkServerIdentity`, which is node's function ported and a
program may replace. A chain that did not verify is not a failed handshake,
because node lets it through and decides afterwards: `authorized` and
`authorizationError` are read off the verification result, `verifyError()`'s
code is OpenSSL's constant name and its message OpenSSL 3's sentence, and
`rejectUnauthorized` is what turns either into a destroyed socket.

`https` adds no protocol of its own. `node:https` is `https.js`: `http`'s
server over a `tls.Server`, and `http`'s agent connecting through
`tls.connect`, with `getName` carrying the TLS options so two requests with
different trust share no socket, and node's session cache, so a second request
to an origin resumes the first's session. A request with its own
`checkServerIdentity` is pooled apart and resumes nothing, because a resumed
session skips the check. `https.serve` is `serve` with a context, the
certificate belonging to the listener, so a handler written for one runs
unchanged under the other.

**What the handshake chooses is node's.** A server answers the name the client
asked for through `addContext` or an asynchronous `SNICallback`: the
certificate callback pauses the handshake, the program names a context, and
`SSL_set_SSL_CTX` switches to it before anything is sent. A client offers the
`session` it is handed, and hears `session` when a server sends a ticket,
which a TLS 1.3 server does after the handshake: the callback inside
`SSL_read` only records it, and the handle tells the program once the read has
returned. On a resumed session a client's `getPeerCertificate()` is empty, as
node's is, the server having sent no chain. Ticket keys are BoringSSL's own,
rotated until a program sets its 48 bytes. A context takes `minVersion` and
`maxVersion` from TLS 1 to 1.3, with node's defaults of 1.2 and 1.3. It takes
the TLS 1.2 `ciphers` list with node's default and node's tolerance of names it
does not know, and a list naming only TLS 1.3 suites raises the floor to 1.3,
as node's does. `ecdhCurve`, `honorCipherOrder`, the `secureOptions` bits
BoringSSL honours, `sessionIdContext` and `sessionTimeout` are the rest.
`tests/conformance/tls_sni_session.ts` holds all of it against node.

**The context is built from values, not from an object.** `cert`, `key`, `ca`
and the ALPN list cross into C as PEM text and a comma-separated string, so
the C side reads nothing it would have to lay out. A context carrying a
certificate is a server's and one without is a client's, which is the only
thing the two differ in, so `SecureContext` makes BoringSSL's per side and per
ALPN list the first time a socket asks and keeps it. The ALPN list is set on
the context and not on the connection, because `SSL_new` copies what the
context holds and a list set afterwards leaves the ClientHello without one. A
server picks the first of its own that the client offered, which is what
BoringSSL does with no callback installed. Anything after the leaf in `cert`
is the chain the peer needs to build a path.

**An address literal is not a name.** RFC 6066 says SNI carries a host name and
never an address, and the certificate check for a literal is against the
`iPAddress` entries rather than the DNS ones. That is a different call:
`SSL_set1_host` on `"127.0.0.1"` matches nothing, and every connection to a
literal failed verification until `X509_VERIFY_PARAM_set1_ip_asc` was the call
for that case. The name check is not optional where verification is on: without
it a chain that verifies against the roots but was issued for somebody else is
accepted, which is the whole of what a man in the middle needs.
`tls.checkServerIdentity(host, cert)` is RFC 6125 section 6.4 as node
implements it. The subject alternative names decide, and the common name is
read only where the certificate carried no DNS name at all. A leading `*.`
matches exactly one label, so `*.example.com` covers `a.example.com` and
neither `example.com` nor `a.b.example.com`. That is what stops a certificate
for `*.com` standing for the internet.

**Trust anchors are the platform's, and that is a named divergence.** Node ships
Mozilla's list inside its binary, which is 69,632 bytes in every program and a
list that goes stale between releases. `runtime/tls.c` reads the store the
platform keeps up to date, in the order every other native toolchain looks:
`/etc/ssl/certs/ca-certificates.crt`, `/etc/pki/tls/certs/ca-bundle.crt`,
`/etc/ssl/ca-bundle.pem`, `/etc/ssl/cert.pem` and
`/usr/local/share/certs/ca-root-nss.crt`, the first that exists winning. A
directory beside it, `/etc/ssl/certs` or `/etc/pki/tls/certs`, is loaded too,
so a site that drops an extra root into the directory works. So the same
certificate can verify here and not under node, or the other way round,
wherever the two lists differ, and [the contract](contract.md) lists it among
the divergences. A machine with no store at all is an error naming that rather
than a connection that trusts nothing. A program that wants an exact set passes
`ca`, which replaces the store rather than adding to it. Neither list is then
consulted and the two engines agree by construction, which is what
`tests/conformance/tls.ts` does. `tls.rootCertificates` is that store as the
PEM texts it is kept in, so a program can hand one straight back as `ca`, and
an empty array on a machine with none: the question is what is trusted and the
answer is nothing.

`getPeerCertificate()` is nineteen fields, and how it got built is the lesson
of asking what node *answers* rather than what its documentation says. It was
written off as an object whose field set varied per algorithm; read off node,
every one of the nineteen is an own key on every certificate in one order, and
only the values differ: `modulus` and `exponent` are strings for an RSA key
and undefined for an EC one, `asn1Curve` and `nistCurve` the other way round.
So one object is exact, and `lib/node/tls.ts` builds it a field at a time from
one accessor each on the stream handle. Every accessor gives its `SSL_get_peer_certificate`
reference back, since a program reading nineteen fields would otherwise leak
nineteen certificates a connection. Each value is node's spelling of OpenSSL's
printer. A name's attributes are short where OpenSSL has a short name and
dotted where it does not. `subjectaltname` is one comma-separated string of
`TYPE:value` pairs, and `infoAccess` is keyed by method and location type
joined with `" - "`, with values always arrays. `exponent` is `0x10001` with no
leading zero, `valid_from` is `Jul 29 22:10:08 2026 GMT`, fingerprints are
upper-case colon-separated hex, and `serialNumber` is upper-case hex with the
leading zero a signed integer's first byte carries. `ext_key_usage` is dotted
OIDs even where a short name exists, which is the opposite of what node does
for a name's attributes. A distinguished name carrying an attribute twice turns the
value into an array on the repeat, which is `querystring.parse`'s rule and the
same encoding under it.

## Compression: zlib-ng, and the two libraries declined

`node:zlib` is the portable half of zlib-ng, pinned at `8558c81` (31 August
2026) under the zlib licence, in `runtime/vendor/zlib-ng/`. zlib-ng over zlib
was a measurement rather than a preference: both built `-O2` by clang and run
over the same 4 MB of HTTP-shaped text on this machine, best of five, MB/s
(`runtime/vendor/NOTICE`):

                          level 1                    level 6
                   deflate    inflate   ratio  deflate    inflate  ratio
    zlib           322.9      738.8     0.164   64.2      1155.1   0.109
    zlib-ng, this 1037.7     1541.5     0.220   84.4      2537.0   0.108
    zlib-ng, SIMD  752.3     2838.1     0.220   78.4      4645.5   0.108

The middle row is what is vendored: zlib-ng's portable C, with no runtime CPU
dispatch and no per-file vector flags, which is what made it vendorable the
way BoringSSL was. It is 3.2x zlib compressing at level 1, 1.3x at level 6 and
2.2x inflating, at the same ratio at the level anything uses. The bottom row is
zlib-ng's own vector build, another 1.8x inflating for twenty more translation
units, a CPU feature table and a flag set per file, and it is *slower*
compressing at level 1 on this data, which is what its SSE2 `compare256` does
against the C one here. The `arch/x86`, `arch/arm` and `arch/power`
directories hold one header each and no code, because `inftrees.c` includes
the platform's intrinsics header whenever the compiler targets that platform,
which is not the same question as whether the vector kernels are built.

What zlib-ng does not match is zlib's ratio at level 1. Its level 1 is a
different algorithm, `deflate_quick`, aimed at throughput: it writes 0.5578 of
that prose where zlib writes 0.4164, 34% more bytes for 2.8x the speed, and bun
writes 0.5578 too. A program that writes `level: 1` and cares about the size
should write a higher one, and that is a difference from node rather than a
bug in either. The gap widens on a corpus with a very small vocabulary, where
level 6's `deflate_medium` loses most to zlib's `deflate_slow`: on 4 MB built
from fifteen repeated tokens it is 0.1208 against 0.1076, twelve percent. Real
text is about one percent. Against the engines, on 290 KB of this project's
own prose, best of five with the inflate side timed a hundred at a time:

                  level 1 deflate   level 6 deflate   inflate   ratio at 6
    ferrits            425.5 MB/s         93.8 MB/s   864 MB/s      0.3684
    node               153.6 MB/s         54.8 MB/s   629 MB/s      0.3647
    bun                395.1 MB/s         87.8 MB/s   691 MB/s      0.3684

bun's ratio is ours to four figures at every level, which is what says it ships
zlib-ng as well; node's is zlib's. The speed column is what this vendoring
bought against node and the ratio column is what it cost. That is why
`tests/conformance/zlib.ts` compares behaviour and not bytes: two compressors
producing different deflate streams at the same ratio is what a compressor is
allowed to do, so every check there is a round trip, a framing byte or a
checksum, each of which the format defines.

Vendoring it is a directory of C and three generated headers. `zconf-ng.h` is
its `.in` file unchanged, `zlib-ng.h` is its `.in` file with the one empty
symbol prefix substituted, and `zlib_name_mangling-ng.h` is empty because no
prefix is set, so there is no cmake and `VENDOR_UNITS` is the file list,
twenty-seven units.

**Eighteen names are three operations and two constants.** Node has six
algorithms (`gzip`, `gunzip`, `deflate`, `inflate`, `deflateRaw`,
`inflateRaw`) in three shapes each: `gzipSync`, `gzip` with a callback, and
`createGzip` as a stream. Underneath there are two operations and two
parameters, which framing the bytes carry and which direction the transform
goes, so that is what `runtime/zlib.c` takes, and every name in
`crates/ferrits/src/api/zlib.rs` is one of three lowerings with the constants
filled in from the member's own name. The framing is zlib's own window
encoding: 15 for zlib, 15 + 16 for gzip, -15 for raw, and 15 + 32 for the
`unzip` family, which asks the library to read either framing off the first
bytes and is inflate-only, there being no such thing as compressing to a
framing that has not been chosen. The one-shot grows its output rather than
sizing it in advance, because a ratio is not knowable and `deflateBound` is an
upper bound large enough to be worse than growing for anything that compresses
at all. The callback shapes answer a promise here, the split `fs` and
`fs/promises` already draw, and go to the threadpool because a megabyte at
level 6 is about twelve milliseconds of processor time. The streaming shape is
node's `Transform`, described under its own heading below. `crc32` takes the caller's seed so a
sum over several chunks is the same call again, and `adler32` beside it is the
other checksum zlib computes, which node does not export: the surface may
exceed node's, and a program that writes it does not run there. The options
object reads `level`, `chunkSize`, `maxOutputLength` and the three
`highWaterMark` names, on every one of the names, and nothing else: the
window, the memory level and the strategy each change the bytes, so one
accepted and ignored would be a wrong answer rather than a gap. A one-shot
reads all six because node's is the stream built and run to its end, so it
holds the stream's options to their ranges and a program writes one object for
both shapes. node's typings declare none of the marks on `ZlibOptions`, so an
object literal that writes one is refused in `tsc`'s words unless it is under
an assertion, which is what `tsc` asks as well. The object is read where the
call wrote it, through any parentheses, `as` or `satisfies` around it.
`{ level: 9 } as object` is typed `object`, which names no field, and is still
`{ level: 9 }` on the page. So the type rule asks for the fields that were
written (`Ret::written_fields`) and the lowering reads the same literal
(`infer::written_object`). Which names are options, and of which members, is
one list in `crates/ferrits/src/api/zlib.rs` that the type rule and the
lowering both ask;
the defaults and the ranges are the runtime's, read the way node's
`checkRangesOrGetDefault` reads them, so a NaN is the default and anything
else out of range is node's `ERR_OUT_OF_RANGE` in node's words. Those words
carry the number, and writing a double as JavaScript does is 16,380 bytes of
tables measured in a program that prints none, so `runtime/zlib.c` does not
name `ts_num_to_str`: a call that wrote options hands the helper its address
and a call that wrote none hands it nothing, every number it can then meet
being a default and whole.

**A failed one-shot is told apart the way node tells it.** A program that
inflates what it was sent bounds the answer and reads the error's `code`:
`ERR_BUFFER_TOO_LARGE` on a `RangeError` for an answer past `maxOutputLength`,
and for a stream the library refused a plain `Error` carrying zlib's status as
`errno` and its name as `code`, -3 and `Z_DATA_ERROR`, with zlib's own message
or node's `unexpected end of file` for input that stopped short. Both are
built in `runtime/fs.c` beside the system errors, on the same fields, and
neither goes through libuv's table.

A stream can be too long and broken at once, and which of the two node reports
is decided by how its one-shot is written: sixteen kilobytes of room a step,
the library's refusal asked about first and the bound second. Reading that way
always would cost every program the copy into zlib's window a short step
forces, so the transform runs in as few calls as its buffer allows, holds at
most one byte past the bound, and only a call that is about to fail reads the
stream a second time, into room that is thrown away, to learn the order. The
callback form goes through node's `Transform`, which writes the data without
finishing and finishes with a second write of nothing, so for input that ends
early it counts the last step's bytes before it learns the input is short; the
promise-returning names here follow that and the `Sync` names follow the
other. `tests/conformance/zlib_max_output_length.ts` holds the synchronous
half to node at every bound either side of a step and `tests/extensions/zlib.ts`
the other.

**A zlib stream is node's `Transform`, and its machine is node's own.**
`lib/node/zlib.ts` is node's `lib/zlib.js` ported to TypeScript: `ZlibBase` is a
`Transform` from `lib/node/stream.ts`, and `processCallback`, `processChunkSync`,
the option checks and every `create*` are node's, read side by side with the
original. Underneath is `ferrits:internal/zlib`, node's `binding.Zlib`: an
engine handle (`ZlibHandle`, `runtime/zlib.c`) that runs one `deflate` or
`inflate` call over a run of input into a run of output and answers how much of
each is left. The output buffer is `chunkSize` bytes, sliced where a call
stopped and replaced where one filled it, which is what decides how long each
chunk is: `tests/conformance/zlib_stream_chunks.ts` prints the lengths for
input compressed once and written down, and they are node's to the byte.

The call runs on the calling thread and its callback a turn later, by
`setImmediate`. node runs it on the pool and answers in the poll phase; what a
program can see of that is that the callback is not synchronous and lands
after the current tick and its microtasks, which the immediate keeps, and a
stream step is microseconds where a pool round trip costs more than the work.
A whole input with nothing to carry across calls, which is every one-shot
`gzipSync` and `gunzip` without a dictionary, goes through `wholeSync` and
`whole` instead: one C loop over the buffer, on the pool for the asynchronous
forms, with no stream between.

A stream the library refuses destroys itself with the error, which is node's
`zlibOnError`: `error` and `close` a tick later and neither `finish` nor
`end`, with `Z_DATA_ERROR` or `Z_BUF_ERROR` as the `code`. A read that is
waiting rejects after those two events and not before, because node's
iterator learns of a destroyed stream from them, so a `close` listener runs
ahead of the `catch` around a `for await`. Leaving such a loop early destroys
the stream, and a `write` after `end` does too, with
`ERR_STREAM_WRITE_AFTER_END`. `tests/conformance/zlib_stream_events.ts` holds
each of those orders to node and `tests/leaks/zlib_stream.ts` each way out to
a flat count.

A compressor's chunks are not compared: zlib-ng and zlib cut them
differently, so what is checked of a deflater is the order of its events and
that its bytes inflate to what went in. Nor is anything timed against the
loop, a step's callback landing ahead of an immediate being a race in node as
well. `params`, `reset` and `flush` are node's, over the engine's own.

A gzip stream is every member it holds: after one ends, a byte that is not a
zero starts another and zeroes are padding, which is node's binding's rule and
is why two members joined end to end inflate to both and a member followed by
anything else is `incorrect header check`. The length a gzip trailer carries
sizes the first allocation, and it is held to what deflate can expand to, 1032
to 1, because it is whatever the sender wrote: twenty bytes claiming four
gigabytes are read as twenty bytes.

Two neighbours use the same library through the same rule that keeps `tls.c`
out of `net.c`. `CompressionStream` and `DecompressionStream` are built over
it, and `runtime/stream.c` names nothing in `runtime/zlib.c`: a transform
whose steps are three function pointers is what keeps 150 KB of zlib off every
program that touches a stream (see [the Web platform](web.md)). And
WebSocket's `permessage-deflate` is a raw deflate stream per direction held
open across messages, which is why the persistent stream takes its flush from
the caller: a message ends with `Z_SYNC_FLUSH` and a compression stream writes
`Z_NO_FLUSH` per chunk and `Z_FINISH` once, and the bytes on the wire differ
(see [network](network.md)).

**Brotli and zstd were built to be refused rather than waved off.** zlib-ng is
deflate and its framings; each of the other two is a second library carrying a
second format. Built on this machine the way everything under `runtime/vendor/`
is built, brotli's encoder and decoder come to 963,824 bytes over 35
translation units and zstd's compress and decompress to 583,296 over 26 plus a
file of x86-64 assembly, against the 65,000 bytes zlib-ng costs a program: a
`node:zlib` program is 109,080 bytes against a 44,080-byte floor. So brotli is
about fifteen zlib-ngs and zstd about nine, for two formats nothing in this
project's own path speaks. `brotliCompressSync`, `brotliDecompressSync`,
`createBrotliCompress`, `createBrotliDecompress`, `zstdCompressSync` and
`zstdDecompressSync` are `Lower::Refused` carrying those numbers, because a
`brotliCompressSync` that answered a gzip stream would be the divergence this
project exists to refuse.

## HTTP/2 over nghttp2

`node:http2` is nghttp2, pinned at `b6729c4` (18 August 2026) under MIT, in
`runtime/vendor/nghttp2/`; the protocol surface over it, both halves, is
described with the rest of HTTP in [http](http.md), and this section is the
library decision only. It is vendored rather than written because HTTP/2 is
HPACK, framing and flow control, a protocol implementation rather than a
binding, and the only one of the vendored trees here whose job could not be
done by a few hundred lines of this project's own. BoringSSL gives ALPN and
nothing above it. The cost was small enough that the size argument never came
up: twenty-six plain C files, and a program that opens a session links 151,976
bytes of it against a 14,344-byte floor (`runtime/vendor/NOTICE`). The licence
is what wolfSSL's was not, MIT with no named-project list and no linking
condition, so a program this compiler builds carries nghttp2 the way it
carries picohttpparser. What is vendored is `lib/`, its public header, a
`config.h` of four defines that its own build would generate and that is
written down instead, and the version header its `.in` file produces with two
substitutions; `-DHAVE_CONFIG_H` is on the vendor flags because without it the
library compiles with no `<arpa/inet.h>` and calls `htonl` undeclared. Only the
library is taken: `src/` is nghttp2's own client, server and proxy, C++ wanting
libev, c-ares and a great deal else, and none of it is reachable from the
entry points `runtime/http2.c` uses.

`node:quic` is ngtcp2 1.25.0 and nghttp3 1.18.0 under MIT, in
`runtime/vendor/ngtcp2/` and `runtime/vendor/nghttp3/`, the versions node
pins under its own `deps/`. They are vendored for HTTP/2's reason, a transport
and a framing rather than a binding, and with ngtcp2's BoringSSL crypto
backend, which keeps one TLS library in the runtime. Their crypto files are
renamed so two `shared.c`s do not collide in one archive, and nghttp3's
`sfparse.h` forwards to nghttp2's, which is the same library at the same
version. The protocol over them is [http.md](http.md)'s.

`process.versions` reports each of these libraries under its own key the day
it is linked and not before, because a program reads them to decide whether a
codec or a cipher is there; node reports `nghttp3` and `ngtcp2` as the empty
string whether or not its build has them, which is the same mistake the other
way round. A probe at the current commit prints `openssl` as
`1.1.1 (compatible; BoringSSL)`, `zlib` as `2.3.90`, `nghttp2` as `1.70.90`
and `brotli` as `undefined`.

## What is refused, and why

Each of these is a compile error naming the member and the reason, and the
reason is beside the line in `crates/ferrits/src/api/`.

- `zlib`'s six brotli and zstd names: a second library and a second format
  each, fifteen and nine zlib-ngs of binary, above.
- `CryptoKey.prototype.algorithm`: three shapes under one property, above;
  `algorithmName`, `hashName`, `namedCurve` and `length` are the parts that are
  the same question everywhere.
- `tls.createSecurePair`: deprecated in node since 0.11, and what it wrapped
  was a BIO pair, a session over two memory buffers rather than a socket.
- `SecureContext.prototype.options`: a context here holds no state a program
  can read; node answers the object that was passed in, which is the object the
  caller still has.
- `getPeerCertificate(true)`'s `issuerCertificate`: a certificate holding a
  certificate up to a self-signed one that points at itself, and a shape that
  contains itself is not a type this compiler has. The flat object is what
  either call answers, and a program reading `issuerCertificate` is told the
  type has no such field.
- `secureProtocol`: it names an OpenSSL method and BoringSSL has none, so a
  context given one throws and says to pass `minVersion` and `maxVersion`.
- A `jwk` key format, a computed algorithm name, an algorithm option the named
  algorithm has no use for, a `zlib` option other than `level` and
  `maxOutputLength`, a second
  encoding argument to `update`, and a string key or iv to `createCipheriv`,
  each for the reason given in its section.

Two refusals happen at run time rather than at the call, because the name is a
string the program may compute: a digest name outside the ten `createHash`
accepts throws `Digest method not supported`, which is how SHA-3 and BLAKE2
present, and a cipher outside the nine AES modes throws `Unknown cipher`. Both
are node's own messages for a name its build lacks.

## What is left

Every gap here is undeclared rather than half-built, and a program reaching
one is told the member is not exported by the module. Verified against the
compiler at the current commit.

`node:crypto` is missing the shapes over an `EVP_PKEY` that node spells
outside `subtle`: `sign`, `verify`, `createSign`, `createVerify`,
`publicEncrypt`, `privateDecrypt`, the object form of `createPublicKey` and
`createPrivateKey`, `createECDH`, `createDiffieHellman` and `X509Certificate`. Also the two other
stretches, `scryptSync` and `hkdfSync`, which BoringSSL has both of; the
callback and promise forms `pbkdf2`, `generateKeyPair` and `randomFill`; and
`randomFillSync`. Then `getHashes`, `getCiphers` and `getCurves`, which are
lists this compiler could answer as constants; the `webcrypto` export, which is
the `crypto` global under another name; and `hash(alg, data, "buffer")`, a
third argument the one-shot does not read. `crypto.subtle.digest` with a name outside `SHA-1`,
`SHA-256`, `SHA-384` and `SHA-512` is not yet refused at the call the way the
other `subtle` members refuse an unknown algorithm; the runtime fails the work
item but still runs it, so the program crashes rather than rejects.

`node:tls` neither staples nor requests OCSP (`requestOCSP`, the server's
`OCSPRequest`), keeps no server-side session cache of its own (`newSession`,
`resumeSession`), and writes no key log (`keylog`, `enableTrace`); a ticket is
the resumption both sides use. `getEphemeralKeyInfo` answers an empty object
on a client where node names the group, and `setMaxSendFragment` leaves
BoringSSL's record size alone. A `ciphers` list restricts TLS 1.2 alone:
BoringSSL's three TLS 1.3 suites are fixed, so a list naming some of them is
the divergence `tests/conformance/tls_sni_session.ts` does not reach. Their
order is fixed too, and BoringSSL puts ChaCha20 first where it finds no AES
instructions, which on wasm is everywhere, where node's OpenSSL lists AES
first on any machine: a wasm build negotiates ChaCha20 where node negotiates
AES.
`getCACertificates`, `setDefaultCACertificates` and
`getCertificateCompressionAlgorithms` are node 26's and not built.
`node:zlib` has no `constants` export and no `params`, `reset` or
`close` on its streams; its brotli and zstd families are refused above rather
than pending, so the six sync and stream names are the whole of what node has
that a program here cannot spell, and the async `zstdCompress` and the brotli
streams' async forms are undeclared beside them.
