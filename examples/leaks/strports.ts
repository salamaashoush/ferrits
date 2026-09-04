// A string crossing a port, every turn.
//
//   ./target/release/tsllvm --stats examples/leaks/strports.ts -o /tmp/t
//   /tmp/t 200 && /tmp/t 400
//
// `live=` on the last line has to be the same at both sizes.
//
// A string is the one counted value that crosses a port, and it crosses by
// being *shared* rather than copied: `ts_share_str` moves its count into the
// encoding's negative half, so every dup and drop of it from either thread is
// atomic from then on. Three references are in play and each fails
// differently.
//
// The sender takes one for the message, because the binding it was posted from
// may go before the delivery runs. The delivery gives that one back, the
// listener borrowing it exactly as every other emitter's pointer argument is
// borrowed. And the string the worker builds and sends back is made on one
// thread and released on another, which is what the atomic half is for: a
// plain increment from two threads is a lost update no sanitiser calls a race.
//
// The string is built rather than written out. A literal lives in read-only
// memory with a count of zero and is never counted at all, so one would prove
// nothing.
import { Worker } from "node:worker_threads";

const N = Number(process.argv[2] ?? "200");

let made = 0;
let chars = 0;

function one(): void {
  const w = new Worker(new URL("./workers/echostr.ts", import.meta.url));
  w.on("message", (answer: string) => {
    chars += answer.length;
    w.terminate();
  });
  w.on("exit", (_code: number) => {
    made++;
    if (made === N) console.log("chars " + chars);
    else one();
  });
  w.postMessage("turn-" + made);
}

one();
