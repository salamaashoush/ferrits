// The shapes a message may hold that are not records, arrays and tables, over
// a channel rather than in one thread.
//
// `structured_clone.ts` is the same walk under its own name and checks the
// copy; this checks the crossing, which is the half that has to release what
// it made on the thread that reads it. Both ends drain this loop, so the order
// is the one the sends were in and nothing here depends on a schedule.

import { MessageChannel } from "node:worker_threads";

interface Bag {
  when: Date;
  why: Error;
  big: bigint;
  pattern: RegExp;
  slice: Uint8Array;
  view: DataView;
  same: Date;
}

const buf = new ArrayBuffer(16);
const bytes = new Uint8Array(buf);
for (let i = 0; i < 16; i++) bytes[i] = i + 1;

const when = new Date(1000000);
const ch = new MessageChannel();
ch.port2.on("message", (bag: Bag) => {
  console.log(bag.when.getTime(), bag.same === bag.when, bag.when.toISOString());
  console.log(bag.why.message, bag.why.name, bag.why instanceof Error);
  console.log(bag.big, bag.big === 900719925474099123n);
  console.log(bag.pattern.source, bag.pattern.flags, bag.pattern.test("aaab"));
  console.log(bag.slice.byteOffset, bag.slice.byteLength, bag.slice.buffer.byteLength);
  console.log(Array.from(bag.slice).join(","));
  console.log(bag.view.byteOffset, bag.view.getUint8(0), bag.view.buffer === bag.slice.buffer);
  ch.port1.close();
});

ch.port1.postMessage({
  when,
  why: new Error("thrown over there"),
  big: 900719925474099123n,
  pattern: /a+b/g,
  slice: new Uint8Array(buf, 4, 4),
  view: new DataView(buf, 4, 8),
  same: when,
});
