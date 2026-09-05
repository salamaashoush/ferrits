// `setImmediate`, which is the loop's check phase: after the poll and before
// the next batch of timers. It is a queue of its own rather than a timer with
// no delay, because a timer is ordered against every other timer in the
// program and that ordering is the whole of what this name is for.
//
// Nothing here races a timer against an immediate. Node's answer for that one
// depends on how long the module body took, and it is not the same twice.
import { AsyncLocalStorage } from "node:async_hooks";

const log: string[] = [];

// The ticks and the microtasks go first, and they are drained again after each
// immediate rather than after the batch: `A-tick` and `A-micro` run before
// `B`, not after `C`.
setImmediate((): void => {
  log.push("A");
  process.nextTick((): void => { log.push("A-tick"); });
  void Promise.resolve().then((): void => { log.push("A-micro"); });
});
setImmediate((): void => { log.push("B"); });

// Cleared before the queue reaches it, which takes it off without running it.
const dead = setImmediate((): void => { log.push("dead"); });
clearImmediate(dead);

// An immediate queued from inside one waits for the next turn of the loop
// rather than joining the batch it came from, so `C-nested` runs after `C`
// and after everything else already queued.
setImmediate((): void => {
  log.push("C");
  setImmediate((): void => { log.push("C-nested"); });
});

// A tick queued at the top level, which runs before any of them. Its
// microtask twin is not here: node evaluates a module with an `import` in it
// as a promise job and drains what that queued ahead of the tick queue, which
// `ROADMAP.md` names under "Divergences".
process.nextTick((): void => { log.push("tick"); });

// The reference count, which is what decides whether one keeps the process up.
const counted = setImmediate((): void => { log.push("counted"); });
log.push(`refed:${counted.hasRef()}`);
counted.unref();
log.push(`unrefed:${counted.hasRef()}`);
counted.ref();
log.push(`rerefed:${counted.hasRef()}`);

// The context a callback sees is the one it was queued in and not the one in
// force when it runs, which is node's rule for every kind of callback.
const store = new AsyncLocalStorage<string>();
store.run("inside", (): void => {
  setImmediate((): void => { log.push(`store:${store.getStore() ?? "none"}`); });
});
log.push(`outside:${store.getStore() ?? "none"}`);

setTimeout((): void => { console.log(log.join(" ")); }, 50);
