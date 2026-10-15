import { parentPort } from "node:worker_threads";

const queue = Array.from({ length: 2000 }, (_, i) => `k${i % 50}`);
let shifted = 0;
let keys = 0;
let drawn = 0;
while (queue.length > 0) {
  const name = queue.shift()!;
  shifted += name.length;
  const doc = JSON.parse(`{"${name}":1,"integrity":"sha512-${name}"}`) as Record<string, unknown>;
  keys += Object.keys(doc).length;
  if (Math.random() < 1) drawn++;
}
parentPort!.postMessage({ shifted, keys, drawn, text: `${[queue.length, { at: shifted }]}` });
