# ferrits

An optimizing ahead-of-time compiler from a statically-typed TypeScript subset
to native machine code. oxc parses and resolves symbols, a two-pass analyser
types the program and picks machine representations, and LLVM does codegen.
No VM, no JIT, no bytecode: the output is an ordinary Mach-O/ELF binary.

```
 app.ts and every file it imports
   |  loader.rs                     resolve specifiers, parse each file,
   |  oxc_parser + oxc_semantic     one node and symbol space, dependency order
   v
 the module graph
   |  infer.rs                      type check, representation fixpoint,
   |                                bounds-check removal
   v
 Analysis (NodeId -> Ty, Repr)
   |  crates/ferrits/build.rs                      a control flow graph, no type logic
   v
 MIR (blocks, places, operands)
   |  own/storage.rs                frames, answer slots, regions
   |  own/scalar.rs                 records kept as one local per field
   |  own/count.rs                  reference counting, placed by liveness
   |  verify.rs                     the graph is still a graph
   v
 MIR + dup/drop
   |  emit.rs                       LLVM IR
   v
 LLVM IR  ->  clang -O1, or -O3 and LTO under --release  ->  object
              + runtime/*.c  ->  binary
```

That is the same shape as rustc (`Rust -> HIR -> MIR -> LLVM IR -> object`).
"IR" is an intermediate *representation*, not an intermediate *machine*:
nothing in it survives to runtime. The only thing linked in beside your code is
a C runtime, which occupies the position libc does for a C program: strings,
arrays and printing to begin with, and now also an event loop, a threadpool,
sockets and an HTTP server.

It serves HTTP. `serve(port, handler)` takes a handler from a `Request` to a
`Response`, the handler may answer either a response or a promise of one, and
`req.text()` and `req.bytes()` answer the body, chunked or declared, and
`req.body` is a `ReadableStream` a handler reads with `for await` as the bytes
arrive, one that stops the reads when the handler stops reading. The rest of
the Streams Standard is there too: `WritableStream`, `TransformStream`,
`pipeTo`, `pipeThrough`, `tee`, and the encoding streams that fall out of them.
On Linux x86_64 (`benchmarks/server/run.sh`, 16 pipelined requests per
connection), it answers **4.70M plaintext requests/s** (`5.7 MiB` RSS) against
Bun `1.5.0` (`bun build --compile --aot --trim`) at **456k req/s** (`27.7 MiB`)
and Node `v27.0.0-alpha.0.4.0` at **274k req/s** (`136.5 MiB`), and **3.08M req/s**
(`5.9 MiB`) reading a request body against Bun `1.5.0`'s **364k req/s** (`31.3 MiB`)
and Node `v27`'s **205k req/s** (`142.6 MiB`). On `node:http`
(`benchmarks/server/instructions.sh`), that is **11,408 instructions/req**
(`4,910` cycles/req, `10.2 MB` peak RSS) against **16,454 instr/req**
(`8,301` cycles/req, `36.9 MB` RSS) for `bun build --compile --aot --trim` and
**98,081 instr/req** (`68.1 MB` RSS) for `bun build --compile`.
`benchmarks/server/` is where that comes from and `docs/design/io.md` is what
decides what the columns mean.

A handler can route, because `URL` and `URLSearchParams` are there over the
parser node itself ships: every component reads and writes, and the query is
one object per URL that rewrites it when a program changes it. And it can
answer, because `JSON.stringify` is a walk the compiler emits over the layout
it was handed rather than a document built at run time.

## Using it

```
curl -fsSL https://raw.githubusercontent.com/salamaashoush/ferrits/main/install.sh | sh
```

macOS and Linux, on Apple silicon and x86-64. The script fetches the
self-contained toolchain (`bin/ferrits` with embedded LLVM + LLD and a prebuilt
modular `lib/ferrits/` sysroot), checks its digest, and installs it under
`~/.ferrits`; `--version <tag>` pins a release and `--dir` puts it somewhere
else. End users need no external `clang` or linker installed to compile and run
TypeScript programs.

```
ferrits build app.ts -o app        # compile to a native executable
ferrits run   app.ts a b c         # compile and run; everything after the file is the program's
ferrits check app.ts               # type check only
ferrits test                       # compile every test found and run it, in shards
ferrits build --emit=llvm-ir app.ts   # print the LLVM IR; `--emit=mir` the MIR

ferrits app.ts                     # same as `build`
ferrits --release app.ts -o app    # the build's flags go before the file
```

That is the whole command line, and `ferrits build --help` is the rest of it:
`--release`, `-O0` to `-O3` and `-Os`, `--lto`, `--linker`, `--cflag`,
`--ldflag`, `--target`, `--fast-math`, `--strict-f64`, `--unchecked-index`,
`--icu`, the sanitisers and `--rc-check`. The runtime is compiled on the first
build and cached after it, the way cargo compiles a dependency, so there is
nothing to warm and no command for it; `ferrits clean` says what the cache
holds and removes it.

Building the compiler instead of installing it: `mise install` gets the pinned
node, bun and `just`, `bun install` gets the `tsc` and `@types/node` the
conformance gate type checks against, and rustup reads `rust-toolchain.toml`.
What is left is clang, LLVM's `opt`, and docker for `just linux`; `mise.toml`
says what each is for and what is skipped without it. Then `cargo build
--release`, and the compiler is `target/release/ferrits`.

The settings that are a program's rather than one build's go in
`ferrits.toml` beside it, under `[build]`, and a flag on the command line wins
over the file:

```toml
[build]
lto = "thin"          # off, thin or fat; --release means fat
linker = "lld"        # what -fuse-ld is handed
cflags = ["-march=native"]
ldflags = ["-Wl,--icf=all"]
```

`--lto thin` is for iterating on a `--release` build. It optimises each
module apart and caches the result, so relinking the URL fixture after an edit
is 37 ms with lld and 91 with the default linker, against 1,670 for fat. What
it costs is measured, on this machine, at 18 to 19% more instructions retired
on the dispatch benchmarks, 3 to 4% on objects and loops, and 5% fewer on
allocation. That is why fat is what `--release` ships. `just bench --with <a second ferrits>` is how that was measured and
answers the same question for any pair.

`--target <triple>` builds for another platform. The emitted module carries no
target triple and nothing architecture-specific, so it assembles for aarch64,
riscv64, Mach-O and COFF as it stands; what it cannot do on its own is link,
because clang carries one platform's headers and libc. So a target selects
`zig cc`, which carries every platform it knows, and needs zig on the path.
`aarch64-linux-gnu.2.39 tests/conformance/url.ts` is 5.2 seconds from an
x86_64 machine, C++ and all. Pin the glibc where the machine it will run on is
older than this one.

`--target wasm32-wasip1` builds a WebAssembly module instead, a WASI preview 1
command that runs under wasmtime, node's `node:wasi`, a browser shim, or a
program this compiler built by importing it. A component with `wasi:sockets`
is what `--target wasm32-wasip2` builds, which is `node:net`, `node:http`,
`fetch`, `WebSocket` and `ferrits:sql` under wasmtime, and `wasm32-wasip3` is the
same over the preview 3 libc; `wasm32-wasip1-threads` is a module with a shared
memory, which is `node:worker_threads` and `ferrits:parallel` under the wasmtime
releases that still run wasi-threads. `wasm32-browser` is the same module
hosted by a page, with `ferrits:raylib` drawing through WebGL 2 and the loop
driven from the browser's timers and animation frames, run in Chrome by
`ferrits run`. All five select wasi-sdk rather than zig,
found through `WASI_SDK_PATH`; `docs/design/wasm.md` has why, what the runtime
carries there, and what it costs, which is within fifteen percent of native on
compute and under half of node on every core benchmark. `ferrits run` under any
of them runs the module with wasmtime. `just wasm` is the gate that holds every
example and every conformance fixture to node's output six times: under
wasmtime as a preview 1 module, hosted by the compiler's own WebAssembly
reader, under wasmtime as a preview 2 and a preview 3 component, and hosted
by the reader again as each. Every threaded program is held twice more on
the threaded triple, under wasmtime and hosted by the reader.

`<arch>-linux-gnu` and `<arch>-linux-musl` are built; a musl binary is static
and runs wherever the architecture does. macOS is refused by name because the
raylib units want that SDK's frameworks, which no compiler bundles, and Windows
because the poller is POSIX and there is no win32 arm behind it. `ferrits:raylib` is refused for every
target for the same reason macOS is, before anything is compiled. Without
`--target` nothing changes: the same clang on the same command line, which is
what the gates measure and is the faster of the two, zig's clang being a
version behind and a third slower at the same codegen.

The default is a development build: `-O1`, and the runtime linked as objects
rather than bitcode. `--release` is `-O3` with cross-module inlining and is
what ships. On the largest example here that is 60 ms against 349, and the
suite in `benchmarks/` measures within a few percent either way, `-O3` and LTO
being what buys the last of it; the gates and every benchmark script pass
`--release`, because a published number taken any other way would be a debug
number wearing a release label.

