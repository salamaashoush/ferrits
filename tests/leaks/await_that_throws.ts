// What a coroutine still holds when an `await` throws.
//
//   ./target/release/tsllvm --stats examples/leaks/await_that_throws.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `live=` has to be the same at both sizes.
//
// A value live across an `await` is spilled into the frame and read back with
// a reference of its own when the task resumes. If that `await` then throws,
// the body leaves through its catch-all, and the reference the resume took has
// to go with it. It did not: every `await` of a rejecting promise stranded
// whatever the body was holding, once per rejection, and the answer was right
// every time.
//
// The cause was an ordering one in the release pass rather than anything about
// coroutines. `place_after_call` interposes a block to hold the releases for
// values dying at a call, and it ran before `insert_edge_drops`, whose liveness
// sets had been measured before those blocks existed. Every edge whose target
// had just been created was therefore invisible to it, so the values live
// *across* the call were released on the way back and not on the way out.
//
// The strings are long because a short one hides inside the frame's own size.

async function rejects(m: string): Promise<string> {
  throw new Error(m);
}

async function holds(big: string, i: number): Promise<number> {
  // Live across the `await`, so it is spilled and read back on resume.
  const held = big + i;
  const also = held + "-and-another";
  const v = await rejects("boom " + i);
  return held.length + also.length + v.length;
}

// A closure is the same shape and was leaked the same way, environment and all.
async function holdsClosure(big: string, i: number): Promise<number> {
  const f = (s: string): string => s + big;
  const v = await rejects("boom " + i);
  return f(v).length;
}

const turns = Number(process.argv[2] ?? "20000");
let acc = 0;
for (let i = 0; i < turns; i++) {
  const big = "x".repeat(200);
  try {
    acc = acc + (await holds(big, i));
  } catch (e) {
    acc = acc + (e instanceof Error ? e.message.length : 0);
  }
  try {
    acc = acc + (await holdsClosure(big, i));
  } catch (e) {
    acc = acc + (e instanceof Error ? e.message.length : 0);
  }
}
console.log("acc:", acc);
export {};
