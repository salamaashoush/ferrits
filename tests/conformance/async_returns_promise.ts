// `return promise` out of an `async` body: the promise its caller holds adopts
// the one returned, a turn later than a `return await` settles it, after the
// body's `finally` has run and past its own `catch`.
export {};
const log: string[] = [];
async function value(n: number): Promise<number> {
  await Promise.resolve();
  return n * 2;
}
async function adopted(n: number): Promise<number> {
  return value(n);
}
async function awaited(n: number): Promise<number> {
  return await value(n);
}
async function failing(): Promise<number> {
  await Promise.resolve();
  throw new Error("boom");
}
async function caughtInside(): Promise<number> {
  try {
    return await failing();
  } catch {
    return -1;
  }
}
async function notCaught(): Promise<number> {
  try {
    return failing();
  } catch {
    return -1;
  } finally {
    log.push("finally");
  }
}
function settled(): Promise<number> {
  return Promise.resolve(7);
}
async function fromSettled(): Promise<number> {
  return settled();
}
async function plain(): Promise<number> {
  return 7;
}

// Turn order: a returned promise settles the caller's one turn later.
const order: string[] = [];
const ticks = (label: string, n: number): Promise<void> => {
  let p = Promise.resolve();
  for (let i = 0; i < n; i++) p = p.then(() => {});
  return p.then(() => { order.push(label); });
};
plain().then(() => order.push("plain"));
fromSettled().then(() => order.push("adopted"));
(async () => await settled())().then(() => order.push("awaited"));
ticks("t1", 0); ticks("t2", 1); ticks("t3", 2); ticks("t4", 3);

console.log(await adopted(2), await awaited(3), await caughtInside());
try {
  console.log(await notCaught());
} catch (e) {
  console.log("rejected", (e as Error).message, log);
}
await new Promise((r) => setTimeout(r, 5));
console.log(order.join(" "));
const concise = async (n: number): Promise<number> => value(n);
const inferred = async (n: number) => value(n);
const block = async (n: number) => {
  if (n > 5) return value(n);
  return n;
};
class Service {
  base = 10;
  async twice(n: number): Promise<number> {
    return value(n + this.base);
  }
  async widened(n: number): Promise<number | string> {
    return value(n);
  }
}
const s = new Service();
console.log(await concise(1), await inferred(2), await block(3), await block(6), await s.twice(1), await s.widened(4));
const done: string[] = [];
async function work(fail: boolean): Promise<void> {
  await Promise.resolve();
  if (fail) throw new Error("work failed");
  done.push("work");
}
async function forwards(fail: boolean): Promise<void> {
  return work(fail);
}
const arrow = async (fail: boolean) => work(fail);
await forwards(false);
await arrow(false);
try { await forwards(true); } catch (e) { done.push((e as Error).message); }
try { await arrow(true); } catch (e) { done.push("arrow " + (e as Error).message); }
console.log(done);
