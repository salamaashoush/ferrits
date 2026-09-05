// One worker's share of the array, over the parent's own bytes.
//
// Nothing is copied in either direction: `workerData` is the
// `SharedArrayBuffer` the parent made, and what crosses the port is the slot
// number this worker was given.
import { parentPort, workerData } from "node:worker_threads";

const sab = workerData!;
// The first two words are the counters both threads write, and the doubles
// after them are the work.
const counters = new Int32Array(sab, 0, 2);
const values = new Float64Array(sab, 8, 8);

parentPort!.on("message", (slot: number) => {
  const from = slot * 4;
  for (let i = from; i < from + 4; i++) values[i] = values[i]! * values[i]!;
  // A read-modify-write both threads run, which is the whole reason this is
  // `Atomics` and not `+=`.
  Atomics.add(counters, 0, 1);
  Atomics.add(counters, 1, slot + 1);
  parentPort!.postMessage(slot);
});
