// `node:timers/promises`, which is the promise half of the timer surface.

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

/// Settles on the event loop's check phase, after poll and before the next
/// batch of timers, matching `globalThis.setImmediate`.
export function setImmediate<T = void>(value?: T): Promise<T> {
  return new Promise<T>((resolve) => {
    globalThis.setImmediate(() => resolve(value as T));
  });
}

/// The standard's scheduling names over the same timer and check phases.
export const scheduler = {
  wait: (delay: number): Promise<void> => setTimeout<void>(delay),
  yield: (): Promise<void> => setImmediate<void>(),
};
