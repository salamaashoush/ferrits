// Task groups created and abandoned in a loop, so that anything a cancelled
// child was holding shows up as a `live=` that grows with the turn count.
//
//   ./target/release/ferrits --stats tests/leaks/task_groups.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `just conformance` runs this at both sizes and fails when the two disagree.
//
// A group abandoned mid-flight holds every frame of every child, which is the
// worst case for this: each child is a task with a heap frame holding whatever
// it had live across its last suspension point, and the group holds a promise
// per child on top of that. Four ways out of a scope, and each releases a
// different set:
//
//   collected   every child finished and its result went into the array, so
//               the array is what holds them and the caller drops it.
//   failed      one child threw, the rest were cancelled at their next
//               suspension point and unwound through their landing pads, and
//               the group still had to wait for all of them before it could
//               let go of anything.
//   abandoned   the body threw before collecting, so nothing ever read the
//               children's results and the group is what releases them.
//   uncollected the body returned without collecting, which still joins.

function never(): Promise<number> {
  return new Promise<number>(() => {});
}

function tick(v: number): Promise<number> {
  return new Promise<number>((resolve) => { setTimeout(() => { resolve(v); }, 0); });
}

async function work(tag: string, n: number): Promise<string> {
  const held = "work:" + tag;
  let acc = 0;
  for (let i = 0; i < n; i++) {
    acc += (await tick(1)) + held.length;
  }
  return tag + acc;
}

// Parks on a promise nothing can settle, so only cancellation gets it moving.
async function stuck(tag: string): Promise<string> {
  const held = "stuck:" + tag;
  await never();
  return tag + held.length;
}

// Fails without a timer behind it, so nothing is left on the timer list for
// the loop to walk past. A child cancelled while awaiting a `setTimeout`
// abandons that timer, which stays pending until the loop reaches it, and
// `peak=` would then grow with the turn count for a reason that has nothing to
// do with counting. Node holds an abandoned timer the same way.
async function boom(tag: string): Promise<string> {
  const held = "boom:" + tag;
  await Promise.resolve(0);
  throw new Error(held);
}

async function main(): Promise<void> {
  const turns = Number(process.argv[2] ?? "500");
  let seen = 0;
  let stopped = 0;

  for (let n = 0; n < turns; n++) {
    const rs = await taskGroup<string>(async (group) => {
      group.spawn(() => work("a", 2));
      group.spawn(() => work("b", 1));
      return await group.collect();
    });
    for (const r of rs) {
      seen += r.length;
    }
  }

  for (let n = 0; n < turns; n++) {
    try {
      const rs = await taskGroup<string>(async (group) => {
        group.spawn(() => stuck("c"));
        group.spawn(() => boom("d"));
        group.spawn(() => stuck("e"));
        return await group.collect();
      });
      seen += rs.length;
    } catch (e) {
      stopped += e instanceof Error ? e.message.length : 0;
    }
  }

  for (let n = 0; n < turns; n++) {
    try {
      await taskGroup<string>(async (group) => {
        group.spawn(() => stuck("f"));
        group.spawn(() => stuck("g"));
        throw new Error("gave up");
      });
    } catch (e) {
      stopped += e instanceof Error ? e.message.length : 0;
    }
  }

  for (let n = 0; n < turns; n++) {
    const rs = await taskGroup<string>(async (group) => {
      group.spawn(() => work("h", 1));
      return [];
    });
    seen += rs.length;
  }

  console.log("seen:", seen, "stopped:", stopped);
}

await main();
