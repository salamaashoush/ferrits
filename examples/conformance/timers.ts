// The timers, and the handle that makes one cancellable.
//
// `setTimeout` used to answer nothing, so a timer could be armed and never
// cleared and `setInterval` could not exist at all. It answers a `Timeout` now,
// which is node's own shape: a number would have to be looked up in a table
// the loop does not keep.
//
// Everything here runs in one chain, each step armed by the one before it.
// Timers armed at the same time and fired at different ones interleave by real
// elapsed milliseconds, which is not a thing two engines agree about, so what
// is pinned is what the handle does rather than which callback wins a race.
//
// Nothing prints a handle. Node prints one as its internals, including a clock
// reading, so no two runs of node agree with each other about it and bun prints
// something else again; `console.log` of one is an error naming the type here
// rather than a third answer.
function step(after: number, run: () => void): void {
  setTimeout(run, after);
}

// A timer cleared before it is due never runs. Nothing is printed by it, which
// is the point: the next step is what says the program got past it.
const cancelled = setTimeout(() => {
  console.log("this never runs");
}, 1);
clearTimeout(cancelled);

// `ref` and `unref` decide whether a timer keeps the loop up by itself rather
// than whether it fires, and both are answers a program can read back.
const referenced = setTimeout(() => {
  console.log("referenced fired");
}, 1);
console.log("hasRef:", referenced.hasRef());
referenced.unref();
console.log("after unref:", referenced.hasRef());
referenced.ref();
console.log("after ref:", referenced.hasRef());

step(4, () => {
  console.log("first step");

  // An interval, which stops itself. Nothing else is armed while it runs, so
  // the ticks are the only thing that can fire.
  let ticks = 0;
  const every = setInterval(() => {
    ticks++;
    console.log("tick", ticks);
    if (ticks < 3) {
      return;
    }
    clearInterval(every);

    // Clearing one that has already fired is a no-op rather than an error,
    // which is the case a program hits when it clears on a late path.
    const gone = setTimeout(() => {
      console.log("fired before it was cleared");
      clearTimeout(gone);
      console.log("cleared one that had fired");

      // `refresh` restarts a timer from now with the delay it was made with,
      // which is how a program keeps an idle timeout alive. The refresh is
      // armed first and the timer it moves is armed second, so the order does
      // not depend on which milliseconds elapsed.
      const idle = setTimeout(() => {
        console.log("idle expired");
      }, 2);
      idle.refresh();
      console.log("refreshed");
    }, 2);
  }, 2);
});
export {};
