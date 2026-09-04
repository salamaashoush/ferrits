import { Worker } from "node:worker_threads";

const workers: Worker[] = [];
const got: number[] = [];

for (let i = 0; i < 2; i++) {
  const w = new Worker(new URL("./work.ts", import.meta.url));
  // Which worker answers first is a schedule rather than a result, so the
  // answers are sorted and printed once every one of them is in.
  w.on("message", (v: number) => {
    got.push(v);
    if (got.length < 6) return;
    got.sort((a, b) => a - b);
    console.log(got.join(","));
    for (const t of workers) t.terminate();
  });
  workers.push(w);
}

for (let i = 0; i < 2; i++) {
  for (let k = 1; k <= 3; k++) workers[i]!.postMessage(k);
}
