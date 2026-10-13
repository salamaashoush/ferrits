import { parentPort, workerData } from "node:worker_threads";
import type { Answer, Config, Question } from "./protocol.ts";

const port = parentPort;
if (port) {
  const config = workerData as Config;
  let answered = 0;
  port.on("message", (q: Question) => {
    answered += 1;
    const value = q.op === "square" ? String(q.n * q.n * config.scale) : `${q.text}#${answered}`;
    port.postMessage({ id: q.id, from: config.label, value } satisfies Answer);
  });
  // Hello: the thread is up, under the name it was handed.
  port.postMessage({ id: -1, from: config.label, value: "ready" } satisfies Answer);
}
