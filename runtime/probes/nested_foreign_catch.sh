#!/usr/bin/env bash
# How a catch-all landing pad should take a foreign exception, and who frees
# the `_Unwind_Exception` header afterwards.
#
# `foreign_unwind.sh` proves a catch-all catches one. It does not cover the
# shape JavaScript reaches constantly: `catch (e) { throw e }`, where a second
# exception is raised while the handler for the first is still running. Three
# candidate pads, one per variant below, and the answer decides `emit.rs`.
#
# Run it on any platform before trusting the answer there.
set -eu
work=$(mktemp -d); trap 'rm -rf "$work"' EXIT
cc=${FERRITS_CLANG:-clang}

cat > "$work/rt.c" <<'C'
#include <unwind.h>
#include <stdio.h>
#include <stdlib.h>

typedef struct { struct _Unwind_Exception hdr; int value; } TsExc;

static int live = 0;
static void cleanup(_Unwind_Reason_Code r, struct _Unwind_Exception *e) {
  (void)r; live--; free(e);
}
static int current = 0;

void ts_raise(int v) {
  TsExc *e = calloc(1, sizeof *e);
  e->hdr.exception_class = 0x54534C4C564D0000ULL;   /* "FERRITS\0\0" */
  e->hdr.exception_cleanup = cleanup;
  e->value = v;
  current = v;
  live++;
  _Unwind_RaiseException(&e->hdr);
  fputs("FAIL: raise returned, no handler found\n", stderr);
  exit(1);
}
int ts_caught(void) { return current; }
void ts_note(const char *s) { puts(s); }
/* The variant that keeps libc++abi's globals out of it entirely. */
void ts_exc_release(void *e) { _Unwind_DeleteException((struct _Unwind_Exception *)e); }
void ts_report_live(void) { printf("headers still allocated: %d\n", live); }
C

# %ehslot holds the landing pad's { ptr, i32 } so a `resume` in another block
# can read it without threading an SSA value through the graph, which is what
# the emitter does with an alloca in the entry block.
gen() { # <variant> <personality symbol>
  local enter="" leave="" pers="${2:-__gxx_personality_v0}"
  case "$1" in
    paired)    # `__cxa_begin_catch` held across the handler body, as C++ does it
      enter='  %exc = extractvalue { ptr, i32 } %lp, 0
  %adj = call ptr @__cxa_begin_catch(ptr %exc)'
      leave='  call void @__cxa_end_catch()' ;;
    adjacent)  # the same pair, discharged before the body runs
      enter='  %exc = extractvalue { ptr, i32 } %lp, 0
  %adj = call ptr @__cxa_begin_catch(ptr %exc)
  call void @__cxa_end_catch()' ;;
    own)       # the header freed by the runtime, no C++ ABI bookkeeping
      enter='  %exc = extractvalue { ptr, i32 } %lp, 0
  call void @ts_exc_release(ptr %exc)' ;;
  esac
  cat <<LL
declare void @ts_raise(i32)
declare i32 @ts_caught()
declare void @ts_note(ptr)
declare void @ts_exc_release(ptr)
declare void @ts_report_live()
declare i32 @${pers}(...)
declare ptr @__cxa_begin_catch(ptr)
declare void @__cxa_end_catch()
declare i32 @printf(ptr, ...)

@fmt = private constant [11 x i8] c"caught %d\0A\00"
@mid = private constant [12 x i8] c"cleanup ran\00"

; A frame with something to release: the cleanup pad is the only place the
; release can run, and it must not stop the exception.
define void @middle(i32 %v) personality ptr @${pers} {
entry:
  %ehslot = alloca { ptr, i32 }
  invoke void @ts_raise(i32 %v) to label %ok unwind label %pad
ok:
  ret void
pad:
  %lp = landingpad { ptr, i32 } cleanup
  store { ptr, i32 } %lp, ptr %ehslot
  call void @ts_note(ptr @mid)
  %r = load { ptr, i32 }, ptr %ehslot
  resume { ptr, i32 } %r
}

; try { middle(1) } catch (e) { throw 2 }  -- the second raise happens while
; this handler is still running, which is the shape being tested.
define void @inner() personality ptr @${pers} {
entry:
  invoke void @middle(i32 1) to label %ok unwind label %pad
ok:
  ret void
pad:
  %lp = landingpad { ptr, i32 } catch ptr null
$enter
  %v = call i32 @ts_caught()
  %f = getelementptr [11 x i8], ptr @fmt, i64 0, i64 0
  call i32 (ptr, ...) @printf(ptr %f, i32 %v)
  call void @ts_raise(i32 2)
  unreachable
}

define i32 @main() personality ptr @${pers} {
entry:
  invoke void @inner() to label %ok unwind label %pad
ok:
  ret i32 0
pad:
  %lp = landingpad { ptr, i32 } catch ptr null
$enter
  %v = call i32 @ts_caught()
  %f = getelementptr [11 x i8], ptr @fmt, i64 0, i64 0
  call i32 (ptr, ...) @printf(ptr %f, i32 %v)
$leave
  call void @ts_report_live()
  ret i32 0
}
LL
}

"$cc" -c "$work/rt.c" -o "$work/rt.o"
# The project's own personality, which is what `emit.rs` names now. Built from
# the runtime rather than copied, so a change there is measured here.
"$cc" -std=c23 -c "$(dirname "$0")/../personality.c" -o "$work/pers.o"
# Which library `__gxx_personality_v0` lives in differs by platform: libc++abi
# beside libSystem on macOS, libstdc++ on Linux, where libc++abi is a package
# nobody has a reason to install. Hardcoding the macOS answer is why this probe
# could not run on Linux at all.
case "$(uname -s)" in Darwin) CXXABI=-lc++abi ;; *) CXXABI=-lstdc++ ;; esac
status=0
ok_variants=""
for v in paired adjacent own ours; do
  # `ours` is the `own` pad again under `tsi_personality`, which is the pair
  # the compiler actually emits. The three before it are what C++ would do.
  case "$v" in
    ours) gen own tsi_personality > "$work/$v.ll"; libs="$work/pers.o" ;;
    *)    gen "$v" > "$work/$v.ll";               libs="$CXXABI" ;;
  esac
  if ! "$cc" "$work/$v.ll" "$work/rt.o" $libs -o "$work/$v" 2>"$work/err"; then
    echo "$v: did not build"; head -5 "$work/err"; status=1; continue
  fi
  out=$("$work/$v" 2>&1) && rc=0 || rc=$?
  echo "--- $v (exit $rc)"
  echo "$out" | sed 's/^/    /'
  case "$rc:$out" in
    0:*"cleanup ran"*"caught 1"*"caught 2"*"headers still allocated: 0"*)
      echo "    OK"; ok_variants="$ok_variants $v" ;;
    *) echo "    NOT OK" ;;
  esac
done

echo
echo "usable variants:$ok_variants"
case "$ok_variants" in
  *ours*) echo "OK: the runtime frees the header itself, under its own personality" ;;
  *own*) echo "NOT OK: the C++ personality takes this pad and tsi_personality does not" >&2; status=1 ;;
  *) echo "NOT OK: this platform needs one of the __cxa_* variants" >&2; status=1 ;;
esac
exit $status
