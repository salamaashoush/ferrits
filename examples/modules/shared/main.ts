import { Worker } from "node:worker_threads";

// Two counters, then eight doubles: one buffer, no copies, and two threads
// writing disjoint halves of it.
const sab = new SharedArrayBuffer(8 + 64);
const counters = new Int32Array(sab, 0, 2);
const values = new Float64Array(sab, 8, 8);
for (let i = 0; i < 8; i++) values[i] = i + 1;

const workers: Worker[] = [];
let done = 0;

for (let w = 0; w < 2; w++) {
  const worker = new Worker(new URL("./work.ts", import.meta.url), { workerData: sab });
  // Which worker answers first is a schedule rather than a result, so nothing
  // is printed until both have.
  worker.on("message", (_slot: number) => {
    done++;
    if (done < 2) return;
    console.log("values=" + Array.from(values).join(","));
    console.log("ran=" + Atomics.load(counters, 0) + " slots=" + Atomics.load(counters, 1));
    for (const t of workers) t.terminate();
  });
  workers.push(worker);
}

for (let w = 0; w < 2; w++) workers[w]!.postMessage(w);
