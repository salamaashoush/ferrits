// Three ways an async generator stops being owned, run in a loop so that a
// reference left behind shows up as a `live=` that grows with the turn count.
//
//   ./target/release/ferrits --stats tests/leaks/async_generators.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `just conformance` runs this at both sizes and fails when the two disagree. Every one
// of these answers correctly whether or not it leaks, which is the point: what
// is wrong with them is only visible in the allocator's numbers.
//
// The shapes, and what each pins:
//
//   drained    the body runs to its end, so the frame is released by the step
//              that ends it rather than by the last reference to the generator.
//   abandoned  the consumer breaks out while the generator's task is parked on
//              a promise. That task is on a waiter list, which holds bare
//              pointers, so it has to come off before it is freed and its
//              frame has to go with it. Everything the body spilled at the
//              suspension is in that frame.
//   stepped    `next()` builds a `{ value, done }` object through a reaction
//              on the step promise, so a turn here allocates a frame, a task
//              and two promises, and none of them may survive it.

async function* drained(tag: string): AsyncGenerator<string> {
  for (let i = 0; i < 3; i++) {
    await Promise.resolve(0);
    yield tag + i;
  }
}

async function* endless(tag: string): AsyncGenerator<string> {
  let i = 0;
  while (true) {
    await Promise.resolve(0);
    yield tag + i++;
  }
}

// Delegation holds the inner generator for as long as it runs, and hands its
// values on without keeping them.
async function* delegating(tag: string): AsyncGenerator<string> {
  yield* drained(tag);
  yield* [tag, tag];
}

async function main(): Promise<void> {
  const turns = Number(process.argv[2] ?? "500");
  let seen = 0;

  for (let n = 0; n < turns; n++) {
    for await (const v of drained("a")) {
      seen += v.length;
    }
  }

  for (let n = 0; n < turns; n++) {
    for await (const v of endless("b")) {
      seen += v.length;
      break;
    }
  }

  for (let n = 0; n < turns; n++) {
    const g = endless("c");
    const step = await g.next();
    const v = step.value;
    if (v !== undefined) {
      seen += v.length;
    }
  }

  for (let n = 0; n < turns; n++) {
    for await (const v of delegating("d")) {
      seen += v.length;
    }
  }

  // `for await` over an array of values wraps each element in a resolved
  // promise to wait on it, so a turn here allocates one promise per element on
  // top of the array itself, and the element's own reference goes into it.
  for (let n = 0; n < turns; n++) {
    for await (const v of ["e" + n, "f" + n]) {
      seen += v.length;
    }
  }

  console.log("seen:", seen);
}

await main();
