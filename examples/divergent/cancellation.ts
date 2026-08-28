// irreconcilable: node has no task cancellation, so no flag reconciles this.
//
// This is the whole of what a cancelled task buys, and it is the one place
// where saying so costs agreement with the engines. Everything about the
// surface is standard: `AbortController`, `AbortSignal`, `abort(reason)`,
// `throwIfAborted()`. What differs is when the throw lands.
//
// `throwIfAborted()` does what it does everywhere -- throws if the signal has
// already aborted -- and additionally says that this signal governs the
// running task. After that call, the cancellation is observed at every
// suspension point rather than only where the program looks. So the `await`
// below raises, the `finally` runs on the way out, and the frame releases what
// it was holding.
//
// Node has no such thing. `throwIfAborted()` is a check and nothing more, so
// the loop runs to its end and only notices at the check it never reaches.
// Both are correct programs; they are different languages.
//
// `examples/conformance/cancellation.ts` is the other side of this: the same
// feature written the idiomatic way, with the check immediately after each
// `await`, where the two agree line for line because the throw lands in the
// same iteration either way. That file is in the conformance gate. This one is
// here to make the difference something the suite fails on if it disappears.

function tick(): Promise<number> {
  return new Promise<number>((resolve) => { setTimeout(() => { resolve(1); }, 0); });
}

async function work(signal: AbortSignal): Promise<number> {
  const held = "cancellable";
  let steps = 0;
  signal.throwIfAborted();
  try {
    for (let i = 0; i < 6; i++) {
      await tick();
      steps += held.length;
      console.log("step", steps);
    }
  } finally {
    console.log("finally", steps);
  }
  return steps;
}

async function main(): Promise<void> {
  const c = new AbortController();
  const p = work(c.signal);
  setTimeout(() => { c.abort(new Error("stop")); }, 0);
  try {
    console.log("total", await p);
  } catch (e) {
    console.log("stopped:", e instanceof Error ? e.message : String(e));
  }
}

await main();

export {};
