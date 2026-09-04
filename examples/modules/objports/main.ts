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

const shared = { depth: 7, label: "shared" };
const job: Job = { id: 1, name: "one", tags: ["a", "b"], nested: shared };
w.postMessage(job);
// The copy went with the message, so what the worker answers for `id: 1`
// carries the name this had at the send and not the one below.
job.name = "mutated after the send";
w.postMessage({ id: 2, name: "two", tags: [], nested: { depth: 0, label: "x" } });
w.postMessage({ id: 3, name: "three", tags: ["z"], nested: shared });
console.log("still " + job.nested.label + " " + shared.depth);
