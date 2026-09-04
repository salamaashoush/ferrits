import { parentPort } from "node:worker_threads";

// The two annotations are what join the ends: this file and the one that
// started it never read each other, so the `postMessage` over there is checked
// against the parameter declared here.
interface Job {
  id: number;
  name: string;
  tags: string[];
  nested: { depth: number; label: string };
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
  parentPort!.postMessage({
    id: job.id,
    answer: job.name + "/" + job.nested.label,
    counts,
  });
});
