// A module with top-level state imported by the main thread and by a worker:
// node gives each thread its own instance of every module it imports, so the
// state is evaluated once on each and written on each without the other
// seeing it. The worker's own file is imported here as well, for a function,
// and a third file for a type alone, which evaluates nothing by itself.
import { Worker } from "node:worker_threads";
import type { Named } from "./names.ts";
import { bump, describe, Tally } from "./state.ts";
import { evaluated } from "./trace.ts";
import { begin } from "./work.ts";

const me: Named = { name: "main" };
bump(me.name);
bump(me.name);
Tally.add(5);
console.log("main before", describe(), "begun", begin(), "evaluated", evaluated.join(","));

function turn(at: number): void {
  if (at === 2) {
    console.log("main after", describe(), "begun", begin(), "evaluated", evaluated.join(","));
    return;
  }
  const worker = new Worker(new URL("./work.ts", import.meta.url));
  worker.on("message", (line: string) => console.log(`worker ${at}:`, line));
  worker.on("exit", (code: number) => {
    console.log(`worker ${at} exit`, code);
    turn(at + 1);
  });
  worker.postMessage("first");
  worker.postMessage("last");
}

turn(0);
