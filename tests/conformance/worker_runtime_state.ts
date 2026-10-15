// Workers and the main thread shifting arrays, parsing documents, drawing
// random numbers and printing at once: each thread has its own of the
// runtime's scratch state, and the names a parse interns are shared whole.
import { Worker } from "node:worker_threads";

function run(): Promise<string> {
  const w = new Worker(new URL("./workers/runtime_state.ts", import.meta.url));
  return new Promise((resolve) => w.on("message", (m: { shifted: number; keys: number; drawn: number; text: string }) => {
    resolve(`${m.shifted} ${m.keys} ${m.drawn} ${m.text}`);
  }));
}
const pending = [run(), run(), run()];
const queue = Array.from({ length: 2000 }, (_, i) => `k${i % 50}`);
let total = 0;
while (queue.length > 0) total += JSON.parse(`{"${queue.shift()!}":2}`) ? 1 : 0;
console.log(total);
for (const line of await Promise.all(pending)) console.log(line);
