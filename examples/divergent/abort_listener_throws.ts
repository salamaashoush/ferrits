// irreconcilable: no flag catches an exception the C emitter cannot catch.
// A listener that throws leaves `abort()` here and is reported afterwards
// there.
//
// The engines run the `abort` listeners inside `dispatchEvent`, which swallows
// what one throws and reports it as an uncaught exception: node queues it on a
// tick and bun prints it at once, and under both `abort()` returns, the
// statement after it runs, and the process then exits 1. Here the listeners
// are called from `runtime/emitter.c` through a function pointer, and C has no
// way to catch what one of them raises, so the throw unwinds out of `abort()`
// and a `try` around the call takes it.
//
// Closing it means running each listener under a catch, which is a landing pad
// in a frame the emitter does not have: every emitter here would need one, and
// what it would do with what it caught is queue it as the uncaught exception
// the engines report. `setTimeout(() => { throw ... })` already agrees, the
// callback being called from the loop rather than from the program.
const c = new AbortController();
c.signal.addEventListener("abort", (): void => {
  throw new Error("boom");
});
try {
  c.abort(new Error("why"));
  console.log("abort returned");
} catch (e) {
  console.log("caught at the call:", e instanceof Error ? e.message : String(e));
}
console.log("after");

export {};
