import { parentPort } from "node:worker_threads";

interface Bag {
  when: Date;
  same: Date;
  big: bigint;
  why: Error;
  pattern: RegExp;
  head: Uint8Array;
  tail: Uint8Array;
}

interface Report {
  line: string;
}

parentPort!.on("message", (bag: Bag) => {
  const parts: string[] = [];
  parts.push(bag.when.toISOString());
  parts.push(String(bag.same === bag.when));
  parts.push(String(bag.big));
  parts.push(bag.why.name + ": " + bag.why.message);
  parts.push(bag.pattern.source + "/" + bag.pattern.flags);
  parts.push(String(bag.pattern.test("xabbc")));
  parts.push(bag.head.byteOffset + "+" + bag.head.byteLength);
  parts.push(String(bag.head.buffer === bag.tail.buffer));
  parts.push(String(bag.tail[0]));
  parentPort!.postMessage({ line: parts.join(" ") });
});
