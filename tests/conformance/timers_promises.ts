// `node:timers` and `node:timers/promises`, which are the timer globals under
// a module name and the promises over them.
//
// The promise half is TypeScript rather than a table: every member is a
// promise over `setTimeout` and nothing else, so there is no syscall in it and
// as a table it would have been a line per member and a call boundary in the
// middle of a sleep. `await setTimeout(100)` is what a program comes here for.
import { clearInterval, clearTimeout, setInterval, setTimeout } from "node:timers";
import {
  scheduler,
  setInterval as everyMs,
  setTimeout as sleep,
} from "node:timers/promises";

// The sleep, and the value a sleep may carry. Node's own signature defaults
// the type argument to `void`, which is what makes the first of these a
// `Promise<void>` rather than a call that cannot say what it answers.
const started = Date.now();
await sleep(40);
console.log("slept   ", Date.now() - started >= 35);
console.log("value   ", await sleep(5, "carried"));
console.log("nothing ", await sleep(5));

// The repeating one, which node answers as something `for await` steps.
const seen: string[] = [];
for await (const tick of everyMs(10, "tick")) {
  seen.push(tick);
  if (seen.length === 3) break;
}
console.log("ticks   ", seen.join(" "));

// The standard's name for the same wait.
await scheduler.wait(5);
console.log("waited  ", true);

// The callback half, which is the same `setTimeout` the global is: one
// mechanism under two names, so a handle from either clears through either.
const order: string[] = [];
const never = setTimeout(() => order.push("never"), 400);
clearTimeout(never);
await new Promise<void>((done) => {
  let n = 0;
  const every = setInterval(() => {
    order.push(`tick${++n}`);
    if (n === 2) {
      clearInterval(every);
      done();
    }
  }, 10);
});
console.log("callback", order.join(" "));

// The globals reached through the object that names them, which is how a
// module exporting its own `setTimeout` writes one.
//
// `done(undefined)` and not `done()`, because both are what tsc accepts and
// only the second used to compile: a `Promise<void>` settles with a value a
// call may leave out rather than with no value at all, and declaring no
// parameter made the first an arity error. Every promise over a callback is
// written one of the two ways.
await new Promise<void>((done) => {
  globalThis.setTimeout(() => done(undefined), 5);
});
await new Promise<void>((done) => {
  globalThis.setTimeout(() => done(), 5);
});
console.log("global  ", true);

// A call that answers nothing prints as `undefined`, which is what it is at
// run time and what node prints for it.
function nothing(): void {}
console.log("void    ", nothing());