Reference counting is always on. `--rc-check` poisons a freed block and traps on
a count that has gone wrong, `--stats` reports bytes allocated and bytes still
live at exit, and `--sanitize` builds under the address and undefined behaviour
sanitisers and stops at the first thing either finds.

```
just check             # the inner loop: every group, programs built -O1
just ready             # the gate: the same, built --release, and what a commit needs
just conformance       # every program vs node, every example vs `tsc --strict`
just types             # each type-system construct against tsc
just rc                # every program with and without --rc-check
just sanitize          # every example under the address and UB sanitisers
just testrunner        # `node:test` and `ferrits test`, against node's own
just runtime           # the C tests for the runtime's memory operations
just bench             # the benchmarks: instructions retired, ms, against a baseline
just memory            # peak RSS and bytes live at exit, against bun and node
```

`just build` is `cargo build --release` and nothing else. The runtime is
compiled by the first build that needs it and cached by content after that;
a container layer that would rather pay in advance builds any program once.

Every one of those is a group in `gate/`, the Rust runner behind `cargo gate`,
which runs every check at once on every core and remembers each answer by the
hash of everything it depends on: node's output for a source file, tsc's
verdict, the binary a compiler produced, and what that binary printed. A second
run against the same compiler is seconds; a compiler change recomputes only the
programs whose binary changed. `just --list` shows the lot, and `crates/gate/README.md`
has the design and the numbers. The fixtures are under `tests/`, one directory
per group; `examples/` holds the programs that are examples, and those are
checked as well. The compiler is built with `unsafe_code` forbidden and every
clippy lint denied, so `just clippy` fails rather than warns.

The runtime is held to `-std=c23` and fourteen warning flags under `-Werror`,
including `-Wcast-align`, `-Wcast-qual` and `-Wcast-function-type-strict`. The
first two watch the count that lives in the eight bytes before every pointer,
which is the one pun the whole layout rests on. `just abi` covers what a
warning cannot: the C surface and the table the emitter writes its `declare`
lines from describe the same ABI, and neither reads the other.

## Conformance

The contract is that a program behaves the same here as it does in a JavaScript
engine. `just conformance` enforces it: every example must produce byte-identical
output and the same exit status under ferrits and **node**, and must also pass
`tsc --strict --noUncheckedIndexedAccess` with no errors. A program this
compiler accepts that `tsc` rejects is a bug, and so is the reverse.

Index reads follow `noUncheckedIndexedAccess`: `a[i]` is `T | undefined`, and
an out-of-range read yields `undefined` rather than trapping. Where the
compiler can prove the index in range, the type stays `T`, so the ordinary
`for (let i = 0; i < a.length; i++) a[i]` needs no annotation. That prover is
more precise than `tsc`, which flags that loop. `--unchecked-index` selects
TypeScript's default typing instead, where `a[i]` is `T` and an out-of-range
read traps; the vendored benchmarks are written for that mode.

## Running tests

`node:assert` and `node:test` are built, and `ferrits test` runs a suite written
against them. Twenty files and forty tests, two assertions each, on this
machine:

```
node --test          111 ms
bun test              14 ms
ferrits test            3 ms      warm; the first build is 302 ms
```

Most of node's figure is the boot: `node -e ''` alone is 10 ms and node spawns
a process per test file. Bun does not spawn. This does neither. Every
discovered file is compiled into **one** binary, so there is no per-file
process and no engine in any of them, and that binary is then run once per
shard with the files divided between the shards.

The shards are chosen from what the last run measured, not from the file count.
Eight files that each wait 60 ms:

```
one shard, in order   484 ms
node --test           134 ms
ferrits test            64 ms      the eight overlap, so it costs about one
```

And a suite with nothing in it to divide is not divided: below the floor the
whole run is shorter than the fan-out it would pay for, so it stays one process
and streams its output as it goes. The boundaries stay contiguous blocks of the
file list whatever the timings say, which is what keeps a sharded report
identical to an unsharded one, byte for byte.

The binary is cached under `~/.cache/ferrits/test`, keyed on every source the
loader reached plus the compiler's own runtime stamp. A second run pays the
load, which is 0.7 ms for those 44 files, and nothing else; a watch loop pays
the tests.

**An edit pays the compile, and the compile is the backend.** For that suite:
1.1 ms to load, 3 to check, 12 to build the intermediate form and write 891 KB
of LLVM IR, and 250 for clang to turn it into an object. The link after it is
34, the runtime archive being 12.5 MB of members the linker mostly does not
take. `-O0`, `-O1` and `-O2` all measure within noise of each other, so what
that 250 buys is not optimisation; it is volume.

So volume is what is worth removing, and three things do. Nothing unreachable
is emitted: `node:test` is a runner and four reporters, and a suite that uses
one of them used to carry all five. No class the program cannot build is
emitted either, which is a separate question because a vtable is written for
every polymorphic class whether anything constructs one or not. And the object
is cached on the module it came from, under `~/.cache/ferrits/modules`, so an
edit that leaves the emitted module identical (a comment, a type annotation, a
body nothing calls) links what it built last time.

```
                                          before    after
ferrits test, warm                           3 ms     3 ms
ferrits test, after an edit                452 ms   302 ms
ferrits test, edit that emits the same          -    71 ms
examples/raylib/tetris.ts                   1118 ms   311 ms
benchmarks/tui/scenes/vt.ts              1535 ms   344 ms
benchmarks/tui/scenes/one_frame.ts        927 ms   239 ms
```

The library numbers are the point: those programs import several thousand lines
and reach a fraction of them. `one_frame.ts` draws four of thirteen widgets,
and ten of the thirteen were in its module because something might have
constructed them. That is 10,223 of its 25,552 lines of IR.

Binaries shrink with them, for two more reasons of their own. The program's own
object is compiled with a section per function, so `--gc-sections` takes it
apart the way it already takes the runtime archive apart; and an ordinary build
is linked `--strip-all`, the symbol table being a tenth to a fifth of a binary
here and nothing at run time reading it. `--rc-check` and `--sanitize` keep
their symbols, the first because `core.c` walks a backtrace under
`TS_RC_CHECK` and the second because a sanitiser report wants them.

```
                                          before      after
examples/hello.ts                         82,304     72,304
tests/conformance/url.ts            1,069,312    871,816
benchmarks/tui/scenes/one_frame.ts       234,440    172,688
benchmarks/tui/scenes/widgets.ts         284,192    250,528
examples/raylib/tetris.ts                 1,290,632  1,137,968
```

Discovery is node's own pattern, out of `lib/internal/test_runner/utils.js`
rather than invented, so a project that runs under both finds the same files:
`*.test.ts`, `*-test.ts`, `*_test.ts`, `test-*.ts`, `test.ts`, and anything
under a `test/` directory. A `.js` file it matches is refused by name, this
compiler building TypeScript, because a test that silently did not run is the
one outcome a runner may not have.

**The surface is node's and the output is node's.** All seventeen of node's
exports and all twenty-three members of a test context, checked against
`node -e` rather than against the documentation. That is `test`, `it`,
`describe`, `suite`, the four hooks, `skip`, `todo`, `only`, `expectFailure`
and `getTestContext`. Then subtests through `t.test`, `t.waitFor`, `t.log`,
`t.diagnostic`, `t.plan`, `t.runOnly`, `t.signal`, `t.filePath`, `t.passed`,
`t.error`, `t.tags`, `t.workerId` and `t.attempt`. And all twenty of
`t.assert`, including `snapshot` and `fileSnapshot`, in node's own snapshot
file format.

Four things are declared and refused with the reason rather than built, and
none of them is effort:

- **`mock`.** Every function here is a symbol the linker resolved and every
  call to one may already have been inlined, so there is no cell holding the
  callee to write a replacement into. Passing the dependency in is what works,
  and it works under node too.
- **`test.assert.register`.** `t.assert`'s members are comparisons emitted
  from the argument types at each call; one added at run time has no call to
  emit at.
- **`run()`.** It takes the files to run, and a file here has to be compiled
  into the binary before the binary starts. `ferrits test <paths>` is where
  that list is chosen and it is chosen at compile time.

`--test-timeout` is built and is a race rather than an interruption: a body
that has started keeps running, because there is no way to unwind a closure
from outside it. What the race buys is the thing the flag is for, a run that
finishes — a test waiting on a descriptor that never becomes ready stops
holding everything after it up, and node's own words and counts come out. A
body hung in a loop that yields to nothing is the case a race cannot see, and
a shard that dies or never reports is caught by the parent instead.
Two more are shapes the compiler does not have: the options bag
`test(name, {skip, todo}, fn)`, whose one implementation body cannot read
parameter one as an object in one overload and a function in another, and
`test.skip` / `it.only`, node's `test` being a function object with properties
where a function here is not an object. The top-level `skip`, `todo` and
`only`, which node also has, are the same three registrations.

The `spec`, `tap`, `dot` and `junit` reporters write what node writes: `just testrunner`
compares them line by line against `node --test` on the same files and
normalises exactly two things, the durations and the block node prints under a
failure. That block is a stack trace and the assertion's own `actual`,
`expected` and `operator`; there is no stack here and an `AssertionError`
carries its message alone. Everything else is exact, including the exit status,
the TAP plan, and a snapshot file node itself wrote.

