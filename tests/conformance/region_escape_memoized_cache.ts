// Regression test for two `own/storage.rs` escape-analysis soundness bugs:
// 1. A memoized cache (`getOrCreate` storing a new object into a module-level
//    Map and returning it) must mark `answers_out = true` and `fresh = false`,
//    so callers never allocate values stored into the returned object inside a
//    function-local region that is freed on return.
// 2. Fresh non-region runtime containers (`arr.slice()`) must be tracked as
//    `Node::Made` so storing an argument into `this.items = this.items.slice();
//    next.push(arg)` propagates escape to `arg`.
// Also verifies `TracingChannel.prototype.{traceSync, tracePromise}`.

import dc from "node:diagnostics_channel";

type Fn = (x: number) => number;

class RegistryEntry {
  fns: Fn[] = [];
  add(fn: Fn): void {
    const next = this.fns.slice();
    next.push(fn);
    this.fns = next;
  }
  run(v: number): number {
    let acc = v;
    for (let i = 0; i < this.fns.length; i++) {
      acc = this.fns[i]!(acc);
    }
    return acc;
  }
}

const cache = new Map<string, RegistryEntry>();

function getEntry(key: string): RegistryEntry {
  let e = cache.get(key);
  if (!e) {
    e = new RegistryEntry();
    cache.set(key, e);
  }
  return e;
}

function register(key: string, delta: number): void {
  const e = getEntry(key);
  // Closure capturing `delta` must survive return from `register`.
  e.add((x: number) => x + delta);
}

register("k", 10);
register("k", 5);
console.log("cache:", getEntry("k").run(1));

// TracingChannel.traceSync and tracePromise
interface Ctx {
  op: string;
}
const tc = dc.tracingChannel<Ctx>("test.trace");
const log: string[] = [];
tc.subscribe({
  start: (m) => log.push(`start:${m.op}`),
  end: (m) => log.push(`end:${m.op}`),
  asyncStart: (m) => log.push(`asyncStart:${m.op}`),
  asyncEnd: (m) => log.push(`asyncEnd:${m.op}`),
  error: (m) => log.push(`error:${m.op}`),
});

const syncVal = tc.traceSync(() => 42, { op: "sync" });
console.log("sync:", syncVal);

try {
  tc.traceSync(() => {
    throw new Error("boom");
  }, { op: "syncErr" });
} catch {
  console.log("syncErr caught");
}

async function runAsync(): Promise<void> {
  const asyncVal = await tc.tracePromise(async () => 99, { op: "async" });
  console.log("async:", asyncVal);
  try {
    await tc.tracePromise(async () => {
      throw new Error("aboom");
    }, { op: "asyncErr" });
  } catch {
    console.log("asyncErr caught");
  }
  console.log("events:", log.join(","));
}

await runAsync();
