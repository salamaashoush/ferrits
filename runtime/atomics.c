// `Atomics`, of which one member needs no threads.
//
// Everything else on this surface is an operation on memory another thread can
// see, and every count here is thread-local, so the rest is declared in
// `src/api/atomics.rs` and not built. `pause` is different in kind: it is a
// hint to the processor that the caller is spinning, and doing nothing is a
// valid implementation of it. What it buys on a machine that has the
// instruction is a shorter spin and less power, and what it costs a program
// that has no other thread is one instruction.

#include <math.h>

#include "except.h"
#include "rt.h"

// The instruction where the architecture has one. `__has_builtin` rather than
// a compiler version test, and a plain return where neither branch applies:
// this must compile everywhere the runtime does, and a spin hint is advisory
// on every one of them.
static void cpu_pause(void) {
#if defined(__x86_64__) || defined(__i386__)
#if defined(__has_builtin)
#if __has_builtin(__builtin_ia32_pause)
  __builtin_ia32_pause();
#endif
#endif
#elif defined(__aarch64__) || defined(__arm__)
  __asm__ __volatile__("yield" ::: "memory");
#endif
}

// `given` is whether the caller wrote an argument at all, which is not the
// same question as what it was: `Atomics.pause(undefined)` is allowed and
// `Atomics.pause(NaN)` is not, and a default of zero cannot stand in for
// either. An integer of any size is accepted, including a negative one and one
// past what an `i64` holds, which is what node does.
void ts_atomics_pause(double n, int32_t given) {
  // `isfinite` rather than a comparison with `trunc` alone: NaN fails both,
  // but an infinity is its own truncation and node refuses it, so the integer
  // test has to be the specification's `IsIntegralNumber` rather than "has no
  // fractional part". A large finite double such as 1e21 is an integer to
  // both.
  if (given && (!isfinite(n) || n != trunc(n))) {
    tsi_throw_named("TypeError", "Atomics.pause argument must be undefined or an integer");
  }
  cpu_pause();
}
