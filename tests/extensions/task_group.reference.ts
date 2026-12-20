// The reference for `task_group.ts`: the same program in plain TypeScript,
// with the scope written out by hand. node and bun run this one, and `just conformance`
// requires the output to match what ferrits produces from the other file.
//
// What has to be written out here is exactly what the scope does for free:
// the signal has to be threaded into every child, every child has to check it
// after each suspension point, the failure has to be noticed as soon as it
// happens rather than after every child has finished, and the body's own throw
// has to be caught so the children can be stopped before it carries on. Four
// places to get wrong, and getting any of them wrong leaves a task running
// after the scope that started it has gone.
//
// Written over `number` rather than a type parameter, so this compiler can
// build it too and the conformance gate gets a third opinion on it.

function tick(v: number): Promise<number> {
  return new Promise<number>((resolve) => { setTimeout(() => { resolve(v); }, 0); });
}

let completed = 0;

async function slow(n: number, signal: AbortSignal): Promise<number> {
  for (let i = 0; i < 4; i++) {
    await tick(n);
    signal.throwIfAborted();
  }
  completed += 1;
  return n * 10;
}

async function failing(): Promise<number> {
  await tick(0);
  throw new Error("child failed");
}

function stop(c: AbortController): void {
  if (!c.signal.aborted) {
    c.abort(new Error("cancelled"));
  }
}

// Leaving the scope joins whatever the body did not, and raises the first
// child that failed after stopping the others.
async function join(kids: Array<Promise<number>>, c: AbortController): Promise<void> {
  const settled = await Promise.allSettled(kids);
  for (const s of settled) {
    if (s.status === "rejected") {
      stop(c);
      await Promise.allSettled(kids);
      throw s.reason instanceof Error ? s.reason : new Error(String(s.reason));
    }
  }
}

// `collect` has to notice the first failure while the others are still
// running, which `Promise.all` does and `allSettled` does not.
async function collect(kids: Array<Promise<number>>, c: AbortController): Promise<number[]> {
  try {
    return await Promise.all(kids);
  } catch (e) {
    stop(c);
    await Promise.allSettled(kids);
    throw e instanceof Error ? e : new Error(String(e));
  }
}

// A child's rejection is not unhandled: the group takes the outcome, even
// where it stops the others before reading it. The handler has to answer with
// what the promise settles with, because a `Promise<number | void>` has no
// single representation here; nothing reads this one.
function spawn(kids: Array<Promise<number>>, p: Promise<number>): Promise<number> {
  p.catch((): number => 0);
  kids.push(p);
  return p;
}

async function main(): Promise<void> {
  const c1 = new AbortController();
  const k1: Array<Promise<number>> = [];
  spawn(k1, slow(1, c1.signal));
  spawn(k1, slow(2, c1.signal));
  spawn(k1, slow(3, c1.signal));
  const results = await collect(k1, c1);
  await join(k1, c1);
  console.log("results:", results.join(","));
  console.log("completed:", completed);

  completed = 0;
  const c2 = new AbortController();
  const k2: Array<Promise<number>> = [];
  try {
    spawn(k2, slow(4, c2.signal));
    spawn(k2, failing());
    spawn(k2, slow(5, c2.signal));
    const bad = await collect(k2, c2);
    await join(k2, c2);
    console.log("unexpected:", bad.join(","));
  } catch (e) {
    stop(c2);
    await Promise.allSettled(k2);
    console.log("group failed:", e instanceof Error ? e.message : String(e));
  }
  console.log("completed after failure:", completed);

  completed = 0;
  const c3 = new AbortController();
  const k3: Array<Promise<number>> = [];
  try {
    spawn(k3, slow(6, c3.signal));
    spawn(k3, slow(7, c3.signal));
    throw new Error("body gave up");
  } catch (e) {
    stop(c3);
    await Promise.allSettled(k3);
    console.log("body failed:", e instanceof Error ? e.message : String(e));
  }
  console.log("completed after abandon:", completed);

  completed = 0;
  const c4 = new AbortController();
  const k4: Array<Promise<number>> = [];
  spawn(k4, slow(8, c4.signal));
  spawn(k4, slow(9, c4.signal));
  const none: number[] = [];
  await join(k4, c4);
  console.log("uncollected:", none.length, "completed:", completed);

  const c5 = new AbortController();
  const k5: Array<Promise<number>> = [];
  const empty = await collect(k5, c5);
  await join(k5, c5);
  console.log("empty:", empty.length);
}

await main();

export {};
