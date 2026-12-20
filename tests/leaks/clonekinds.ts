// The message shapes that are not records, crossing a channel every turn.
//
//   ./target/release/ferrits --stats examples/leaks/clonekinds.ts -o /tmp/t
//   /tmp/t 500 && /tmp/t 1000
//
// `live=` on the last line has to be the same at both sizes.
//
// Five copies with five different owners, and each fails differently. A `Date`
// and a `RegExp` are objects the walk allocates and the delivery gives back. A
// `bigint` is *shared* rather than copied, so its count goes negative at the
// send and the release has to read that as a count rather than as a bug. An
// `Error` is an allocation plus two strings, one of them the walk's own. And a
// view is a buffer copied once and viewed twice, so the second view has to
// find the first one's copy in the memo rather than making a buffer nothing
// releases.
//
// A channel rather than a worker: both ends drain this loop, so a turn is a
// send and a delivery with no thread to start, and a thousand of them is a
// second rather than a minute.
import { MessageChannel } from "node:worker_threads";

interface Bag {
  when: Date;
  same: Date;
  big: bigint;
  why: Error;
  pattern: RegExp;
  head: Uint8Array;
  tail: Uint8Array;
}

const N = Number(process.argv[2] ?? "500");

const buf = new ArrayBuffer(32);
const bytes = new Uint8Array(buf);
for (let i = 0; i < 32; i++) bytes[i] = i;

let done = 0;
let total = 0;

function one(): void {
  const ch = new MessageChannel();
  ch.port2.on("message", (bag: Bag) => {
    total += bag.when.getTime() + bag.head.byteOffset + bag.why.message.length;
    total += bag.pattern.source.length + Number(bag.big % 7n) + bag.tail[0]!;
    ch.port1.close();
    done++;
    if (done === N) console.log("turns " + done + " " + total);
    else one();
  });
  const when = new Date(done);
  ch.port1.postMessage({
    when,
    same: when,
    big: 170141183460469231731687303715884105727n + BigInt(done),
    why: new Error("turn-" + done),
    pattern: /a(b+)c/g,
    head: new Uint8Array(buf, 4, 4),
    tail: new Uint8Array(buf, 12, 4),
  });
}

one();
