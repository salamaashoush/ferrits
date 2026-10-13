import { parentPort } from "node:worker_threads";
import type { Index, Part, Task } from "./types.ts";

// Three results with no property in common but the ones the others lack, as
// the three `return`s of one function are.
async function run(task: { whole: string; parts: number } | { part: Part }) {
  if ("part" in task) return { blobs: task.part.data.map((d) => `${task.part.name}/${d.byteLength}`) };
  if (task.whole === "boom") throw Object.assign(new Error("no such tarball"), { code: "ENOENT" });
  if (task.parts <= 1) {
    const index: Index = { files: [task.whole, "package.json"], total: 2 };
    return { index };
  }
  const parts: Part[] = [];
  for (let i = 0; i < task.parts; i++) {
    parts.push({ name: `${task.whole}${i}`, data: [new Uint8Array([i, i + 1, i + 2]).subarray(0, i + 1)] });
  }
  return { parts, transfer: parts.flatMap((part) => part.data.map((d) => d.buffer as ArrayBuffer)) };
}

const port = parentPort;
if (port) {
  port.on("message", (message: Task) => {
    if ("stop" in message) return port.close();
    run(message).then(
      // The rest of a union is a union, and so is what is sent.
      ({ transfer, ...reply }) => port.postMessage(reply, transfer ?? []),
      (error: unknown) => {
        const { message: text, code } = error as { message?: string; code?: string };
        port.postMessage({ failed: { message: String(text ?? error), code } });
      },
    );
  });
}
