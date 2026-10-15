import { parentPort } from "node:worker_threads";
import type { Entry } from "../worker_shared_values.ts";

parentPort!.on("message", (m: { entries: Entry[]; note: string }) => {
  const names = m.entries.map((e) => `${e.name}:${e.integrity.length}:${e.size}`);
  parentPort!.postMessage({ names, note: m.note.toUpperCase(), index: m.entries[0] });
  parentPort!.close();
});
