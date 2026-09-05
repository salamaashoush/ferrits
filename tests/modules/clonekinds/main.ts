// The message shapes that are neither a record nor a container: a `Date`, a
// `bigint`, an `Error`, a `RegExp` and a view over a buffer.
//
// Each is a copy of its own kind rather than a walk over fields. A `Date` is
// the instant it holds and a `RegExp` its source and its flags, both through
// the memo, so two fields holding one of them arrive as one copy. A `bigint`
// is immutable and so is *shared*, exactly as a string is, which is the one
// count here two threads hold at once. An `Error` arrives as an `Error` with
// its `message` and its `name`, node's clone having dropped the prototype.
//
// A view is the one that is not the object it looks like: node copies the
// *buffer* and views the copy at the source's own offset, so `byteOffset`
// survives the crossing and the two views below arrive over one buffer.
import { Worker } from "node:worker_threads";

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

const w = new Worker(new URL("./work.ts", import.meta.url));

let seen = 0;
w.on("message", (r: Report) => {
  console.log(r.line);
  seen = seen + 1;
  if (seen === 2) w.terminate();
});

w.on("exit", (code: number) => {
  console.log("exit=" + code);
});

const buf = new ArrayBuffer(16);
const bytes = new Uint8Array(buf);
for (let i = 0; i < 16; i++) bytes[i] = i + 1;

const when = new Date(1700000000000);
const big = 170141183460469231731687303715884105727n;
const bag: Bag = {
  when,
  same: when,
  big,
  why: new Error("over there"),
  pattern: /a(b+)c/g,
  head: new Uint8Array(buf, 4, 4),
  tail: new Uint8Array(buf, 8, 4),
};
w.postMessage(bag);
w.postMessage(bag);

// The copy went with the message, so what the worker reads is the bytes as
// they were at the send rather than these.
bytes[8] = 99;
console.log("here " + big + " " + when.getTime() + " " + bag.head.byteOffset);
