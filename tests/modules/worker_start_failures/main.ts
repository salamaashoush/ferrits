// What a worker started with a value says on its way out, and what
// `new Worker` says of a value it will not take. A thread that ends by itself
// exits 0; one that throws is `error` and then `exit` 1; a file that is not
// there is the same pair, after `online`; and a URL that is not a file's, or a
// string that is not a path, is a `TypeError` where the worker is made.
import { Worker } from "node:worker_threads";
import { quiet, throws } from "./files.ts";

interface Start {
  what: string;
  file: () => URL | string;
  data?: { kind: string; text: string } | number | string | boolean;
}

const absent: string = ["ab", "sent"].join("");
const starts: Start[] = [
  { what: "quiet, nothing handed", file: quiet },
  { what: "quiet, a number", file: quiet, data: 42 },
  { what: "quiet, a string", file: quiet, data: "text" },
  { what: "quiet, a boolean", file: quiet, data: false },
  { what: "throws at once", file: throws, data: { kind: "range", text: "out of range" } },
  { what: "throws in a timer", file: throws, data: { kind: "later", text: "too late" } },
  { what: "no such file", file: () => new URL(`./${absent}.ts`, import.meta.url) },
  { what: "not a file URL", file: () => new URL("https://example.com/worker.ts") },
  { what: "not a path", file: () => "worker.ts" },
  { what: "a URL as a string", file: () => "file:///worker.ts" },
];

function run(at: number): void {
  const start = starts[at];
  if (!start) return;
  const events: string[] = [];
  let worker: Worker;
  try {
    const file = start.file();
    const workerData = start.data;
    worker = typeof file === "string" ? new Worker(file, { workerData }) : new Worker(file, { workerData });
  } catch (e) {
    const error = e as Error;
    console.log(`${start.what}: threw ${error.name}: ${error.message}`);
    run(at + 1);
    return;
  }
  // Node delivers `error` on a channel of its own, so it may overtake the
  // messages the worker sent just before it threw. What arrived is printed at
  // `exit`, which comes after all of it, sorted by what kind of thing it was.
  worker.on("online", () => events.push("1 online"));
  worker.on("message", (m: string) => events.push(`2 message ${m}`));
  worker.on("error", (e: Error) => {
    const text = e.message.startsWith("Cannot find module '") && e.message.split("\n")[0]!.endsWith(`${absent}.ts'`) ? "Cannot find module" : e.message;
    events.push(`3 error ${e.name}: ${text}`);
  });
  worker.on("exit", (code: number) => {
    console.log(`${start.what}: ${events.sort().join(", ")}, exit ${code}`);
    run(at + 1);
  });
}

run(0);
