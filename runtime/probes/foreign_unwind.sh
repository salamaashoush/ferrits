#!/usr/bin/env bash
# Does the C++ personality routine run cleanup landing pads for an exception
# that is not a C++ exception, and does a catch-all catch it?
#
# The answer decides how much of an unwinder this compiler has to write. If it
# is yes, `__gxx_personality_v0` can be named in the `personality` clause and
# there is no LSDA to parse and no personality routine to implement, which is
# the only large piece of work in moving off setjmp. JavaScript's `catch` takes
# everything, so type matching never comes up and a catch-all is all that is
# ever needed.
#
# Run it on any platform before trusting the answer there.
#
# The answer was yes, and this compiler writes a personality routine anyway:
# `runtime/personality.c`, for size rather than necessity, because reaching
# libstdc++ for that one function drags its terminate handler in behind it.
# What this probe still settles is the part that made either choice safe, that
# a catch-all needs no LSDA type match and no personality of C++'s to take a
# foreign exception. `nested_foreign_catch.sh` measures the shipped pair.
set -eu
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT

cat > "$work/raise.c" <<'C'
#include <unwind.h>
#include <stdio.h>
static struct _Unwind_Exception ex;
static void cleanup(_Unwind_Reason_Code r, struct _Unwind_Exception *e) { (void)r; (void)e; }
void ts_raise(void) {
  ex.exception_class = 0x54534C4C564D0000ULL;   /* "FERRITS\0\0" */
  ex.exception_cleanup = cleanup;
  printf("no handler, rc=%d\n", (int)_Unwind_RaiseException(&ex));
}
C

# The destructor stands in for what a cleanup landing pad would release, and
# `catch (...)` for what a `try` in the program would compile to.
cat > "$work/probe.cpp" <<'CPP'
#include <cstdio>
extern "C" void ts_raise();
struct Guard { ~Guard() { std::puts("cleanup ran"); } };
static void middle() { Guard g; ts_raise(); std::puts("unreachable"); }
int main() {
  try { middle(); }
  catch (...) { std::puts("catch-all caught a foreign exception"); }
  std::puts("done");
  return 0;
}
CPP

cc=${FERRITS_CLANG:-clang}
"$cc" -c "$work/raise.c" -o "$work/raise.o"
"${cc}++" "$work/probe.cpp" "$work/raise.o" -o "$work/probe"
out=$("$work/probe")
echo "$out"

# On arm64 macOS this prints both lines and needs no flag beyond the default
# link: the unwinder and the C++ personality are both in libSystem.
case "$out" in
  *"cleanup ran"*"catch-all caught a foreign exception"*)
    echo "OK: a foreign exception runs cleanups and is caught by a catch-all" ;;
  *)
    echo "NOT OK: this platform needs its own personality routine" >&2; exit 1 ;;
esac
