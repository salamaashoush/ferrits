// exits: 13
// A scope waiting on a child nothing can ever settle.
//
// The decision this pins had to be made before task groups were built, and it
// is the one `ts_await` already made: an empty ready queue with no timer
// pending is the state where nothing can change the answer, so it is a
// deadlock rather than something to spin on. Node calls the same situation an
// unfinished top-level await, prints nothing and exits 13, which is what
// `deadlocked_group.reference.ts` does and what this has to match.
//
// bun hangs on the reference, which is why `just conformance` checks these against node
// alone and `just conformance` does not run them.

function never(): Promise<number> {
  return new Promise<number>(() => {});
}

async function stuck(): Promise<number> {
  return await never();
}

async function main(): Promise<void> {
  const r = await taskGroup<number>(async (group) => {
    group.spawn(() => stuck());
    return await group.collect();
  });
  console.log("unreachable", r.length);
}

await main();

export {};
