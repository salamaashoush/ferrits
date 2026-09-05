// Structured concurrency: Swift's `TaskGroup`, Rust's `JoinSet`, C++'s
// `when_all`. Children are owned by a scope, leaving the scope waits for them,
// and an error in one cancels the rest.
//
// `taskGroup` is not JavaScript, so this file cannot be run by node or bun and
// is not in the conformance gate. `task_group.reference.ts` next to it is the
// same program written in plain TypeScript, with the cancellation done by hand
// through an `AbortSignal`, and `just conformance` runs that one under both engines and
// requires the output to be identical. So the semantics are still pinned
// against a real engine; what differs is the spelling, and what the spelling
// buys is that a child cannot be forgotten.
//
// What the scope guarantees, and what the reference has to do by hand:
//
//   every child is waited for, whether the body collects them or not.
//   an error in one cancels the rest, at their next suspension point.
//   the body throwing cancels the children before the throw carries on.
//   nothing outlives the scope, so there is no spawn-and-forget.

function tick(v: number): Promise<number> {
  return new Promise<number>((resolve) => { setTimeout(() => { resolve(v); }, 0); });
}

let completed = 0;

async function slow(n: number): Promise<number> {
  for (let i = 0; i < 4; i++) {
    await tick(n);
  }
  completed += 1;
  return n * 10;
}

async function failing(): Promise<number> {
  await tick(0);
  throw new Error("child failed");
}

async function main(): Promise<void> {
  // Every child runs, and the results come back in spawn order rather than in
  // the order they finished.
  const results = await taskGroup<number>(async (group) => {
    group.spawn(() => slow(1));
    group.spawn(() => slow(2));
    group.spawn(() => slow(3));
    return await group.collect();
  });
  console.log("results:", results.join(","));
  console.log("completed:", completed);

  // One child fails: the group rejects with what it threw, and the siblings
  // stop at their next suspension point rather than running to the end.
  completed = 0;
  try {
    const bad = await taskGroup<number>(async (group) => {
      group.spawn(() => slow(4));
      group.spawn(() => failing());
      group.spawn(() => slow(5));
      return await group.collect();
    });
    console.log("unexpected:", bad.join(","));
  } catch (e) {
    console.log("group failed:", e instanceof Error ? e.message : String(e));
  }
  console.log("completed after failure:", completed);

  // The body gives up before collecting. The children are still the group's,
  // so they are cancelled and waited for on the way out.
  completed = 0;
  try {
    await taskGroup<number>(async (group) => {
      group.spawn(() => slow(6));
      group.spawn(() => slow(7));
      throw new Error("body gave up");
    });
  } catch (e) {
    console.log("body failed:", e instanceof Error ? e.message : String(e));
  }
  console.log("completed after abandon:", completed);

  // A body that never collects still waits: leaving the scope is what joins.
  completed = 0;
  const none = await taskGroup<number>(async (group) => {
    group.spawn(() => slow(8));
    group.spawn(() => slow(9));
    return [];
  });
  console.log("uncollected:", none.length, "completed:", completed);

  // An empty group is a group.
  const empty = await taskGroup<number>(async (group) => {
    return await group.collect();
  });
  console.log("empty:", empty.length);
}

await main();

export {};
