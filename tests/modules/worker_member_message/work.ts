import { parentPort } from "node:worker_threads";
import type { Answer, Question } from "./protocol.ts";

const port = parentPort;
if (port) {
  port.on("message", (q: Question) => {
    const value = q.op === "square" ? String(q.n * q.n) : q.text.toUpperCase();
    port.postMessage({ id: q.id, value } satisfies Answer);
  });
}
