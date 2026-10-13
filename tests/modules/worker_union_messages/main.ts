// Unions of object types crossing a port both ways. A union told apart by a
// discriminant, spread into a literal that adds a property; one told apart by
// which properties a value has; and the rest of a union, which is what a
// worker answers with. Each member is copied by its own layout.
import { Worker } from "node:worker_threads";
import type { Answer, Asked, Index, Part, Task } from "./types.ts";

interface Reply {
  index?: Index;
  parts?: Part[];
  blobs?: string[];
  failed?: { message: string; code?: string };
}

const questions: Asked[] = [
  { op: "manifest", name: "left", version: "1.0.0" },
  { op: "pinned", name: "right", version: "2.0.0" },
  { op: "pick", spec: "mid" },
  { op: "pick", spec: "old", pinned: "0.9.0", options: { deprecated: true, limit: 3 } },
  { op: "pick", spec: "none", options: { limit: -1 } },
  { op: "pick", spec: "last", options: { deprecated: false, limit: 1 } },
];
const tasks: Task[] = [
  { whole: "a", parts: 1 },
  { whole: "b", parts: 3 },
  { part: { name: "p", data: [new Uint8Array([1, 2, 3]), new Uint8Array(2)] } },
  { whole: "boom", parts: 1 },
  { stop: true },
];

function show(reply: Reply): string {
  if (reply.index) return `index ${reply.index.files.join(",")} ${reply.index.total}`;
  if (reply.parts) return `parts ${reply.parts.map((p) => `${p.name}:${p.data.map((d) => Array.from(d).join("")).join("|")}`).join(" ")}`;
  if (reply.blobs) return `blobs ${reply.blobs.join(",")}`;
  return `failed ${reply.failed?.message} ${reply.failed?.code}`;
}

function unpack(): void {
  const worker = new Worker(new URL("./work.ts", import.meta.url));
  let sent = 0;
  const next = (): void => worker.postMessage(tasks[sent++]!);
  worker.on("message", (reply: Reply) => {
    console.log(show(reply));
    next();
  });
  worker.on("exit", (code: number) => console.log("unpack exit", code));
  next();
}

const asker = new Worker(new URL("./ask.ts", import.meta.url));
let seq = 0;
asker.on("message", (answer: Answer) => {
  console.log("answer", answer.id, answer.found, answer.cached, answer.failed?.message, answer.failed?.code);
});
asker.on("exit", (code: number) => {
  console.log("ask exit", code);
  unpack();
});
for (const question of questions) {
  const id = seq++;
  // The literal is one layout for each member the question may be.
  asker.postMessage({ ...question, id });
}
