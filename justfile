# Every gate this project holds itself to, in one place.
#
# `just check` is the inner loop and `just ready` is what a commit needs. Both
# run every group at once through the runner under `crates/gate/`, which is
# `cargo gate`; a group's own recipe is the same check on its own, for when
# you know which one your change can break. `crates/gate/README.md` is the
# design and the numbers.

_default:
    @just --list

# ------------------------------------------------------------------ building

[group("build")]
[doc("Build the compiler, and the runtime and library it carries")]
build:
    cargo build --release

# `unsafe_code` is forbidden and every clippy lint denied, both in the root
# `Cargo.toml`, so this fails rather than warns. The runner too, being a
# workspace member.
[group("build")]
[doc("Lint every crate, every lint denied")]
clippy:
    cargo clippy --release --all-targets --workspace

[group("build")]
[doc("Delete build output")]
clean:
    cargo clean

# ------------------------------------------------------------------ the gate

# Every group, with programs built at the default `-O1`, which builds twenty
# times faster than `--release` and runs the same. Under a minute warm.
[group("gate")]
[doc("The inner loop: every check, programs built -O1")]
check *ARGS:
    cargo gate check {{ARGS}}

# The same groups with every program built `--release`, which is `-O3` with
# cross-module inlining and is what ships, plus the container gate. The
# refcount dup and drop that LTO inlines is exactly the code `rc` is about,
# so a commit is held to this one.
[group("gate")]
[doc("What a commit needs: every check, programs built --release")]
ready *ARGS:
    cargo gate ready {{ARGS}}

[group("gate")]
[doc("What the gate remembers between runs; `just cache clear` forgets it")]
cache *ARGS:
    cargo gate cache {{ARGS}}

# ---------------------------------------------------------- one group at a time

[group("checks")]
[doc("The runtime's C surface against the table the emitter declares from")]
abi:
    cargo gate run abi

[group("checks")]
[doc("Every #[test] in the workspace")]
unit:
    cargo gate run unit

[group("checks")]
[doc("Every program's output and exit status are node's; every example clean under tsc")]
conformance:
    cargo gate run conformance tsc

[group("checks")]
[doc("Real-world TypeScript corpus (upm, std-env, hono-app, zod-mini) zero-regression check")]
corpus:
    cargo gate run corpus

alias test := conformance

[group("checks")]
[doc("Each type-system construct against tsc, and what is still refused")]
types:
    cargo gate run types

[group("checks")]
[doc("Every program compiled twice, once with --rc-check")]
rc:
    cargo gate run rc

[group("checks")]
[doc("Live bytes at exit are flat in the turn count")]
leaks:
    cargo gate run leaks

[group("checks")]
[doc("The IR through the LLVM verifier at -O0, -O2 and -O3")]
ir:
    cargo gate run ir

[group("checks")]
[doc("The same source, compiled twice, is the same module and the same binary")]
reproducible:
    cargo gate run reproducible

[group("checks")]
[doc("`node:test` and `ferrits test`, against node running the same files")]
testrunner:
    cargo gate run testrunner

[group("checks")]
[doc("The C tests for the runtime's memory operations")]
runtime:
    cargo gate run runtime

[group("checks")]
[doc("Every example under the address and UB sanitisers")]
sanitize:
    cargo gate run sanitize

[group("checks")]
[doc("Every threaded example under the thread sanitiser")]
tsan:
    cargo gate run tsan

# node has no `ferrits:tui`, so the gate holds the bytes: golden escape
# streams per scene, in three builds, plus grapheme widths and every TERM.
[group("checks")]
[doc("The terminal: golden escape streams, grapheme widths, every TERM")]
tui:
    cargo gate run tui

[group("checks")]
[doc("Rewrite the terminal golden files from the scenes")]
tui-update:
    cargo gate tui-update

[group("checks")]
[doc("Every benchmark byte-identical to node")]
verify:
    cargo gate run verify

[group("checks")]
[doc("Every program as a WebAssembly build under wasmtime and hosted by its own runtime, against node")]
wasm:
    cargo gate run wasm

