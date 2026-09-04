// A parallel map over a large array, which is the only thing that says whether
// threads were worth having. `NEXT-CONCURRENCY.md` asks for exactly this and
// says a microbenchmark will not answer it.
//
// The array is a `SharedArrayBuffer` and nothing is copied: each worker writes
// its own slice of the same bytes, and what crosses a port is the slot number.
// The kernel is `Math.sqrt` alone, which is correctly rounded everywhere, so
// the checksum is the same in every engine and in Rust.
import { Worker } from "node:worker_threads";

const N = 8_000_000;
const W = 8;

const sab = new SharedArrayBuffer(N * 8);
const data = new Float64Array(sab);
for (let i = 0; i < N; i++) data[i] = i;

const workers: Worker[] = [];
let done = 0;
const start = Date.now();

for (let w = 0; w < W; w++) {
  const worker = new Worker(new URL("./map_worker.ts", import.meta.url), { workerData: sab });
  worker.on("message", (_slot: number) => {
    done++;
    if (done === W) {
      const ms = Date.now() - start;
      let sum = 0;
      for (let i = 0; i < N; i++) sum += data[i]!;
      console.log("parallel_map_ms:" + ms);
      console.log("check:" + Math.round(sum));
      for (const t of workers) t.terminate();
    }
  });
  workers.push(worker);
}
for (let w = 0; w < W; w++) workers[w]!.postMessage(w);
