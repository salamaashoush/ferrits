// A value whose type is a view crosses a port as the value behind it, and
// the strings a message carries are shared with the worker: held again on
// this thread through a value of several types, each keeps its own count.
import { Worker } from "node:worker_threads";

export interface Entry { name: string; integrity: string; size: number }
const fromDoc = JSON.parse('{"name":"doc","integrity":"sha512-doc","size":3}') as Entry;
const made: Entry = { name: "made", integrity: `sha512-${"m".repeat(8)}`, size: 8 };
class Kept implements Entry {
  name: string;
  integrity: string;
  size: number;
  constructor(name: string, integrity: string, size: number) {
    this.name = name;
    this.integrity = integrity;
    this.size = size;
  }
}
const entries: Entry[] = [fromDoc, made, new Kept("kept", "sha512-kept", 4)];
const held: (string | number)[] = [];
const w = new Worker(new URL("./workers/shared_values.ts", import.meta.url));
const reply = new Promise<{ names: string[]; note: string; index: Entry }>((resolve) => w.on("message", resolve));
w.postMessage({ entries, note: made.integrity });
for (let i = 0; i < 100; i++) held.push(i % 2 ? made.integrity : made.size);
const back = await reply;
held.length = 50;
console.log(back.names.join(" "), back.note, back.index.name, back.index.integrity);
console.log(made.integrity, held.filter((h) => typeof h === "string").length, entries.map((e) => e.integrity).join(","));