It also asks the two questions a runner has to answer the same way every time,
because both were once answered wrongly here: a shard whose process leaves
early is reported as a failing file and fails the run, and a test that fails
only after its first `await` is seen. The second is the one that hides — every
other fixture agreed with node while an assertion after an `await` was
invisible, because the registration called the body without waiting for it.

`node:test` is TypeScript, under `lib/`, compiled into the program that imports
it. A suite is a tree of closures, a run is a walk over that tree and a report
is a fold of it, which is a data structure and not a syscall.

`node:assert` is not, and could not be. `deepStrictEqual` is emitted where the
call is, from the two argument types, so comparing two shapes is those fields
in order and comparing two numbers is one instruction. That is the same
decision `JSON.stringify` makes and it is what lets the comparison reach a
class instance or a `Map`, neither of which an `unknown` can hold. The runtime
keeps one function for the pair that describes itself, because two of an
`unknown`'s six shapes are made of `unknown` and the emitted switch would have
no end. `util.isDeepStrictEqual` is that same walk answering instead of
throwing, and it is the same function: the list of what counts as equal lived
in three places once, in `crypto`, and what the disagreement between them
produced was a segmentation fault several statements after the call that was
wrong.

## Modules

A program is as many files as its imports reach, and all of them are compiled
into one MIR module. That is not a convenience: the escape analysis, the
representation fixpoint and the devirtualisation each need to see every call
site, so a second file has to be another set of statements rather than another
object to link.

What resolves: relative paths, `node_modules` including scoped packages and
subpaths, a package's `exports`, `module` or `main`, and the `node:` builtins
in `MODULES` in `crates/ferrits/src/api/mod.rs`, which is the same list `module.isBuiltin`
answers from. A specifier written `./m.js` finds `./m.ts`, which is what
`moduleResolution: nodenext` does. `export` in every form, including
`export default`, `export { a as b } from`, and `export *`. `import * as m`
resolves at compile time, so `m.parse(s)` is the direct call `parse(s)` is.
`require("./m")` and `await import("./m")` are binding forms rather than loads,
because the module they name is already linked; a computed argument to either
is a compile error naming it. `import.meta.url`, `.filename` and `.dirname` are
constants.

Module bodies run in dependency order, depth first in the order the specifiers
are written, which is the order a JavaScript engine uses and is observable
through a side effect at the top level of a module. An import cycle has no such
order, so it is a compile error naming the files in it.

Two files may each declare a `parse` or a `Point`. They are two things, and
each gets its own key; the first one to claim a name keeps it, so a program of
one file emits exactly the IR it did before there was more than one.

A `.d.ts` contributes types and nothing else. Importing a value from one is a
compile error naming it, because there is no code behind the declaration to
call, and laying out memory according to an assertion is how this segfaults on
someone else's package.

That refusal is currently wider than it should be. A declaration and the
implementation beside it are a pair, and resolution returns one path, so
`./m.js` next to an `m.d.ts` and a package shipping `main` with `types` both
find the declaration, drop the code and are refused. Node runs both.
A `tsconfig.json` is not read at all, so a `paths` alias does not resolve, and
a `.json` import is refused by a message about resolution rather than about the
format. `docs/design/modules.md` measures all of it and says what the shape
should be.

## The node surface

Every method, static, global and node module is one line in `crates/ferrits/src/api/`, and
`infer.rs` and `crates/ferrits/build.rs` both read it, so the two cannot disagree about arity
or about what a member lowers to. `just abi` holds that table against the
runtime's own: a helper a member names has to exist and take the number of
arguments the member passes it.

What a command-line program is written against is built in full rather than in
the pieces a first example needed:

- **`node:os`**, every member node has. `cpus()` and `userInfo()` answer
  records the runtime lays out and the compiler counts, which is what
  `crates/ferrits/src/api/record.rs` is for: the fields are fixed, so the layout is known
  before any program is read, and the counting operations travel to the
  runtime as an argument rather than the runtime naming a shape. `os.constants`
  is three namespaces of platform numbers, and a signal one platform has and
  the other has not is absent there rather than answered wrongly.
- **`node:path`**, node's own algorithms transcribed rather than
  reimplemented. The answers are full of cases nobody arrives at twice the same
  way, and the three that were wrong here before this file existed were
  `join("/a", "b", "../c")` (concatenated rather than normalised),
  `resolve("a", "b")` (never reached the working directory) and
  `basename(p, ".txt")` (the suffix declared and dropped).
- **`process`**, including `hrtime` and its `bigint`, `memoryUsage`,
  `cpuUsage`, `resourceUsage`, `nextTick`, `kill`, `umask` and `exitCode`.
  `main` reads the exit code back only in a program that sets one, so nothing
  else pays for it. `arch` and `platform` are constants, being settled by what
  the program is compiled for.
- **`node:fs`'s synchronous half**, every function of it, reporting through
  node's own error table rather than `strerror`'s. `ENOENT: no such file or
  directory, open '/x'` and not `ENOENT: cannot open '/x': No such file or
  directory`: the same missing file used to read differently depending on
  which half of `fs` a program called. `readFileSync` answers a `Buffer` where
  nothing said how to read the bytes and a string where something did, in any
  of node's encodings, and the write pair takes a string or any typed array.
  A read of 8 MB, a hundred times: **21 ms as bytes against node's 63**, and
  38 against 66 as text, because the bytes go straight into the array's own
  payload and the pass a string owes to measure and validate its UTF-8 is a
  pass bytes do not owe. A write of 4 MB, a hundred times, is **11 ms against
  node's 36**. That one is not about copies at all: node opens with `O_TRUNC`,
  which frees every page the file had before a byte is written, so the write
  allocates them all again. Overwriting in place touches each page once and
  shortens afterwards only if there is anything to shorten.
- **`node:readline` and `node:readline/promises`**. A line is a promise and the
  end of the input is a question about it, which is the pair `for await`
  already walks for an async generator and a `ReadableStream`, so the loop is
  the one that was already written. A descriptor no poller will take is read on
  the loop instead of waited on, because `prog < input.txt` is how a test feeds
  one and `epoll_ctl` refuses a regular file.
- **`node:module`**'s two answerable members. The rest load code by a name
  computed at run time, which a compiler that resolves every import ahead of
  time does not do, and each says so.
- **`node:crypto` and `crypto.subtle`**, over BoringSSL. One-shot and streaming
  digests, HMAC, and Web Crypto's thirteen algorithms: AES-GCM, AES-CBC,
  AES-CTR, HMAC, HKDF, PBKDF2, RSA-OAEP, RSASSA-PKCS1-v1_5, RSA-PSS, ECDSA,
  ECDH, Ed25519 and X25519, with raw, spki and pkcs8 keys.
  `createHash(a).update(b).digest()` written as one expression never builds the
  object: it is the `EVP_Digest` one-shot, which is two million 64-byte digests
  in 153 ms against node's 713. `createCipheriv`, `pbkdf2Sync` and `randomInt`
  are node's own shapes beside them. Every `subtle` operation runs on the
  threadpool, because node settles one after the microtask queue has drained
  and a program that interleaves the two can see it.
- **`node:tls` and `node:https`**. TLS is a transform on a socket's byte
  stream rather than a second kind of socket: the socket layer keeps the
  descriptor, the poller registration and the one-operation-per-direction rule,
  and gains a table of three functions it calls instead of `recv` and `send`.
  So `https.serve` is `http.serve` with a certificate, a handler written for
  one runs unchanged under the other, and a program that opens a plain socket
  links none of the SSL layer. Trust anchors are the platform's, which is a
  named divergence in `docs/design/contract.md`.
- **`node:zlib`**, over zlib-ng, which a measurement chose: at level 6 it
  deflates at 84.4 MB/s against zlib's 64.2 and inflates at 2,537 against
  1,155, at the same ratio. Eighteen names are three operations and two
  constants, both of which the member's own name carries.
- **`node:http2`**, over nghttp2, both halves. The client answers a `Response`
  and multiplexes several requests down one socket; the server takes
  `http.serve`'s handler unchanged. Neither goes near the HTTP/1.1 connection
  code, there being nothing to share but the request and the response.
- **`node:sqlite`**, over the amalgamation node itself bundles, and the one
  place a database driver meets this project's argument. A `SELECT` whose
  column list is written in the source has its names before the program runs,
  so the row is a record the compiler laid out and reading a column is a load
  at an offset; node walks `sqlite3_column_name` and hashes a key per cell,
  which is 371 of the 424 nanoseconds a row costs it. Over a hundred thousand
  rows in `:memory:`, ns per row, against the C underneath all of them:

  ```
                insert   point get   select all
      C            184        165           27
      ferrits       156        187           47
      node         398        581          424
      bun          374        650          137
  ```

  A statement this compiler cannot read the columns of is a compile error
  naming what to write instead, rather than the same members over a hash
  table.
