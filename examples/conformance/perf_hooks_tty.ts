// `node:perf_hooks` and `node:tty`, which are two clocks and one question
// about a descriptor.
//
// Nothing here prints a time, because a time is different every run. What is
// printed is what has to be true of one: `now()` is milliseconds since this
// process started so it begins near zero and never goes backwards, `timeOrigin`
// is the wall clock at that same instant so the two added together are
// `Date.now()`, and the global and the module member are the same reading of
// the same clock.
import { performance as fromModule } from "node:perf_hooks";
import perf from "node:perf_hooks";
import tty from "node:tty";

const first = performance.now();
const viaNamed = fromModule.now();
const viaNamespace = perf.performance.now();
console.log(typeof first, typeof performance.timeOrigin);
console.log(first >= 0, viaNamed >= first, viaNamespace >= viaNamed);

// Monotonic, which is the whole reason it is not `Date.now()`: a loop that
// does a little work cannot see the clock run backwards.
let last = performance.now();
let backwards = 0;
for (let i = 0; i < 2000; i++) {
  const t = performance.now();
  if (t < last) {
    backwards++;
  }
  last = t;
}
console.log("backwards:", backwards);

// The origin is the wall clock at the start, so the two are one instant said
// twice. Two seconds of slack, because the loop above ran between them.
const drift = performance.timeOrigin + performance.now() - Date.now();
console.log("agrees with Date.now:", Math.abs(drift) < 2000);
console.log("origin is an epoch:", performance.timeOrigin > 1.7e12);

// The same object under both names, which is what node has: `performance` is a
// global there as well as a member of the module.
console.log("same origin:", fromModule.timeOrigin === performance.timeOrigin);
console.log("same origin:", perf.performance.timeOrigin === performance.timeOrigin);

// `tty.isatty`, which is what a library asks before it writes colour. Nothing
// here is a terminal under the gate, and a descriptor that is not open at all
// is false rather than an error.
console.log(tty.isatty(0), tty.isatty(1), tty.isatty(2), tty.isatty(9999));
console.log(tty.isatty(process.stdout.fd!), tty.isatty(process.stderr.fd!));
export {};
