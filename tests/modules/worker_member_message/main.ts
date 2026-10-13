// A message the far end reads at a union, sent as something other than the
// union: a value its declaration narrowed to one member, a literal with no
// type written on it, one with a property more than any member has, and a
// spread of one member. Each is read by the discriminant it carries.
import { Worker } from "node:worker_threads";
import type { Answer, Question } from "./protocol.ts";

const worker = new Worker(new URL("./work.ts", import.meta.url));

const narrowed: Question = { op: "square", n: 3, id: 0 };
const loose = { op: "name", text: "loose", id: 1 };
const wider = { op: "square", n: 5, id: 2, note: "ignored" };
const one = { op: "name", text: "spread" } as const;

const heard: string[] = [];
worker.on("message", (answer: Answer) => {
  heard[answer.id] = answer.value;
  if (heard.filter((value) => value !== undefined).length < 4) return;
  for (const [id, value] of heard.entries()) console.log(id, value);
  void worker.terminate();
});

worker.postMessage(narrowed);
worker.postMessage(loose);
worker.postMessage(wider);
worker.postMessage({ ...one, id: 3 });
