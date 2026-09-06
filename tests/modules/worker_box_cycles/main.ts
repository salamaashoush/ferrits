import { Worker } from "node:worker_threads";
let total = 0;
let finished = 0;
for (let i = 0; i < 2; i++) {
  const worker = new Worker(new URL("./work.ts", import.meta.url));
  worker.on("message", (value: number) => { total += value; });
  worker.on("exit", () => {
    finished++;
    if (finished === 2) console.log(total);
  });
}
