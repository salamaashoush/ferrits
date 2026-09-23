// engine-lacks: wasi the process's descriptor table, which a module cannot list, `/dev/fd` being the host's
//
// A worker that has finished holds no descriptor. Its loop had a poller and a
// wake of its own, and nothing closed them, so every worker a program started
// kept two open for the life of the process: three hundred had left six
// hundred, and a server starting workers on demand ran out.
import { Worker } from "node:worker_threads";
import { readdirSync } from "node:fs";

const count = 64;
const open = (): number => readdirSync("/dev/fd").length;
let before = 0;
let started = 0;

function next(): void {
  if (started === count) {
    const grown = open() - before;
    console.log("descriptors grew by less than one a worker:", grown < count);
    return;
  }
  started++;
  const w = new Worker(new URL("./work.ts", import.meta.url));
  w.on("message", (m: number) => {
    if (m === 1) w.terminate();
  });
  w.on("exit", () => next());
}

// One worker first, so what the parent's own loop opens is counted before.
const first = new Worker(new URL("./work.ts", import.meta.url));
first.on("message", () => first.terminate());
first.on("exit", () => {
  before = open();
  next();
});
