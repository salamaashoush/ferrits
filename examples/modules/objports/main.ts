// A message that is an object, which is the first value to cross a port here
// that has to be copied.
//
// A number crosses as a word and a string crosses by being *shared*, which is
// sound because a string is immutable. An object is neither: node's
// `postMessage` structured-clones, so a sender that keeps its value has to see
// an unchanged one. The copy is a function the emitter writes per layout,
// walking the fields the way the release for the same layout already does, and
// `runtime/clone.c` holds the one part no layout decides.
//
// That part is the memo, and it is what makes this a structured clone rather
// than a deep copy. `nested` below is sent twice under one binding, and the
// two copies the worker receives are two objects because the two messages are;
// within one message, two fields holding one object hold one copy. An object
// that reaches itself terminates for the same reason.
import { Worker } from "node:worker_threads";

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

const w = new Worker(new URL("./work.ts", import.meta.url));

let seen = 0;
w.on("message", (d: Done) => {
  console.log(d.id + " " + d.answer + " [" + d.counts.join(",") + "]");
  seen = seen + 1;
  if (seen === 3) w.terminate();
});

w.on("exit", (code: number) => {
  console.log("exit=" + code);
});

function bag(n: number): Job {
  const widths = new Float64Array(2);
  widths[0] = n * 10;
  return {
    id: n,
    name: "n" + n,
    tags: [],
    nested: { depth: n, label: "x" },
    counts: new Map<string, number>([["k", n]]),
    seen: new Set<string>(["s"]),
    widths,
  };
}

const shared = { depth: 7, label: "shared" };
const job: Job = { ...bag(1), name: "one", tags: ["a", "b"], nested: shared };
w.postMessage(job);
// The copy went with the message, so what the worker answers for `id: 1`
// carries the name this had at the send, and the table below is the sender's
// rather than the one the worker read.
job.name = "mutated after the send";
job.counts.set("k", 999);
w.postMessage({ ...bag(2), name: "two" });
w.postMessage({ ...bag(3), name: "three", tags: ["z"], nested: shared });
console.log("still " + job.nested.label + " " + shared.depth + " " + job.counts.get("k"));
