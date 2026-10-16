// Four workers at once through the runtime's JSON writer, `sort`, `inspect`
// and the pattern compiler, each of which kept its working state in one copy
// for the whole process. Two workers writing JSON together wrote into one
// buffer, which is how upm's registry threads corrupted the heap.
import { Worker } from "node:worker_threads";

const results: { id: number; digest: number }[] = [];
const workers: Worker[] = [];
for (let id = 0; id < 4; id++) {
  const w = new Worker(new URL("./work.ts", import.meta.url), { workerData: id });
  w.on("message", (r: { id: number; digest: number }) => {
    results.push(r);
    if (results.length < 4) return;
    results.sort((a, b) => a.id - b.id);
    for (const r of results) console.log(r.id, r.digest);
  });
  w.on("error", (e: Error) => console.log("error", e.message));
  workers.push(w);
}
