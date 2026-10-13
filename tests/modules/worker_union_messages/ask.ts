import { parentPort } from "node:worker_threads";
import type { Answer, Question } from "./types.ts";

function answer(q: Question): Answer {
  if (q.op === "pick") {
    const limit = q.options?.limit ?? 0;
    if (limit < 0) return { id: q.id, failed: { message: `no version of ${q.spec}`, code: "ENOVERSION" } };
    return { id: q.id, found: `${q.spec}@${q.pinned ?? "latest"}`, cached: q.options?.deprecated };
  }
  return { id: q.id, found: `${q.op}:${q.name}@${q.version}`, cached: q.op === "pinned" };
}

const port = parentPort;
if (port) {
  port.on("message", (question: Question) => {
    port.postMessage(answer(question));
    if (question.op === "pick" && question.spec === "last") port.close();
  });
}