- **`node:ffi`**, where the same argument is one instruction. A signature
  written out at `dlopen` is known before the program runs, so a foreign call
  is an LLVM `call` with the C types on it; node reads the same signature
  through libffi at every call. A hundred million calls of
  `int addi(int, int)`, ns per call:

  ```
      C, through a dlsym pointer     0.89
      ferrits                         1.25
      bun:ffi                        2.14
      node:ffi                      17.61
  ```

  The loop is the eight instructions the C loop is, and `perf` counts the same
  billion of them. A signature this compiler cannot read is a compile error
  naming it, which is what makes that safe: there is no cif to fall back to.

  A callback goes the same way. `registerCallback` hands C a bare function
  pointer with nowhere to put a closure's environment, so the thunks are
  written while compiling, sixteen per signature, each knowing its own slot;
  libffi writes one at run time and needs memory that is both writable and
  executable to do it. libc's `qsort` sorting through a TypeScript comparator
  is `tests/conformance/ffi.ts`.
- **`node:worker_threads`**, where a worker is a thread rather than an isolate.
  `new Worker("./w.ts")` names a file the loader resolves while compiling, so
  its module top level becomes a function of this binary and starting a worker
  is that function's address handed to a `pthread`. Nothing is resolved at run
  time, nothing is parsed and no heap is built: 0.14 ms against node's 17.9,
  and a message round trip at 2.1 microseconds against 4.9.

  Shared-nothing, which is what makes that safe without a sharing analysis
  first. The bump arena and the event loop are per thread; a file only
  `new Worker` reaches has its module bindings emitted `thread_local`, so two
  workers on one file share none of them; and one an `import` also reaches is a
  compile error naming the binding, because that is the data race no runtime
  check can find. A message is a `number` and every other type is refused where
  it is written.

  `SharedArrayBuffer` is the memory both threads do read, handed over as
  `workerData`, and `Atomics` is what they may do to it. Which width and
  signedness an element has is decided while compiling, so a `Float64Array` is
  a compile error naming the type rather than the `TypeError` an engine raises
  at the call. `Atomics.wait` and `Atomics.notify` are a parking lot with the
  address kept per waiter, so a notify counts only its own.

## Data parallelism

```ts
import { parMap, parFor, parReduce, join, scope } from "ferrits:parallel";

const out = parMap(data, (x) => Math.sqrt(x + 1) * 1.5);
const total = parReduce(data, 0, (a, b) => a + b);
const [l, r] = join(() => sort(lo), () => sort(hi));
```

Node has nothing like it, so it takes this project's own prefix. What it
replaces there is `worker_threads` plus a second file plus a message protocol
per call site: `benchmarks/threads/map.ts` is thirty lines to say "map this
array eight ways", and `map_par.ts` is one call.

**The callback is lifted into a thread entry point while the program
compiles.** There is no second file, no port and no message. The compiler
writes a kernel per call site whose loop calls the lifted lambda by name, so
LLVM inlines the body and vectorises the loop exactly as it does one written
out, and the pool underneath is started once rather than per call. Eight
million doubles with twenty-four `Math.sqrt` steps each, at eight threads:

| | serial | worker threads | `ferrits:parallel` | rust + rayon |
|-|--------|----------------|-------------------|--------------|
| map | 162 ms | 44 | **21** | 20 |
| recursive fork-join | 48 ms | - | **6** | 6 |

One thread is 165 ms against a hand-written loop's 162, so the abstraction is
free.

Sixteen members. `parMap`, `parFor` and `parReduce`; the folds `parSum`,
`parMin`, `parMax`, `parCount`, `parAny`, `parAll`, `parFindIndex` and
`parFilter`, whose step the compiler supplies so their kernels are arithmetic;
`join` and `scope` over a work-stealing deque, where the thread waiting for a
stolen task steals on its behalf rather than sleeping; and `configure` and
`width` for the pool itself.

**What a body may touch is read off the bodies it reaches**, rather than
annotated the way Rust's `Send` is. It may not assign a module binding, write
through a captured cell, throw, be `async`, or make a call the walk cannot
follow, and each is a compile error naming what it found. What it may do is
read a counted module binding: the call hands that binding to the threads
first, which is the reference count encoding's negative half, and a capture is
borrowed rather than owned so it is not counted at all. `--tsan` is what holds
all of it, and it found four races on its first run.

## The terminal

`import { Terminal, Block, List } from "ferrits:tui/widgets"` is a TUI with
ratatui's widgets: `Rect`, `Constraint`, `Layout`, `Style`, `Span`, `Line`,
`Surface`, `Terminal`, `Block`, `Paragraph`, `List`, `Table`, `Gauge`, `Chart`,
`Canvas`, `BarChart`, `Sparkline`, `Scrollbar` and `Tabs`.

The `ferrits:` prefix is required and there is no bare spelling. node resolves
`fs` as well as `node:fs` because node does, and that is an obligation node's
own history created; nothing obliges the same of a namespace this project
invented, and claiming the bare `tui` would shadow whatever a program had at
`./tui.ts` or in `node_modules`.

Three layers, and the boundary between them is the design. termbox2, vendored,
owns the cell buffer, the diff against what is on the screen and the escape
encoder; it was measured against termpaint and beat it 11x to 34x on time and
by six on the bytes a frame emits, which is the number that decides it because
it is what a session over a network pays. `runtime/tui.c` is seventeen helpers
and nothing above them. Everything else (the layout solver, the text wrapping,
every widget) is TypeScript in `lib/@ferrits/tui/`, compiled with the
program that imports it, which is what makes a widget tree monomorphic classes
with vtables over reference counting and no collector to pause a frame.

What that costs, at 120x40, as the marginal cost of one frame measured by the
difference between a 200-frame run and a 2200-frame one:

```
partial, ascii              17.3 us/frame     112.6 bytes/frame
full,    ascii              26.7               2057.4
partial, wide+emoji         18.4                131.9
full,    wide+emoji         27.3               2048.4
```

The bare C loop underneath is 9.7 us and 107 bytes for a partial update, so a
layout solve, three widgets and a paragraph wrap cost eight microseconds and
six bytes a frame between them.

None of that is a frame rate, because a frame rate is a different question.
Uncapped at 200x50, on a real pty with a reader draining it:

```
one row changing            37,800 fps
every cell changing          4,600 fps
a braille field, 80k dots    1,600 fps
```

`benchmarks/tui/effects.ts` is TerminalTextEffects' `slide`, ported to the
parameters `ttfx` published its own number against: the same 46x190 input, the
same movement speed, group gap, easing and final-gradient frames, and the same
shrinking active set, so a character that has arrived stops costing anything.
It runs 336 frames in 31.2 ms, which is 10,800 frames a second against the Rust
port's 375 frames in 76 ms, or 4,930.

Two things make that less of a victory than it looks and one makes it more.
Their engine is general, with scenes and waypoints and thirty-seven effects
over it, and this is the one path this effect needs; their frame count is ten
per cent higher than this port's, so the animations are not identical. Against
that, theirs writes to `/dev/null` and this writes to a pty. What the number is
actually good for is the conclusion it supports: at ten thousand frames a
second the renderer is not what a port of that library would be waiting on. `benchmarks/tui/bench.sh` is
that table and `just tui` is the gate: node has no
`ferrits:tui`, so what stands in for `just conformance` is the escape bytes
themselves, recorded on a pty. A one-row change is 119 bytes, one cursor move
and three SGR runs.

Interaction is keyboard, mouse (press, drag, release, wheel and hover), resize
and focus. The controls are `Input`, `TextArea`, `Checkbox`, `RadioGroup`,
`Select` and `Menu`, and **none of them reads an event**: `onKey(e)` and
`onMouse(e, area)` are methods a program calls, they answer whether they used
it, and every branch inside them is a public method beside them. A program that
wants different keys calls those and never calls `onKey`. `Focus` is the same
shape: `focus.handle(e)` moves focus on tab and is one optional line, because
`focus.next()` and `focus.set(id)` are public.

The vendored copy carries two patches, both marked in the source and both worth
sending upstream. `tb_init` answered `TB_ERR_UNSUPPORTED_TERM` for any `TERM`
its six built-in tables and the system terminfo could not resolve, so
`foot-extra`, `ancient-vt52` and an unset `TERM` each stopped a program before
it drew anything. And `tb_print_ex` walked codepoints rather than grapheme
clusters, which drew `U+26A0 U+FE0F` at width 1, a ZWJ family at 6 and a skin
tone at 4 against the 2 that kitty, foot, wezterm and ghostty all render;
termpaint gets the same three wrong, so there was no library to copy from.

## Graphics

`import { window, draw, frame, input, Key } from "ferrits:raylib"` is raylib 6.1,
rlgl and raygui: windowing, input, 2D and 3D drawing, textures, fonts, models,
audio, shaders and 61 immediate-mode UI controls.

```ts
import { window, draw, frame, mouse, Vector2, RAYWHITE, RED } from "ferrits:raylib";

window.open(900, 560, "hello");
await frame(() => {
  draw.clear(RAYWHITE);
  draw.circle(mouse.position, 24, RED);
});
```

