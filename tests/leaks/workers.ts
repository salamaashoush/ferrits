// A worker started, spoken to and stopped, every turn.
//
//   ./target/release/tsllvm --stats examples/leaks/workers.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes. Three things here
// are not ordinary counts and each fails differently.
//
// The `TsWorker` is the one object both threads hold, so its count is atomic
// and the last release can happen on either. A message in flight holds a
// reference of its own, which is what stops the parent freeing the worker under
// a delivery.
//
// The `SharedArrayBuffer` crosses as `workerData` and is released with the
// worker rather than with the binding that made it, so the reference has to be
// taken where it is handed over and not where it is written.
//
// And a thread that ends hands its bump arena to the next one. Without that a
// thousand turns would reserve a thousand two-megabyte chunks and never give
// one back; what `reserved=` grows by here is a few hundred bytes a turn.
import { Worker } from "node:worker_threads";

const N = Number(process.argv[2] ?? "500");

let made = 0;
let sum = 0;
let online = 0;

function one(): void {
  const w = new Worker(new URL("./workers/echo.ts", import.meta.url), {
    workerData: new SharedArrayBuffer(8),
  });
  // A message of its own, posted from the worker thread before its body runs
  // and freed by the delivery like any other, so a listener for it is a
  // listener list and an allocation per turn.
  w.on("online", () => {
    online++;
  });
  w.on("message", (v: number) => {
    sum += v;
    w.terminate();
  });
  // The next turn starts where this one ends, so a thousand of them are a
  // thousand threads one after another rather than a thousand at once.
  w.on("exit", (_code: number) => {
    made++;
    if (made === N) console.log("sum " + sum + " online " + online);
    else one();
  });
  w.postMessage(made);
}

one();
