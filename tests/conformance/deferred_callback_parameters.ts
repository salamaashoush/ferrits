// A callback that declares a parameter is still a callback each queue calls
// with none: the tick queue, the microtask queue, an immediate and a timer.
// `stream`'s `process.nextTick(callback)` over a `(err?: Error) => void` is
// the shape, and an engine that checks a call's signature traps on it where
// the callback was handed over unadapted. Each queues the next, so the order
// is the program's own.
type Callback = (err?: Error | null) => void;
function make(tag: string, next: () => void): Callback {
  return (err?: Error | null) => {
    console.log(tag, err === undefined ? "undefined" : String(err));
    next();
  };
}
process.nextTick(
  make("tick", () =>
    queueMicrotask(make("micro", () => setImmediate(make("immediate", () => setTimeout(make("timeout", () => {}), 0))))),
  ),
);

export {};