**843 entry points, 779 of them generated.** raylib passes structs by value and
more than half its surface takes or returns one, over 35 struct types, while
the runtime table's whole vocabulary is `ptr`, `double`, `i64` and `void`. So
`runtime/vendor/raylib/genshim.py` reads the three headers once and writes the
C wrappers, both Rust tables and the TypeScript over them from that one parse;
`just abi` then proves 2,574 members and 2,139 helpers agree about arity. A
value struct of eight fields or fewer is flattened into scalar arguments and a
bigger one travels through a `Float64Array` window. A `Color` is one `i64` as
`0xRRGGBBAA`. A struct holding a pointer is boxed and travels as a handle, and
the boxes are remembered so that an interior pointer such as `model.meshes[0]`
survives being passed to the `unload` its type names.

Three layers. `ferrits:raylib` is the shape: the noun comes first
(`texture.draw(at)`, `window.width`, `music.playing`) and what varies goes in
an options bag rather than in five function names. A raygui control **answers
its new value** instead of writing through an `int *`. A pair that must not be
split takes what goes between it, so an early `return` cannot leave the camera
pushed or the render target bound. `ferrits:raylib/raylib` is the same capability
under raylib's own C names, one function per entry point, so an example ports
across a line at a time. `ferrits:raylib/raw/core` and its seven siblings are the
table underneath both, and are reachable rather than hidden.

The shape reaches the third dimension as well as the second. A `Model` carries
its skeleton and an `Animation` carries the playhead through it, in seconds in
and frames out, where a fraction is a position *between* two keyframes rather
than a rounding: that is what makes a 24-frame animation smooth at 60. A `Mesh`
is built from flat `Float32Array`s in raylib's own layout, uploaded, and drawn
once per matrix in a single instanced call. And `gl` is rlgl, the floor raylib
itself is written on: `gl.triangles(() => ...)` in immediate mode, the matrix
stacks, framebuffers, and the blend and depth state, for the pass this layer
has no name for.

`Vector2`, `Vector3`, `Matrix`, `Color` and `Rectangle` are ordinary TypeScript
classes in the shared `@ferrits/math` package, not compiler builtins. That is measured rather
than assumed: 5,000,000 iterations, `--release`, minimum of fifteen runs.

```
vec.ts     a.add(b).scale(0.5)      3.6 ms
flat.ts    only a.x / a.y reads     4.0
scalar.ts  no class at all          4.0
```

with zero allocations inside the loop in all three, because the escape analysis
puts every intermediate on the stack. A row in `ty::BUILTINS` carries a
`dup`/`drop` pair, which would have made each of them a counted heap object:
slower than this, and about 280 exhaustive match arms besides.

**The frame loop does not block and is not paced by a timer.** raylib's own
loop blocks in the driver until the monitor's next vblank, which would make
every socket wait a whole frame. Pacing with `setTimeout` instead caps the rate
at a number somebody picked, and it clamps to a whole millisecond, so 144 Hz
asking for 6.94 ms gets 7 and 240 Hz loses 17% of its frames. So the deadline
comes from `getMonitorRefreshRate`, and the wait is `epoll` on the event loop's
own descriptors with what is left of the frame as its timeout. An arriving byte
wins immediately, a timer due sooner fires on time, and the frame wins
otherwise. A `fetch` in flight while a game renders completes at its own
latency.

Dead code is stripped, `--release`, stripped:

```
no gfx at all               44,080 bytes    libm, libc
window and a circle        905,112          + libGL, libX11, the X client stack
the same plus 3D and audio 1,077,016        + 116 miniaudio symbols
```

miniaudio is 3.9 MB of header and none of it reaches a program that opens no
audio device. `libGL` and `libX11` are the driver and the display server and
cannot be vendored; a program with no `ts_gfx_` call in it links neither, so
compiling a command-line program does not require a display.

`examples/raylib/` has a physics toy, a todo application whose model, view and
controller are genuinely apart over raygui, and Tetris with particles and eight
sound effects. `bestiary.ts` is the one that draws every part of the binding in
a single frame. A loaded model with a skeleton, two animations blended between
it and a skinning shader; terrain from a generated heightmap; a hundred crystals
from a hand-built mesh in one instanced draw; their bones through rlgl. The
scene goes through a canvas and a post-processing shader, with a HUD over that,
raygui over that, and a sound and music underneath.

**None of it is a file in the repository.** The sounds are WAVs the program
writes byte by byte and hands to raylib's own decoder, the textures are
generated, and the rigged model is an IQM that `examples/raylib/rig.ts` writes from
flat arrays and a table of keyframe poses. An example runs from a clone with no
assets beside it. `benchmarks/raylib/golden.sh` is what holds all of it: 193 checks
on the pixels, the maths and the interaction, plus the allocation count and a
type-check of every example. `docs/design/raylib.md` is the rest of it: what is
refused and why.

## WebAssembly

`import * as m from "./add.wasm"` reads the module and compiles it. The bytes
are on disk when the compiler runs, so the type section says what every export
takes and answers: `m.add(1, 2)` is a direct call to a native symbol, typed
without an `any` anywhere, and nothing of the module survives to run time.
There is no engine to start and no warm-up to wait for.

The operand stack is a compile-time list of SSA names, so `local.get 0;
local.get 1; i32.add` is one instruction. `block`, `loop` and `if` become
labels and slots that `mem2reg` turns back into the phi nodes they always were.
Linear memory is the `ArrayBuffer` this runtime already has, so a program
reaches into it with the views it already has and `memory.grow` detaches the
old buffer exactly as node's does. A trap is a `WebAssembly.RuntimeError`
through the same unwinder a `throw` uses, and an ordinary `try` takes one.

`i32`, `f32` and `f64` are a `number` and `i64` is a `bigint`, which is node's
own boundary; mapping an `i64` to a double would lose every value above 2^53
without saying so. A memory export answers a `WebAssembly.Memory`, and a global
export the value it held when the module finished instantiating.

The whole of wasm 2.0 is built, and tail calls, extended constant expressions,
multiple memories, a 64-bit address space, exception handling and threads on
top of it, a threaded module's `wasi.thread-spawn` being a thread of the host.
The vector proposal is LLVM's own vectors: one bitcast and one instruction per
opcode, so a target with the instruction gets the instruction. A `try_table` is
a landing pad and a switch on the tag, through the same unwinder a TypeScript
`throw` uses, and what its clause list does not name is raised again rather
than swallowed, which is what keeps a trap uncatchable.

What is not built is refused by name and by byte offset, which is the same
contract the TypeScript side holds to; `wasm-objdump` puts an instruction next
to the offset. `docs/design/wasm.md` is the list of what is refused and what
was already decided about each.

`node:wasi` is complete for `wasi_snapshot_preview1`. The preopens table is the
sandbox: a module reaches nothing it cannot name from a descriptor it was
given, an absolute path is refused, and a `..` that would climb past the root
is refused rather than followed. A WASI 0.2 or 0.3 component is read the
same way: its instances are linked where the program is compiled, its
`wasi:*` imports are lowered onto the same host, `start` calls its
`wasi:cli/run`, and `handle` hands one exporting `wasi:http/handler` a
`Request` and answers its `Response`, a component's own `wasi:http/client`
going out through `fetch`. There is one host and three ABIs over it:
preview 1's flat calls, 0.2's resources and pollables, and 0.3's subtasks,
streams, futures and waitable sets, the last of which the reader drives
while the guest is inside a call. Every program this compiler builds for
`wasm32-wasip2` and `wasm32-wasip3` is fed back through it.

A module's own imports are bound where the program is compiled.
`(import "./env.ts" "log")` names a file, node's ESM integration resolving
a module's import names as specifiers relative to the `.wasm`. The reader
binds the import to that file's export: a function through the thunk
every named function has, under the number boundary an export has, and a
memory to the `WebAssembly.Memory` the file made with
`new WebAssembly.Memory({ initial: 1 })`. The instance is made at the head
of the file that imports it, after the file it imports from has run. An
export answering more than one value answers the tuple its results spell,
which is the array node answers. An imported table or global is refused by
name.

Against node, the call boundary is eleven times faster and a one-shot run
twice; a hot loop is a tie, which is the honest answer, since an optimiser and
a warm JIT reach the same code. `benchmarks/micro/wasm.ts` is the measurement
and `benchmarks/micro/wasm.mjs` beside it is the engines' half. A module
whose bytes arrive at run time is refused, and `docs/design/wasm.md` has
the measurement behind that: wasmtime's C API reaches the reader's loop,
is eight hundred times slower across the boundary, and puts 35 MB into a
binary that starts it; wasm3 is 272 KB and thirteen times slower on the
loop. What decides it is that the exports of bytes the compiler never saw
have no types.

The other direction is `--target wasm32-wasip1`, above, and the reader is
what tests it: the gate imports every module the target builds into a native
program and holds that to node too. Running the compiler's own output through
its own reader found three faults the hand-written fixtures had not, all
fixed; `docs/design/wasm.md` names them.

## instanceof

The hierarchy settles most of these where they are written. A value already
typed as a `Circle` is one, and a value of an unrelated class can never become
one, so both fold to a constant. What is left is a value typed as a base that
might be a subclass, and there the whole program is in hand: every class that
answers yes is known, so the test is an identity comparison against their
vtables rather than a walk up a chain or a name lookup.

