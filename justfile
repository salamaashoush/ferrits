# Every gate this project holds itself to, in one place.
#
# `just ready` is the one to run before a commit. The rest are the same checks
# on their own, for when you know which one your change can break.

_default:
    @just --list --unsorted

[doc("Build the compiler")]
build:
    cargo build --release

# `unsafe_code` is forbidden and every clippy lint denied, both in Cargo.toml,
# so this fails rather than warns.
[doc("Lint the compiler")]
clippy:
    cargo clippy --release --all-targets

# The runtime's C surface and the struct layouts, against the table the emitter
# writes its `declare` lines from. Neither half reads the other, so nothing
# else looks at both.
[doc("Check the runtime ABI against what declares it")]
abi: build
    ./target/release/tsllvm abi-check

# Byte-identical to node in both representation modes, and the IR through the
# LLVM verifier at -O0, -O2 and -O3.
[doc("Differential test against node")]
test:
    ./test.sh

[doc("Every example against bun, node and tsc --strict")]
conformance:
    ./conformance.sh

# `--rc-check` poisons a freed block and traps at the mistake rather than
# several seconds later.
[doc("Every program compiled twice, once with --rc-check")]
rc:
    ./rc-test.sh

[doc("The C tests for the runtime's memory operations")]
runtime:
    ./runtime/tests/run.sh

# Everything here is developed on macOS, so the epoll branch and the feature
# macros musl needs rot silently. Two bugs that exist only there have already
# been found this way, one of which stopped the runtime compiling at all.
[doc("The same runtime, compiled and run on linux in a container")]
linux:
    ./runtime/tests/linux/run.sh

[doc("Every benchmark byte-identical to the reference engine")]
verify:
    ./benchmarks/verify.sh

# Slower than the rest put together, and the only thing here that sees
# undefined behaviour, which is about values rather than the shapes a warning
# can check.
[doc("Every example under the address and UB sanitisers")]
sanitize: build
    #!/usr/bin/env bash
    set -uo pipefail
    bad=0
    # A directory of its own, because a fixed path makes this recipe collide
    # with another run of itself: the second build overwrites the binary the
    # first is about to run, and what comes out is a missing file or a program
    # from the wrong source, both of which read as a regression in whatever
    # example was unlucky.
    work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
    for f in examples/*.ts examples/conformance/*.ts examples/async/*.ts \
             examples/extensions/*.ts examples/modules/*/main.ts \
             examples/timing/*.ts; do
      [ -f "$f" ] || continue
      # A file this compiler declines on purpose. The engines run it, and
      # `conformance.sh` is where that is checked.
      grep -q '^// engines-only:' "$f" && continue
      if ! ./target/release/tsllvm build --sanitize "$f" -o "$work/san" 2>"$work/err"; then
        echo "FAIL  $f (compile)"; head -3 "$work/err"; bad=1; continue
      fi
      out=$("$work/san" 2>&1); got=$?
      # A program whose observable is a non-zero exit says so at the top of the
      # file. What is being looked for here is a sanitiser report, which is on
      # stderr either way; the status is only how the ordinary programs say
      # they were fine.
      want=$(sed -n 's|^// exits: *\([0-9]*\).*|\1|p' "$f" | head -1)
      want=${want:-0}
      if [ "$got" != "$want" ]; then
        echo "FAIL  $f (exit $got, expected $want)"
        echo "$out" | grep -E 'runtime error|ERROR: |SUMMARY' | head -4; bad=1
      elif echo "$out" | grep -qE 'runtime error|ERROR: AddressSanitizer'; then
        echo "FAIL  $f"; echo "$out" | grep -E 'runtime error|ERROR: |SUMMARY' | head -4; bad=1
      fi
    done
    [ $bad -eq 0 ] && echo "sanitizers clean"
    exit $bad

[doc("The timing table; needs a quiet machine to mean anything")]
bench runs="7":
    RUNS={{runs}} ./benchmarks/run.sh

[doc("Peak RSS and bytes live at exit, against bun and node")]
memory:
    ./benchmarks/memory.sh

[doc("The gate: everything that must pass before a commit")]
ready: clippy abi test conformance rc runtime linux verify sanitize
    @echo "ready"

[doc("Delete build output")]
clean:
    cargo clean
