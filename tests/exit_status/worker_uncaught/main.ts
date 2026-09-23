// A worker that throws with nothing in the parent listening for `error`: the
// parent fails as an uncaught exception of its own would, so its pending timer
// never fires and the process exits 1 after what both threads printed.
//
// output-diverges: node prints a source excerpt and a stack trace to standard
// error, neither of which this compiler builds. What this pins is the exit
// status and that the parent reported it.
import { Worker } from "node:worker_threads";

const w = new Worker(new URL("./work.ts", import.meta.url));
w.on("message", (m: string) => console.log("parent heard", m));
w.on("exit", (code: number) => console.log("exit", code));
setTimeout(() => console.log("never printed"), 2000);
