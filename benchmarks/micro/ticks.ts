// `process.nextTick` at scale, and a promise settled from one.
//
// The wait for that promise used to decide the program had deadlocked: five
// places ask whether any work is left and none of them counted a queued tick,
// so this exited 13 with no output. The two queues also ran in priority order
// rather than node's `do { ticks; runMicrotasks(); } while (ticks)`.
const N = 500000;
const start = Date.now();
let s = 0;
await new Promise<void>((done) => {
  let left = N;
  for (let i = 0; i < N; i++) {
    process.nextTick(() => {
      s = s + 1;
      left = left - 1;
      if (left === 0) done(undefined);
    });
  }
});
console.log("ticks:" + (Date.now() - start));
console.log("check:" + s);
