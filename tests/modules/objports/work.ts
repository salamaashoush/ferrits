import { parentPort } from "node:worker_threads";

// The two annotations are what join the ends: this file and the one that
// started it never read each other, so the `postMessage` over there is checked
// against the parameter declared here.
interface Job {
  id: number;
  name: string;
  tags: string[];
  nested: { depth: number; label: string };
  // A table and a width, which cross the way a record does and for the same
  // reason. A typed array's payload is bytes, so the copy of one is a
  // `memcpy`; a table is walked key by key, and a key or a value that is
  // itself a record is the same question one level down.
  counts: Map<string, number>;
  seen: Set<string>;
  widths: Float64Array;
}

interface Done {
  id: number;
  answer: string;
  counts: number[];
}

parentPort!.on("message", (job: Job) => {
  const counts: number[] = [];
  for (const t of job.tags) counts.push(t.length);
  counts.push(job.nested.depth);
  for (const [k, v] of job.counts) counts.push(k.length + v);
  for (const s of job.seen) counts.push(s.length);
  counts.push(job.widths[0]!);
  parentPort!.postMessage({
    id: job.id,
    answer: job.name + "/" + job.nested.label,
    counts,
  });
});
