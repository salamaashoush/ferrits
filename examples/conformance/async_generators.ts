// `async function*`, and `yield*`.
//
// An async generator suspends at both kinds of point, so its body is the same
// state machine `function*` and `async function` already compile to: split at
// every suspension, what is live across one spilled into a heap frame, resume
// is a call. What differs is that a step is a promise rather than a value,
// because the body may `await` between two yields and the value does not exist
// when `next()` returns. So it needs a task underneath, and that task outlives
// any one `next()`.
//
// `yield*` is a loop around the inner generator rather than a transfer of
// control. That is the whole difference here: a generator has no `throw` or
// `return` method to pass through, `return v` out of one needs the second type
// parameter of `Generator` and is a compile error, and `next(v)` needs the
// third. So there is nothing a transfer would carry that this loop drops.

async function* counter(n: number): AsyncGenerator<number> {
  for (let i = 0; i < n; i++) {
    await Promise.resolve(0);
    yield i * 10;
  }
}

// Suspends only at `yield`, never at `await`. The state machine is the same;
// what changes is that the step promise is already settled when `next()`
// returns it.
async function* letters(): AsyncGenerator<string> {
  yield "a";
  yield "b";
}

function* digits(): Generator<number> {
  yield 1;
  yield 2;
}

// Delegating into a plain generator, into an array, and into another async
// generator. The last of those is the one that suspends.
function* both(): Generator<number> {
  yield 0;
  yield* digits();
  yield* [7, 8];
  yield 9;
}

async function* mixed(): AsyncGenerator<string> {
  yield "start";
  yield* letters();
  yield* ["x", "y"];
}

async function* failing(): AsyncGenerator<number> {
  yield 1;
  await Promise.resolve(0);
  throw new Error("halfway");
}

// Endless, so walking it to the end would not terminate: the consumer stops
// it, which abandons the generator while its task is parked on a promise.
async function* endless(): AsyncGenerator<number> {
  let i = 0;
  while (true) {
    await Promise.resolve(0);
    yield i++;
  }
}

async function main(): Promise<void> {
  for await (const v of counter(4)) {
    console.log("counter", v);
  }

  for (const v of both()) {
    console.log("both", v);
  }

  for await (const v of mixed()) {
    console.log("mixed", v);
  }

  // `next()` on an async generator answers with a promise of the same
  // `{ value, done }` a plain generator answers with directly.
  const g = letters();
  const first = await g.next();
  console.log("next", first.value, first.done);
  const second = await g.next();
  console.log("next", second.value, second.done);
  const third = await g.next();
  console.log("next", third.value, third.done);

  // The step promise rejects, so awaiting it throws where the `for await` is.
  try {
    for await (const v of failing()) {
      console.log("failing", v);
    }
  } catch (e) {
    console.log("caught", e instanceof Error ? e.message : String(e));
  }

  for await (const v of endless()) {
    console.log("endless", v);
    if (v >= 2) {
      break;
    }
  }

  // `for await` over an array of promises is the other thing the syntax means,
  // and it waits on each element in turn.
  const ps = [Promise.resolve(11), Promise.resolve(22)];
  for await (const v of ps) {
    console.log("array", v);
  }

  // And over an array of things that are not promises, which is the same
  // syntax and the common case for it. Each element is wrapped in a resolved
  // promise before it is waited on, exactly as `await 5` is: handing the value
  // over unwrapped read a double as a promise, so a `number[]` did not
  // assemble and a `string[]` walked off a header that was never there and
  // printed nothing at all.
  for await (const v of [1, 2, 3]) {
    console.log("plain", v);
  }
  for await (const s of ["a", "b"]) {
    console.log("plain", s);
  }

  console.log("done");
}

await main();

// Top-level `await` needs the file to be a module, which `tsc --strict`
// enforces and the engines infer.
export {};