[group("checks")]
[doc("Every program as a `wasm32-browser` build in headless Chrome, against node; the pixel gate in a page")]
browser:
    cargo gate run browser

[group("checks")]
[doc("Value-style code allocates nothing")]
values:
    cargo gate run values

[group("checks")]
[doc("Node-API: an addon linked while compiling, byte-identical to node")]
napi:
    cargo gate run napi

[group("checks")]
[doc("What postgres refuses about a program, decided while compiling")]
pg:
    cargo gate run pg

# Three of the programs here open a window, because a GL context needs one
# whether or not anything is drawn where a person can see it. The gate runs
# the half that needs no screen; this is the whole of it.
[group("checks")]
[doc("The pixel gate for `ferrits:raylib`; opens windows, skips with no display")]
raylib:
    ./benchmarks/raylib/golden.sh
    ./benchmarks/raylib/golden.sh --rc-check

# Everything here is developed on macOS, so the epoll branch and the feature
# macros glibc needs rot silently. `ready` runs this where the host is not
# already Linux on glibc; asking for it by name runs it anywhere.
[group("checks")]
[doc("The same runtime, compiled and run on linux in a container")]
linux:
    FERRITS_LINUX_FORCE=1 cargo gate run linux

# ---------------------------------------------------------------- measuring

# Instructions retired and the inner-loop milliseconds, against node, bun and
# the last saved baseline. `just bench --save main` pins a baseline and
# `just bench --against main` compares to it; `just bench --help` has the rest.
[group("measure")]
[doc("The benchmarks, measured and compared to a baseline")]
bench *ARGS:
    cargo gate bench {{ARGS}}

[group("measure")]
[doc("Core language performance regression gate")]
performance *ARGS:
    cargo gate ready performance {{ARGS}}

[group("measure")]
[doc("What one frame costs; needs a quiet machine to mean anything")]
tui-bench:
    ./benchmarks/tui/bench.sh
    ./benchmarks/tui/fps.sh

[group("measure")]
[doc("Peak RSS and bytes live at exit, against bun and node")]
memory:
    ./benchmarks/memory.sh

# Minutes rather than seconds, so it is not in `ready`.
[group("measure")]
[doc("The API under sustained load: drift, CPU per request and memory")]
soak minutes="2":
    MINUTES={{minutes}} ./benchmarks/todo/soak.sh

# Generated rather than grepped, because `crates/ferrits/src/api/` is not the
# whole surface: every member node and bun have is probed by compiling a
# program that reaches it, and the `ferrits:` namespace is read off the table.
# Writes `docs/ledger.md`, `site/src/data/ledger.json` and the counts in
# `docs/roadmap.md`. Every probe is cached under the compiler's hash, so a run
# against an unchanged compiler is seconds.
[group("measure")]
[doc("The whole surface, probed member by member; writes docs/ledger.md and the site's data")]
ledger:
    cargo gate ledger

# Where this checker and tsc disagree about what a value may be, site by
# site, over the fixtures or over the programs named. The kinds of value each
# admits are compared rather than the types, a layout and a graph node not
# being the same thing; every site goes to `target/gate/tsdiff.txt`.
[group("measure")]
[doc("Where this checker and tsc disagree about what a value may be")]
tsdiff *entries:
    cargo gate tsdiff {{entries}}

# What each program named is refused for, counted by the line of the compiler
# that refused it rather than by the message, so the rule in the way of the
# most programs is the first row; every line goes to
# `target/gate/refusals.txt` under its rule.
[group("measure")]
[doc("What real programs are refused for, counted by the rule that refused them")]
refusals *entries:
    cargo gate refusals {{entries}}

# The Chrome every page fixture is held to: the current Stable release as
# Google builds it, fetched once per release beside the gate's cache.
[group("checks")]
[doc("Fetch the current Stable Chrome for Testing the page fixtures are held to")]
chrome:
    cargo gate chrome

# The committed ledger against what the compiler answers now; `ready` runs it.
[group("checks")]
[doc("site/src/data/ledger.json is what the compiler answers today")]
ledger-check:
    cargo gate run ledger
