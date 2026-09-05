// `node:timers/promises`, which is the promise half of the timer surface.
//
// TypeScript rather than a table because every member is a promise over
// `setTimeout` and nothing else: there is no syscall here, and as a table it
// would have been a line per member and a call boundary in the middle of a
// sleep. `await setTimeout(100)` is what a program comes here for.
//
// The export shadows the global of the same name inside this file, which is
// why the calls below go through `globalThis`.
//
// The `{ signal, ref }` options node takes last are not here either. Both
// need a handle on the timer the promise is over, and what these answer is the
// promise: `AbortSignal` would have to cancel a timer this does not name, and
// `ref: false` would have to reach the `Timeout` that `globalThis.setTimeout`
// answered and nothing keeps. A call that passes one is an arity error naming
// it rather than an option quietly ignored.
//
// `setImmediate` and `scheduler.yield` are not here. Node settles both on the
// loop's check phase, which runs after the poll and before the next batch of
// timers; this loop has no such phase, and a one-millisecond timer standing in
// for one would settle in a different order against every other timer in the
// program. A program reaching for either is told the name is not exported.

/// Node's own default type argument, so `await setTimeout(100)` is a
/// `Promise<void>` here exactly as it is there.
export function setTimeout<T = void>(delay?: number, value?: T): Promise<T> {
  return new Promise<T>((resolve) => {
    globalThis.setTimeout(() => resolve(value as T), delay ?? 1);
  });
}

/// The same wait, over and over, as something `for await` steps. Node answers
/// an `AsyncIterable<T>` and a generator is one.
export async function* setInterval<T = void>(
  delay?: number,
  value?: T,
): AsyncGenerator<T> {
  for (;;) {
    await setTimeout<void>(delay);
    yield value as T;
  }
}

/// The standard's scheduling names over the same wait. `wait` is node's own
/// spelling of `setTimeout` with nothing to answer.
export const scheduler = {
  wait: (delay: number): Promise<void> => setTimeout<void>(delay),
};
