// The worker half of `examples/leaks/objports.ts`, beside `echo.ts` and in
// this directory for the same reason: `examples/leaks/*.ts` is a glob every
// gate walks, and on the main thread `parentPort` is null.
import { parentPort } from "node:worker_threads";

interface Job {
  turn: number;
  name: string;
  tags: string[];
  inner: { depth: number; label: string };
}

interface Done {
  turn: number;
  answer: string;
  widths: number[];
}

parentPort!.on("message", (job: Job) => {
  const widths: number[] = [];
  for (const t of job.tags) widths.push(t.length);
  parentPort!.postMessage({
    turn: job.turn,
    answer: job.name + "/" + job.inner.label,
    widths,
  });
});