Taking that branch narrows the value, which is what makes a subclass's own
members reachable from a base-typed one. `null` is not an instance of anything,
so a type that admits it keeps a test where a type that does not pays nothing.

## Property order

`for...in`, `Object.keys`, `Object.values` and `Object.entries` have to agree
on an order, and JavaScript's is not the order a static layout wants. An
object's properties enumerate integer-like keys first and ascending, then the
rest in the order they were written, while a layout sorts them so that
`{x, y}` and `{y, x}` share one set of field offsets. Both orders are kept: the
layout decides where a field lives and the written order decides what these
four answer.

One layout can only carry one such order, so two spellings of the same
properties, or an optional property that may never have been assigned, leave a
question with two right answers. Each is a compile error naming the property
rather than a plausible wrong list.

## What the types buy

[docs/design/optimisations.md](docs/design/optimisations.md) is the detailed
version. In short:

1. **Representation selection.** A demotion fixpoint decides, for every
   `number`-typed variable, parameter, return and field, whether it lives as
   `i64` or `double`. `fib` compiles to `define i64 @fib(i64)`.
2. **Bounds-check elimination.** `for (let i = 0; i < a.length; i++) a[i]`
   emits no check, so the loop vectorises.
3. **Escape analysis.** A `const p = new Point(...)` used only for field access
   gets an `alloca`; SROA then deletes it.
4. **TBAA from nominal class types.** Array headers, array payloads, strings and
   each class field get distinct alias nodes, so LICM can hoist a length and a
   data pointer out of a loop that writes elements.
5. **Top-level bindings that no function references** become `main` locals
   rather than module globals, so accumulators stay in registers.
6. **Rope strings** and a **bump allocator** in the runtime.

## Benchmarks

### What a compiled program costs to start and to hold

The thing an ahead-of-time compiler decides that an engine cannot. Nothing is
parsed, no bytecode is produced and no heap is warmed: the process is an
ordinary executable whose entry point runs the program's first statement.

`benchmarks/startup.sh`, 300 runs on Linux x86_64, built `--release`, against
Bun `1.5.0` (script, `bun build --compile`, and `bun build --compile --aot --trim`)
and Node `v27.0.0-alpha.0.4.0`. The OS `fork+exec` floor on this host is `0.16 ms`.

| target | binary / runtime size | median cold start | net above `fork+exec` | vs `ferrits` (wall / net) |
|---|---:|---:|---:|---:|
| **ferrits** (`--release`) | **14.1 KB** (`14,112 B` / `13.8 KiB`) | **0.24 ms** | **80 µs** | **1× / 1×** |
| Bun `1.5.0` (`bun build --compile --aot --trim`) | 19.4 MB (`1,374×`) | 0.94 ms | 0.78 ms | 3.9× / 9.8× |
| Bun `1.5.0` (`bun build --compile`) | 161.1 MB | 1.04 ms | 0.88 ms | 4.3× / 11× |
| Bun `1.5.0` (script) | 159.2 MB | 1.11 ms | 0.95 ms | 4.6× / 12× |
| Node `v27.0.0-alpha.0.4.0` | 162.4 MB | 16.89 ms | 16.73 ms | 70× / 209× |

The size column is what a deployment carries. For `ferrits` it is the whole
standalone executable with only reachable C sysroot slices linked in (`14.1 KB`);
for `bun build --compile --aot --trim` it is the trimmed AOT single-file
executable (`19.4 MB`, `1,374×` larger), and for `bun` (script) and `node` it is
the installed runtime required on the host (`159.2 MB` and `162.4 MB`).

### HTTP server throughput & efficiency

`benchmarks/server/run.sh` (pipelined `d=16`) and `benchmarks/server/instructions.sh`
(`node:http` hardware counters via `perf`) on Linux x86_64 against Bun `1.5.0`
and Node `v27.0.0-alpha.0.4.0`:

| `node:http` per-request efficiency | instructions/req | cycles/req | peak RSS |
|---|---:|---:|---:|
| **ferrits** | **11,408** | **4,910** | **10.2 MB** |
| Bun `1.5.0` (`bun build --compile --aot --trim`) | 16,454 | 8,301 | 36.9 MB |
| Bun `1.5.0` (`bun build --compile`) | 98,081 | — | 68.1 MB |

| pipelined HTTP (`d=16`) | **ferrits** | Bun `1.5.0` (`--compile --aot --trim`) | Node `v27.0.0-alpha.0.4.0` |
|---|---:|---:|---:|
| `hello` throughput (RSS) | **5.24M req/s** (`5.7 MiB`) | 449k req/s (`27.5 MiB`) | 267k req/s (`136.3 MiB`) |
| `body` throughput (RSS) | **2.94M req/s** (`5.8 MiB`) | 363k req/s (`31.9 MiB`) | 205k req/s (`142.7 MiB`) |

### Domain suites (vs Bun `1.5.0` & Node `v27.0.0-alpha.0.4.0`)

Measured on Linux x86_64 against Bun `1.5.0` and Node `v27.0.0-alpha.0.4.0`:

| suite | **ferrits** | Bun `1.5.0` | Node `v27.0.0-alpha.0.4.0` | notes |
|---|---:|---:|---:|---|
| `node:sqlite` (`sqlite_insert`) | **16 ms** | up to 2× slower | — | Matches hand-written C (`17 ms`) |
| `node:ffi` | **129 ms** | 223 ms | 359 ms | Direct LLVM C-ABI call lowering |
| `node:crypto` | **172 ms** | 191 ms | 274 ms | BoringSSL one-shot & streaming digests |
| Dispatch / Objects / Values / Heap | **5/5 heap, 5/5 values, 10/10 dispatch, 6/6 objects** | up to 5× slower | — | Sweeps Bun `1.5.0` (incl. `--compile --aot --trim`) on both instructions and RSS |

Where Bun `1.5.0` is strong, the numbers stay visible rather than hidden: Bun `1.5.0`'s
native SIMD/JSC `JSON.parse` and `JSON.stringify` path is highly optimised and
competitive on pure JSON workloads.

### Perry's 16-benchmark suite (historical Apple Silicon cross-compiler snapshot)

Perry's own benchmark suite, vendored unchanged in `benchmarks/suite`
(MIT, see `benchmarks/NOTICE`), so the comparison runs on their definitions
rather than a transcription. Measured in an earlier Apple silicon snapshot
(macOS 26.6) against `perry 0.5.1220`, `scriptc 0.0.35`, and the host's
installed Node and Bun. Each cell is the median of 7 runs of the
millisecond figure the benchmark prints itself. Lower is better.

| benchmark | ferrits | ferrits `--fast-math` | perry | scriptc | node | bun |
|---|---:|---:|---:|---:|---:|---:|
| loop_overhead | **0** | 0 | 68 | 68 | 53 | 33 |
| array_write | **1** | 1 | 1 | 57 | 6 | 4 |
| array_read | **7** | 2 | 68 | 49 | 8 | 8 |
| fibonacci | **254** | 255 | 256 | 770 | 625 | 425 |
| math_intensive | 40 | 11 | 39 | 37 | 30 | **29** |
| object_create | **0** | 0 | 4 | 2 | 4 | 4 |
| string_concat | **0** | 1 | 2 | 87 | 4 | 1 |
| method_calls | **0** | 0 | 2042 | 19 | 9 | 7 |
| nested_loops | **14** | 2 | 121 | 73 | 20 | 25 |
| prime_sieve | **2** | 2 | 484 | 48 | 6 | 7 |
| binary_trees | **0** | 0 | 7 | 6 | 10 | 7 |
| factorial | **22** | 26 | 1318 | 1273 | 74 | 77 |
| closure | **0** | 0 | 38 | 39 | 39 | 36 |
| mandelbrot | **17** | 16 | 20 | 18 | 20 | 21 |
| matrix_multiply | **13** | 17 | 1679 | 115 | 34 | 31 |
| loop_data_dependent | **200** | 112 | 1326 | n/a | 199 | 199 |

Counting the default column only (no `--fast-math`), against each engine over
the 16 timed benchmarks:

| versus | wins | ties | losses |
|---|---:|---:|---:|
| perry | 14 | 1 | 1 |
| scriptc | 14 | 0 | 1 (plus 1 it cannot compile) |
| node | 14 | 1 | 1 |
| bun | 14 | 1 | 1 |

The single loss in every column is `math_intensive`, and `--fast-math` turns it
into a 3x win. `scriptc` rejects `17_loop_data_dependent`.

Binary size for `05_fibonacci.ts`: ferrits 36 KB, scriptc 398 KB, perry 7.9 MB.

Every one of the 17 programs compiles, and `just verify` checks that
all 17 produce byte-identical output to node, floating point included.

### A JSON API, which is the thing an engine is for

`benchmarks/todo/run.sh`. Three routes, a request body, a `JSON.parse` of it, a
store and a document written back. Every engine runs the same TypeScript file,
`node:http` being node's own surface on all three; the fourth is axum over
hyper and tokio, given one worker thread because the JavaScript servers are
single-threaded and giving one side every core is not a comparison. Before the
numbers, a fixed sequence of requests goes to each engine and the answers are
compared. 64 connections, Linux, one idle machine.

