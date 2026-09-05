// A loop that parks on every turn while holding a counted value, which is the
// shape a coroutine frame is for. Not part of any suite: it answers correctly,
// and what would be wrong with it is only visible in the allocator's numbers.
//
//   ./target/release/tsllvm --stats examples/leaks/await_in_loop.ts -o /tmp/t
//   /tmp/t
//
// `live=` on the last line is what the program still holds at exit, and it has
// to be the same for 2,000 turns as for 4,000. `peak=` matters as much: a
// frame slot is written every turn, so a slot that kept the previous turn's
// value would show up there long before `live=` did.
//
// The shape matters. `held` is live across the `await`, so it lives in the
// frame rather than a register, and `tick` is a real timer, so every turn
// parks rather than taking the settled-promise path that never spills at all.
// `benchmarks/micro/await.ts` is the other half of this: a million awaits that
// never park.

function tick(): Promise<number> {
  return new Promise<number>((resolve) => { setTimeout(() => { resolve(1); }, 0); });
}

async function run(n: number): Promise<number> {
  let acc = 0;
  for (let i = 0; i < n; i++) {
    const held = "iteration " + i;
    acc = acc + (await tick()) + held.length;
  }
  return acc;
}

async function main(): Promise<void> {
  console.log("sum:", await run(Number(process.argv[2] ?? "2000")));
}

await main();
