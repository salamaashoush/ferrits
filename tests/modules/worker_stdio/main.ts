// A worker's output is written by the parent from its loop, as node's is: a
// line the worker prints at once still lands after everything the parent's
// current turn prints, however long that turn runs, and before its `exit`.
import { Worker } from "node:worker_threads";

const w = new Worker(new URL("./work.ts", import.meta.url));
const until = Date.now() + 200;
while (Date.now() < until) {}
console.log("parent: after a busy turn");
process.stdout.write("parent: written\n");
w.on("exit", (code: number) => console.log("exit=" + code));