| route | | ferrits | axum | bun | node |
|---|---|---:|---:|---:|---:|
| `GET /todos` | req/s | **469,034** | 346,125 | 248,347 | 186,313 |
| | req/s pipelined | **1,578,488** | 656,367 | 260,424 | 217,897 |
| | p50 us | **132** | 183 | 240 | 336 |
| | p99 us | **187** | 244 | 542 | 434 |
| `GET /todos/3` | req/s | **547,436** | 427,007 | 287,442 | 213,171 |
| `POST /todos` | req/s | **481,988** | 360,461 | 220,328 | 165,823 |
| | p99 us | **181** | 210 | 513 | 522 |
| peak RSS | KiB | 7,932 | **5,528** | 122,884 | 179,448 |

Reading a body and answering JSON is faster than axum by a third at one request
in flight and by two and a half times when the client pipelines, and the
process holds fifteen to twenty times less memory than either JavaScript
engine. The one column axum wins is resident size, by about a megabyte, which
is one chunk of the bump allocator.

For the fresh `benchmarks/server/run.sh` (`d=16` pipelined) and
`benchmarks/server/instructions.sh` numbers against Bun `1.5.0`
(`--compile --aot --trim`) and Node `v27.0.0-alpha.0.4.0`, see the HTTP server
throughput & efficiency tables above.

`benchmarks/server/load.c` is the client for both, and it exists because the
installed generators cannot saturate a server on one machine: `oha` at 64
connections burns 147% of a core keeping a server at 74% of one, and everything
then answers within 3% of everything else. It decodes both response framings,
because node answers `writeHead` followed by `end(body)` chunked, and it times
every response into a histogram rather than sampling one.

### `JSON.parse` and `JSON.stringify`

`benchmarks/json/run.sh`, against `serde_json`, Bun `1.5.0`, and Node
`v27.0.0-alpha.0.4.0` on Linux x86_64. Every engine reads the same corpus off
disk, so what is compared is the parse and serialisation. Milliseconds for the
inner loop, lower is better.

| case | ferrits | bun 1.5.0 | node 27 | serde_json |
|---|---:|---:|---:|---:|
| a page of records, parsed (`parse_api`) | **109** | 143 | 331 | 486 |
| a page of records, typed (`parse_typed`) | **125** | 142 | 332 | 262 |
| a feed of text, parsed (`parse_text`) | **103** | 184 | 184 | 417 |
| a table of readings, parsed (`parse_num`) | **478** | 508 | 721 | 952 |
| a document written back out (`write_unknown`) | **57** | 63 | 152 | 125 |
| both halves together (`roundtrip`) | **181** | 212 | 485 | 617 |

The reader is one pass with the containers on an explicit stack rather than the
C one, so nesting costs no frame. Per-depth object shape templates with SIMD
predicted-key matching (`"<key>":`) skip hash probing on repeated record shapes,
pre-reserved source refcount budgets eliminate per-string-view atomic bumps,
and pre-quoted 16-byte-padded interned keys turn property writes into branchless
SIMD/SWAR copies. Numbers go through an inline Eisel-Lemire fast path
(`runtime/tests/dec2flt_test.c` holds that against `strtod` over two million
values), sweeping **6/6 JSON benchmarks** against Bun `1.5.0`, Node `27`, and
`serde_json` (**3.44× faster** than `serde_json` on roundtrip and **4.47×** on
`parse_api`).

### The node surface a command-line program is written against

`benchmarks/micro/run.sh`, which generates the input a case declares and feeds
every engine the same bytes. Milliseconds for the inner loop, lower is better.

| case | ferrits | bun | node | what it does |
|---|---:|---:|---:|---|
| `nodepath` | **34** | 72 | 133 | `join`, `resolve`, `basename`, `dirname`, `extname`, `normalize`, `relative` over six paths |
| `readline` | **8** | 55 | 28 | 300,000 lines off standard input, one `for await` |
| `nodeproc` | **10** | 14 | 90 | `process.env`, `pid`, `arch`, `platform`, `hrtime` and `hrtime.bigint` |
| `nodefs` | **19** | 28 | 42 | `existsSync`, `statSync`, `openSync`, `fstatSync`, `closeSync`, `readdirSync` |

Two of these are worth reading rather than glancing at.

`nodepath` was 264 ms before it was measured, which is worse than both engines.
Three quarters of that was system time: `join` alone was an array for its
segments, a string for the concatenation and a string for the normalised
answer, so a loop that keeps nothing was asking the kernel for memory. Every
path is now built in a buffer on the stack and allocated once, and a call whose
arity the compiler knew passes its segments rather than packing them.

`nodefs` is the narrowest win and cannot be much wider: six syscalls an
iteration and thirteen of its nineteen milliseconds are the kernel's. What the
three differ in is what each wraps around the same `stat`, which is six
milliseconds here against bun's fifteen and node's twenty-nine.

### A parallel map, against rayon

`benchmarks/threads/run.sh`. Eight million doubles, twenty-four `Math.sqrt`
steps each, eight threads, and the same checksum from every column because
`sqrt` is correctly rounded everywhere. Milliseconds, lower is better.

| case | ferrits | bun | node | rust + rayon |
|---|---:|---:|---:|---:|
| serial | 322 | 328 | 332 | **158** |
| parallel, eight ways | **43** | 55 | 77 | 20 |
| speedup over its own serial | 7.5x | 6.0x | 4.3x | 7.9x |

A worker here is a `pthread` running an entry point the binary already has:
`new Worker("./w.ts")` names a file the loader resolved while compiling, so
starting one is a thread and a condvar rather than an isolate, a module loader
and a bytecode compiler. That is 0.14 ms against node's 17.9, and a message
round trip is 2.1 microseconds against 4.9. The array is a `SharedArrayBuffer`
and nothing is copied in either direction.

The threading is rayon's, 7.5 of a possible 8. The scalar loop is not: Rust's
serial pass is twice as fast because LLVM vectorises it four lanes at a time,
and here the bounds check on each element and the view's data pointer reloaded
through its header keep the body scalar. That is worth 2x on every typed-array
loop in the project and it is not a threading result.

### Reading the table honestly

- **Zeros are real but they are not throughput.** On `loop_overhead`,
  `object_create`, `string_concat`, `method_calls`, `binary_trees` and
  `closure`, the optimizer proves the loop computes a closed form and emits the
  answer directly. `tests/timing/fold_check.ts` checks this: the same program with 100x
  the iterations still runs in 0 ms and still prints the right total, while node
  takes 155 ms. That is a genuine consequence of AOT plus integer typing, and it
  is also a statement about how fragile these microbenchmarks are.
- **`math_intensive` is the one default-mode loss, and it is a loss to
  everybody.** 40 ms against node's 30 and perry's 39. For reference the same
  kernel in C at `clang -O3` measures 46 ms on this machine, so ferrits is
  already past the C baseline; V8 is doing something specific with the
  reciprocal that neither AOT compiler matches. `--fast-math` gets it to 11 ms.
- **`--fast-math` is opt-in** and changes the last ulp. The default column is
  bit-identical to node everywhere except the documented 2^53 case.
- Different hardware from Perry's published table, so their numbers and these
  are not directly comparable. Everything here was measured in one session on
  one idle machine, which is the comparison that means something.

## Known divergences from TypeScript

- Integers beyond 2^53 are exact rather than rounded, because they are held in
  `i64`. `--strict-f64` disables representation selection entirely and
  reproduces JS semantics. `tests/divergent/int_edge.ts` pins this, and
  `just conformance` asserts both directions.
- Out-of-range array reads trap instead of returning `undefined`. There is no
  `undefined` in this subset. Writing one past the end extends the array, as in
  JS; a larger gap is zero-filled rather than left as holes.
- Writing through an index that is not a whole number stops the program.
  `a[1.5] = v` puts a property named "1.5" on the array in JS and leaves every
  element where it was, and there are no string-keyed properties on an array
  here, so the alternative to a divergence is stopping.
  `tests/divergent/fractional_store.ts` pins it. *Reading* through one
  diverges from nothing: `a[1.5]` is `undefined` exactly as node answers, which
  `tests/conformance/fractional_index.ts` pins.
- `.length` on a string counts UTF-8 bytes, not UTF-16 code units.
- `Math.min`/`max` on non-integers use `llvm.minnum`/`maxnum`, which return the
  non-NaN operand where JS returns NaN.
- No temporal dead zone.
- `+` will not coerce a number to a string unless one side is already a string,
  which is stricter than `tsc`.
- `delete` removes nothing, because every property here has a fixed offset. It
  is a compile error rather than a store of `undefined`, which would leave the
  property in `Object.keys` where JavaScript had dropped it.
- A spread of an array into a call is a compile error: its length is not known
  here, and a variadic ABI would cost every call something. A spread of a tuple
  has a known length and compiles to the fixed-arity call it was.
- `new.target` is the class as a value, and a class is not a value here.

## Where the wall is

TypeScript is not a statically typed language that happens to run on a VM. It is
a type *annotation* layer over JavaScript, and four properties of that make the
general case impossible rather than merely hard.

