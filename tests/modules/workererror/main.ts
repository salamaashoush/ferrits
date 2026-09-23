// A worker that throws, and nothing in it catches: node hands the parent's
// `error` listener what was thrown and then exits the worker with code 1. The
// `finally` on the way out runs first, and a builtin error keeps its class
// name while a program's own subclass arrives as an `Error` carrying its name,
// which is what node's copy does.
import { Worker } from "node:worker_threads";

const kinds = ["plain", "range", "custom", "finally", "timer", "rejection"];

// Node delivers `error` on a channel of its own, so it may overtake the
// messages the worker sent just before it threw. What arrives is printed at
// `exit`, which comes after both, so the order is the program's.
function run(i: number): void {
  if (i === kinds.length) return;
  const kind = kinds[i]!;
  const heard: string[] = [];
  let failed = "none";
  const w = new Worker(new URL("./work.ts", import.meta.url), { name: kind });
  w.on("message", (m: string) => heard.push(m));
  w.on("error", (e: Error) => {
    failed = `${e.name}: ${e.message} ${e instanceof Error}`;
  });
  w.on("exit", (code: number) => {
    console.log(kind, "heard", heard.join(", "), "| error", failed, "| exit", code);
    run(i + 1);
  });
}

run(0);
