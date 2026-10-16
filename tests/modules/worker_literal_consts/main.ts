// The same scanner on the main thread and on a worker, which is what puts
// its module's bindings in thread-local storage.
import { Worker } from "node:worker_threads";
import { strings } from "./scan.ts";

const text = JSON.stringify({ a: 'say "hi"', b: ["x", "y\\"], c: { d: "e" } });
console.log("main", strings(new TextEncoder().encode(text)));
const w = new Worker(new URL("./work.ts", import.meta.url), { workerData: text });
w.on("message", (n: number) => console.log("worker", n));
