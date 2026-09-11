// engine-lacks: browser a task group's join, which pumps the loop inline where a page cannot wait
// Cancellation, which is the first thing here JavaScript does not have.
//
// Swift's model is the one that fits a state machine: a task carries a flag,
// cancellation is cooperative, and it is observed at suspension points.
// Nothing is interrupted mid-turn, so a cancelled task is never one whose
// invariants were broken half way through a statement, and it unwinds through
// its landing pads like any other throw: the `finally` below runs, and what
// the frame was holding is released on the way out.
//
// `AbortController` and `AbortSignal` are the surface, so every line here is
// ordinary TypeScript that node and bun run unchanged. Two places where this
// compiler is deliberate about the difference:
//
//   `abort` needs its reason. Node's default is a `DOMException` reading
//   "This operation was aborted" and bun's reads "The operation was aborted."
//   There is no default that agrees with both, so this asks for one instead of
//   inventing a third.
//
//   `throwIfAborted` does what it does everywhere, and additionally says that
//   this signal governs the running task. From that call on, cancellation is
//   observed at every suspension point rather than only where the program
//   remembers to look. That is what a task's cancelled flag buys, and it is
//   opt-in: a program that never calls it is not affected. Checking right
//   after each `await`, as below, is the idiom, and it is what makes the two
//   engines and this compiler agree on where the throw lands.

function tick(): Promise<number> {
  return new Promise<number>((resolve) => { setTimeout(() => { resolve(1); }, 0); });
}

async function counted(signal: AbortSignal, name: string): Promise<number> {
  const held = "work:" + name;
  let done = 0;
  signal.throwIfAborted();
  try {
    for (let i = 0; i < 6; i++) {
      await tick();
      signal.throwIfAborted();
      done += held.length;
    }
  } finally {
    console.log("finally", name, done);
  }
  return done;
}

// Cancellation reaches what a cancelled task started. The child never sees the
// signal itself: it is cancelled because its parent was, which is the parent
// pointer a task carries.
async function outer(signal: AbortSignal): Promise<number> {
  signal.throwIfAborted();
  return await counted(signal, "child");
}

async function alreadyAborted(signal: AbortSignal): Promise<number> {
  signal.throwIfAborted();
  return 1;
}

async function main(): Promise<void> {
  // Aborted part way through: the task stops at its next suspension point.
  const a = new AbortController();
  const pa = outer(a.signal);
  setTimeout(() => { a.abort(new Error("enough")); }, 0);
  try {
    console.log("total", await pa);
  } catch (e) {
    console.log("stopped:", e instanceof Error ? e.message : String(e));
  }
  console.log("aborted:", a.signal.aborted);
  const reason = a.signal.reason;
  if (reason === undefined) {
    console.log("reason: none");
  } else {
    console.log("reason:", reason.message);
  }

  // Aborted before the task ever starts: the first `throwIfAborted` throws,
  // which is the standard behaviour and needs none of the above.
  const b = new AbortController();
  b.abort(new Error("before"));
  try {
    console.log("never", await alreadyAborted(b.signal));
  } catch (e) {
    console.log("immediate:", e instanceof Error ? e.message : String(e));
  }

  // A signal nothing ever aborts governs nothing, and the work finishes.
  const c = new AbortController();
  console.log("finished", await counted(c.signal, "whole"));
  console.log("still open:", c.signal.aborted);

  // Aborting twice keeps the first reason, as it does in both engines.
  const d = new AbortController();
  d.abort(new Error("first"));
  d.abort(new Error("second"));
  const kept = d.signal.reason;
  console.log("kept:", kept === undefined ? "none" : kept.message);
}

await main();

// Top-level `await` needs the file to be a module, which `tsc --strict`
// enforces and the engines infer.
export {};
