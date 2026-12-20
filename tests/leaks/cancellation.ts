// Cancelling a task mid-flight, in a loop, so that anything the cancelled
// frame was holding shows up as a `live=` that grows with the turn count.
//
//   ./target/release/ferrits --stats tests/leaks/cancellation.ts -o /tmp/t
//   /tmp/t 500 ; /tmp/t 1000
//
// `just conformance` runs this at both sizes and fails when the two disagree.
//
// A cancelled task throws at its next suspension point and unwinds through its
// landing pads, which is the same shape `await_that_throws.ts` already
// measures, so this ought to need no new work at all. It is here because
// "ought to" is not a measurement, and because cancellation adds three places
// a reference can be stranded that a throw does not:
//
//   the reason      held by the signal, and again by every task it cancelled,
//                   and thrown once per suspension point the unwind passes.
//   the binding     a signal holds bare pointers to the tasks it governs, so a
//                   task that finishes has to take itself off the list, and a
//                   signal that is dropped has to let its list go.
//   the parent      a cancelled task cancels its descendants, so the reason
//                   travels down a chain of tasks that each hold one.
//
// The first two loops park on a promise nothing can ever settle, which is the
// case cancellation exists for: without it the task waits for ever, and with
// it the task comes off the waiter list and raises instead. A `setTimeout`
// would not do here, because a timer abandoned by a cancelled task stays on
// the timer list until the loop reaches it, so `peak=` would grow with the
// turn count for a reason that has nothing to do with counting.

function never(): Promise<number> {
  return new Promise<number>(() => {});
}

function tick(): Promise<number> {
  return new Promise<number>((resolve) => { setTimeout(() => { resolve(1); }, 0); });
}

async function parked(signal: AbortSignal, tag: string): Promise<number> {
  const held = "parked:" + tag;
  let n = 0;
  signal.throwIfAborted();
  try {
    n += await never();
  } finally {
    n += held.length;
  }
  return n;
}

// The child never sees the signal abort: it is cancelled because its parent
// was, so the reason reaches it down the parent chain.
async function outer(signal: AbortSignal, tag: string): Promise<number> {
  const held = "outer:" + tag;
  signal.throwIfAborted();
  return (await parked(signal, tag)) + held.length;
}

async function counting(signal: AbortSignal, tag: string): Promise<number> {
  const held = "counting:" + tag;
  let n = 0;
  signal.throwIfAborted();
  for (let i = 0; i < 2; i++) {
    await tick();
    n += held.length;
  }
  return n;
}

async function main(): Promise<void> {
  const turns = Number(process.argv[2] ?? "500");
  let stopped = 0;
  let finished = 0;

  // Parked on a promise nothing can settle, then cancelled. Both tasks are
  // waiting: the outer on the inner's promise, the inner on `never`.
  for (let n = 0; n < turns; n++) {
    const c = new AbortController();
    const p = outer(c.signal, "a");
    c.abort(new Error("stop"));
    try {
      finished += await p;
    } catch (e) {
      stopped += e instanceof Error ? e.message.length : 0;
    }
  }

  // Aborted before the task starts, so the first check throws and no
  // suspension point is ever reached.
  for (let n = 0; n < turns; n++) {
    const c = new AbortController();
    c.abort(new Error("early"));
    try {
      finished += await outer(c.signal, "b");
    } catch (e) {
      stopped += e instanceof Error ? e.message.length : 0;
    }
  }

  // Never aborted: the signal is dropped still holding its list of tasks, and
  // every task on it has already finished and taken itself off.
  for (let n = 0; n < turns; n++) {
    const c = new AbortController();
    finished += await counting(c.signal, "c");
  }

  console.log("stopped:", stopped, "finished:", finished);
}

await main();
