// The worker half of `tests/leaks/worker_data.ts`, in this directory for the
// reason `echo.ts` is: on the main thread `parentPort` is null.
import { parentPort, workerData } from "node:worker_threads";

interface Handed {
  label: string;
  turn: number;
  tags: string[];
  inner: { depth: number; quiet?: boolean };
}

type Asked = ({ op: "sum"; values: number[] } | { op: "join"; words: string[] }) & { id: number };

parentPort!.on("message", (ask: Asked) => {
  // Every other question is answered without reading what was handed over.
  if (ask.op === "sum") {
    let total = ask.id;
    for (const v of ask.values) total += v;
    parentPort!.postMessage({ total });
    return;
  }
  const handed = workerData as Handed;
  const text = handed.label + handed.tags.join("") + ask.words.join("") + handed.inner.depth;
  parentPort!.postMessage({ text, reads: handed.inner.quiet ?? false });
});
