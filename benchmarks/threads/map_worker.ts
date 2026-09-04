// One worker's share of the map. The array is the parent's bytes, reached
// through `workerData`, and the slice is whichever index the parent posted:
// nothing is copied in either direction.
import { parentPort, workerData } from "node:worker_threads";

const data = new Float64Array(workerData!);
const W = 8;

parentPort!.on("message", (slot: number) => {
  const n = data.length;
  const from = Math.floor((n * slot) / W);
  const to = Math.floor((n * (slot + 1)) / W);
  for (let i = from; i < to; i++) {
    let y = data[i]!;
    for (let k = 0; k < 24; k++) y = Math.sqrt(y + 1.0) * 1.5;
    data[i] = y;
  }
  parentPort!.postMessage(slot);
});
