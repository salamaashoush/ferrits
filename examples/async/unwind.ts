// Where the two halves of the unwinding work meet: an exception crossing an
// `await`.
//
// A coroutine used to own a 128 KB stack that did not chain back to the
// scheduler, so a table-driven unwinder had nowhere to walk. Now an async body
// is a state machine and a task is an ordinary chain of calls, which makes all
// of this the same problem as the synchronous case: the frames in between hold
// counted values, the pads release them, and the answers have to match node.
//
// Each shape here broke something while it was being built.

function later(v: number, ms: number): Promise<number> {
  return new Promise<number>((resolve) => { setTimeout(() => { resolve(v); }, ms); });
}

// A throw out of an async function is a rejected promise, not an exception the
// scheduler receives.
async function failing(tag: string): Promise<number> {
  throw new Error("boom:" + tag);
}

// The throw crosses a real park, so the frame is the heap frame rather than a
// machine stack, and `held` has to survive in it.
async function failingLater(tag: string): Promise<number> {
  const held = "holding " + tag;
  await later(0, 1);
  throw new Error("boom:" + held);
}

// `try` around `await`, which needs a landing pad in a body that also returns
// to its caller half way through.
async function caught(tag: string): Promise<string> {
  try {
    await failing(tag);
    return "unreachable";
  } catch (e) {
    return "caught " + (e instanceof Error ? e.message : String(e));
  }
}

async function caughtAcrossPark(tag: string): Promise<string> {
  const before = "before:" + tag;
  try {
    await failingLater(tag);
    return "unreachable";
  } catch (e) {
    // `before` is live across the await inside the try, so it lives in the
    // frame, and the pad has to leave it alone rather than release it twice.
    return before + " " + (e instanceof Error ? e.message : String(e));
  }
}

// An `await` inside a loop: the induction variable and the accumulator both
// cross the split, and getting that wrong is a wrong answer rather than a slow
// one.
async function loopSum(n: number): Promise<number> {
  let total = 0;
  for (let i = 1; i <= n; i++) {
    total = total + (await later(i, 0));
  }
  return total;
}

// A throw out of a loop that has already parked once.
async function loopThrows(n: number): Promise<string> {
  const parts: string[] = [];
  try {
    for (let i = 0; i < n; i++) {
      parts.push("p" + i);
      if (i === 2) { await failingLater("loop"); }
      await later(0, 0);
    }
    return "no throw";
  } catch (e) {
    return parts.join(",") + " | " + (e instanceof Error ? e.message : String(e));
  }
}

// A finally that runs while an exception is passing through an async frame.
async function withFinally(): Promise<string> {
  const log: string[] = [];
  try {
    try {
      await later(0, 1);
      throw new Error("inner");
    } finally {
      log.push("finally ran");
    }
  } catch (e) {
    log.push("outer got " + (e instanceof Error ? e.message : String(e)));
  }
  return log.join(" / ");
}

// A `finally` with no `catch` around an `await` that rejects after parking.
//
// The exceptional path out of a `finally` re-raises into whoever called this
// frame. For a coroutine resumed by the scheduler there is no such frame, so
// phase one of the unwind found no handler anywhere and reported the throw
// uncaught before the `finally` had run at all. It only looked right when the
// promise had already settled, because the body was then still on the
// spawner's stack and the exception landed in *its* `catch`.
async function finallyAcrossPark(): Promise<string> {
  const log: string[] = [];
  try {
    try {
      log.push("before");
      await failingLater("park");
      log.push("unreachable");
    } finally {
      log.push("finally ran");
    }
  } catch (e) {
    log.push("outer got " + (e instanceof Error ? e.message : String(e)));
  }
  return log.join(" / ");
}

async function main(): Promise<void> {
  console.log(await caught("a"));
  console.log(await finallyAcrossPark());
  console.log(await caughtAcrossPark("b"));
  console.log("loopSum:", await loopSum(4));
  console.log(await loopThrows(5));
  console.log(await withFinally());

  // A rejected promise awaited twice reports the same thing both times.
  const p = failing("shared");
  for (let i = 0; i < 2; i++) {
    try { await p; } catch (e) { console.log("shared " + i + ": " + (e instanceof Error ? e.message : String(e))); }
  }

  // Awaiting an already-settled promise takes the path that never parks, and
  // it has to agree with the one that does.
  let quick = 0;
  for (let i = 0; i < 3; i++) { quick = quick + (await failingSafe(i)); }
  console.log("quick:", quick);
}

async function failingSafe(i: number): Promise<number> {
  try {
    if (i === 1) { await failing("q"); }
    return i;
  } catch (e) {
    return 100;
  }
}

await main();

// Top-level `await` needs the file to be a module, which `tsc --strict`
// enforces and the engines infer.
export {};