**1. The types are erased and unsound by design.** `as`, `any`, non-null `!`,
and every `.d.ts` in `node_modules` are unchecked assertions. A compiler that
lays out memory according to a `.d.ts` will segfault the first time the
declaration lies, which is why importing a value from one is an error here
rather than a call into whatever the declaration claimed. That is also why this
compiler reads `any` as `unknown` rather than boxing it: boxing `any` means every value carries a tag, every field access
becomes a dynamic lookup, and you have rebuilt an interpreter. `unknown` is the
same set of values and affords less, so every operation on one has to be tested
for first.

**2. Structural typing has no canonical layout.** `{ x: number, y: number }` and
`{ y: number, x: number }` are the same type to `tsc`, so a monomorphic field
offset is not well-defined without whole-program analysis. Hence object literals
are rejected and `class` is required: a nominal declaration pins an order. This
is also what makes the escape analysis above tractable.

**3. The dynamic semantics are load-bearing in real code.** Prototype mutation,
getters and setters, `Proxy`, `eval`, `new Function("...")`, `with`, and adding
a property after construction all defeat static layout. Each has to be banned
or handled by falling back to a hash-map object model, and the fallback is
where the performance goes.

`arguments` was on that list and is not one of them. What a call passed is the
parameters the signature declares and a count, and both are words the compiler
already has: the count rides on every closure entry, and the array is built
from the parameter locals on entry to a body whose own source names the word.
So it costs one array and one branch per parameter, in the bodies that read it
and nowhere else, with no object model behind it. `Function` as a *type* is the
same mistake one level up: it is TypeScript's way of saying "some function",
and every function goes into one through an adapter that reads the packed
arguments back into the shape the body was compiled for.
[docs/design/types.md](docs/design/types.md) has both.

**4. Closures and objects need collecting.** The largest remaining gap. A
closure outliving its frame needs its captured environment heap-allocated, which
needs escape analysis to do well, and the resulting graph needs collecting. The
choices are a tracing GC (AssemblyScript, Static Hermes, every JS engine),
reference counting with cycle detection, or a Rust-style ownership discipline
that is no longer TypeScript.

The answer taken here is the second, in the shape Koka and Lean 4 use: Perceus
reference counting inserted over the MIR, where liveness decides where a value
is let go. It is the only path; there is no flag and no way to turn it off.
Every counted type carries a count and a kind in its first two words, a store
takes a reference and the last read gives one up, and the allocator recycles
through segregated free lists so that freeing and reallocating the same size
hits the same address.

Every kind of heap value is counted: strings, arrays, iterators, maps, sets,
class instances, structural objects, tuples, closures, the environments they
capture, the cells a captured variable is assigned through, and boxed
optionals. On `wc.ts` over a 5.3 MB input, bytes still live at exit are 808 out
of 76,779,416 allocated, and median peak RSS is 73.5 MB against 100.8 MB for
bun and 179.9 MB for node. Before counting it was 78.7 MB with every one of
those 76 MB still held. No benchmark got slower.

A `throw` releases what the frames it passes through were holding. Unwinding is
table driven, the way clang, gcc, rustc and swiftc all do it: `invoke` and
landing pads, a personality routine, and DWARF call frame information, so a
`try` that does not throw costs nothing and no flag is written before a call.
The personality is `runtime/personality.c` rather than C++'s, because the only
handler this language has takes everything: there is no type to match, and a
hello world that reached libstdc++ for that one function is 42,616 bytes with
it and 17,824 without. `docs/design/unwinding.md` has the measurements.
Twenty thousand throws past a frame holding a string and an array end with 240
bytes live, where the `longjmp` this replaced ended with 3.8 MB.

Only a frame that owns a counted value across a call that can throw gets a pad.
Everything else keeps `nounwind`, which is checked rather than assumed: the
attribute is computed as a fixed point over the call graph, because a function
an exception merely passes through must not claim it either. Across the
benchmark suite that costs nothing measurable.

A store releases what the slot held and takes what arrives, so overwriting an
array element, a field, a global or a captured variable no longer strands the
old value. A slot the runtime hands back is its own business: `Map.set` already
releases what it replaces, and the slot `push` returns was never anything.

An `async` function is a state machine, not a thread. The body is split at
every `await`, what is live across one is spilled into a counted heap frame,
and resuming is an ordinary call, so a task owns no stack and a dropped one
releases what it was holding. A million awaits of a resolved promise run in
9 ms against bun's 21 and node's 26; starting and awaiting a task is 2 ms
against 5 and 10. `function*` is the same machinery driven by `next()` instead
of by the scheduler.

What is missing is worth stating exactly:

- Nothing detects cycles. Two objects that reference each other are never
  released. The intended answer is a compile error naming the field that closes
  the cycle, not a collector, which is possible here only because classes are
  nominal and the whole program is compiled at once.
- The counting is still mostly naive. Two things Perceus asks for are in: an
  object the escape analysis kept in the frame is not counted at all, and a
  parameter a function only reads is borrowed rather than retained, which is
  what keeps ten million method calls at 0 ms. Ownership passing at the
  remaining sites, and reuse, are not.

`ferrits` rejects arrow functions and function values with a specific diagnostic
rather than pretending. That boundary is the honest answer to "can you run
TypeScript natively": you can run a subset that looks like TypeScript, and the
size of that subset is set by how much runtime you are willing to ship.

## Prior art

- **Perry** (`PerryTS/perry`): SWC plus LLVM, a very large Rust codebase, native
  UI toolkits, iOS and Android targets, threads, a GC. Vastly broader than this.
  Their `benchmarks/` directory and `METHODOLOGY.md` are unusually honest about
  what each number means and are worth reading.
- **scriptc** (`vercel-labs/scriptc`): uses the real TypeScript compiler for
  parsing and checking, emits LLVM IR, embeds quickjs-ng behind `--dynamic` for
  the parts that cannot compile statically, and reports static coverage as a
  first-class number. The hybrid is the pragmatic answer to problem 3 above.
- **Porffor** (`CanadaHonk/porffor`): compiles JavaScript ahead of time to C,
  carrying every value as a *pair* of locals, the value and a type tag, so a
  union annotation is the set of tags a slot may hold and the codegen switches
  on it. An annotation is an assertion there: assigning to an annotated local
  is rewritten as `value as T`.
- **AssemblyScript**, **Static Hermes**, **StaticTS/ArkTS**: three more points
  on the same tradeoff curve.

Read together, all of them answer problem 2 the same way, and it is the answer
this compiler has ruled out. Each accepts more source than this one does, and
each does it by having a universal box to fall back to: Perry's NaN-boxed
`f64`, Porffor's tag word, scriptc's embedded quickjs, AssemblyScript's managed
heap. None solves structural typing without a canonical layout; each arranges
never to need one. Refusing the fallback is what leaves this compiler only one
lever, which is making the static answer wider, and what makes its measure a
count of refused constructs rather than a share of programs that run.
`docs/design/types.md` is where that count lives.

## Layout

```
crates/ferrits/src/ty.rs      Ty (the TypeScript type) and Repr (i64 or double)
crates/ferrits/src/loader.rs  module resolution, parsing, one id space, dependency order
crates/ferrits/src/infer/     type check, representation fixpoint, BCE;
               one file per pass
crates/ferrits/src/mir.rs     the mid-level representation
crates/ferrits/src/build/     AST to MIR; the only place that knows about syntax. One file
               per syntactic category, and lower/ for the members whose
               lowering is control flow, one file per surface
crates/ferrits/src/own/       where each allocation lives, what is counted and where,
               and which layouts the cycle collector walks
crates/ferrits/src/verify.rs  invariants checked between passes
crates/ferrits/src/emit.rs    MIR to LLVM IR; contains no type inference
crates/ferrits/src/lib.rs     the compiler as a library; main.rs is the thin binary over it
crates/ferrits/src/api/       the API surface, one file per service; infer and build read it
crates/ferrits/src/wasm/      WebAssembly: the binary decoded, and the LLVM functions a
               module becomes. mod.rs the shapes, parse.rs the format,
               emit.rs the translation, simd.rs the vector proposal,
               host.rs every WASI call and the runtime helper it is
crates/ferrits/src/rt/        the runtime's C surface, one file per service, beside its api/
runtime/       strings (ropes), arrays, bump allocator, printing,
               the loop and its poller, the threadpool, files, sockets, HTTP,
               and the Encoding Standard's decoder
runtime/vendor/  picohttpparser, which is h2o's, and nothing else
benchmarks/    Perry's suite, vendored; run.sh and verify.sh,
               micro/ for what the suite does not reach,
               server/ for the `serve` path, with load.c, the pipelining
               client both server benchmarks drive,
               todo/ for a JSON API against bun, node and axum,
               json/ for the reader and the writer against serde_json,
               modules/ for a generated module graph against node and bun,
               net/, dgram/ and dns/ for the sockets
```

`docs/` is the rest of the documentation, indexed by `docs/README.md`:
`docs/roadmap.md` is what is built, what is declared and refused by name, and
what comes next, with counts `just ledger` generates, and `docs/design/` is one
document per area describing how it works today and why.
