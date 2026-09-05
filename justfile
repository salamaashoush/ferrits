# Every gate this project holds itself to, in one place.
#
# `just check` is the inner loop and `just ready` is what a commit needs. Both
# run every group at once through `gate/`, the runner under `cargo gate`;
# the rest are the same groups on their own, for when you know which one
# your change can break. `crates/gate/README.md` is the design and the numbers.

_default:
    @just --list --unsorted

[doc("Build the compiler, and the runtime it carries")]
build:
    cargo build --release

# Every group, with programs built at the default `-O1`, which builds twenty
# times faster than `--release` and runs the same. Under a minute warm.
[doc("The inner loop: every check, programs built -O1")]
check *ARGS:
    cargo gate check {{ARGS}}

# The same groups with every program built `--release`, which is `-O3` with
# cross-module inlining and is what ships, plus the container gate. The
# refcount dup and drop that LTO inlines is exactly the code `rc` is about,
# so a commit is held to this one.
[doc("The gate: every check, programs built --release")]
ready *ARGS:
    cargo gate ready {{ARGS}}

# `unsafe_code` is forbidden and every clippy lint denied, both in Cargo.toml,
# so this fails rather than warns. The runner too, being a workspace member.
[doc("Lint the compiler and the runner")]
clippy:
    cargo clippy --release --all-targets --workspace

[doc("Check the runtime ABI against what declares it")]
abi:
    cargo gate run abi

[doc("Every program's output and exit status are node's; every example clean under tsc")]
conformance:
    cargo gate run conformance tsc

# The old name, kept: `test.sh` and `conformance.sh` were one comparison in
# two scripts and are one group now.
[doc("Alias of `conformance`")]
test:
    cargo gate run conformance tsc

[doc("Each type-system construct against tsc, and what is still refused")]
types:
    cargo gate run types

[doc("Every program compiled twice, once with --rc-check")]
rc:
    cargo gate run rc

[doc("Live bytes at exit are flat in the turn count")]
leaks:
    cargo gate run leaks

[doc("The IR through the LLVM verifier at -O0, -O2 and -O3")]
ir:
    cargo gate run ir

[doc("The same source, compiled twice, is the same module and the same binary")]
reproducible:
    cargo gate run reproducible

[doc("`node:test` and `tsllvm test`, against node running the same files")]
testrunner:
    cargo gate run testrunner

[doc("The C tests for the runtime's memory operations")]
runtime:
    cargo gate run runtime

[doc("Every example under the address and UB sanitisers")]
sanitize:
    cargo gate run sanitize

[doc("Every threaded example under the thread sanitiser")]
tsan:
    cargo gate run tsan

# node has no `tsllvm:tui`, so the gate holds the bytes: golden escape
# streams per scene, in three builds, plus grapheme widths and every TERM.
[doc("The terminal: golden escape streams, grapheme widths, every TERM")]
tui:
    cargo gate run tui

[doc("Rewrite the terminal golden files from the scenes")]
tui-update:
    cargo gate tui-update

[doc("Every benchmark byte-identical to node")]
verify:
    cargo gate run verify

[doc("Value-style code allocates nothing")]
values:
    cargo gate run values

[doc("Node-API: an addon linked while compiling, byte-identical to node")]
napi:
    cargo gate run napi

[doc("What postgres refuses about a program, decided while compiling")]
pg:
    cargo gate run pg

# Three of the programs here open a window, because a GL context needs one
# whether or not anything is drawn where a person can see it. The gate runs
# the half that needs no screen; this is the whole of it.
[doc("The pixel gate for `tsllvm:gfx`; opens windows, skips with no display")]
gfx:
    ./benchmarks/gfx/golden.sh
    ./benchmarks/gfx/golden.sh --rc-check

# Everything here is developed on macOS, so the epoll branch and the feature
# macros glibc needs rot silently. `ready` runs this where the host is not
# already Linux on glibc; asking for it by name runs it anywhere.
[doc("The same runtime, compiled and run on linux in a container")]
linux:
    ./runtime/tests/linux/run.sh --force

# Generated rather than grepped, because `crates/tsllvm/src/api/` is not the whole surface:
# every member is probed by compiling a program that reaches it.
[doc("The ECMAScript surface, probed member by member; writes es/LEDGER.md")]
ledger: build
    ./es/ledger.py

# Instructions retired and the inner-loop milliseconds, against node, bun and
# the last saved baseline. `just bench --save main` pins a baseline;
# `just bench --against main` compares to it. `just bench --help` for the rest.
[doc("The benchmarks, measured and compared to a baseline")]
bench *ARGS:
    cargo gate bench {{ARGS}}

[doc("What one frame costs; needs a quiet machine to mean anything")]
tui-bench:
    ./benchmarks/tui/bench.sh
    ./benchmarks/tui/fps.sh

[doc("Peak RSS and bytes live at exit, against bun and node")]
memory:
    ./benchmarks/memory.sh

# Minutes rather than seconds, so it is not in `ready`.
[doc("The API under sustained load: drift, CPU per request and memory")]
soak minutes="2":
    MINUTES={{minutes}} ./benchmarks/todo/soak.sh

[doc("What the gate remembers between runs, and `just cache clear`")]
cache *ARGS:
    cargo gate cache {{ARGS}}

[doc("Delete build output")]
clean:
    cargo clean
