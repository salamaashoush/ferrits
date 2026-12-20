// What a callback `node:fs` hands a program is a poll-phase callback in node,
// and here it is the promise half plus a continuation. The difference a
// program can see is one thing: whether the tick queue is drained before the
// next microtask.
//
// A microtask says the drain is part-way through, so the tick queue is not
// looked at again until it is exhausted. A callback node runs in the poll
// phase says nothing of the kind, so its ticks go first, and this used to come
// out the other way round.
import fs from "node:fs";

const log: string[] = [];
const path = "/tmp/ferrits-fs-callback-order.txt";
fs.writeFileSync(path, "x");

fs.readFile(path, (): void => {
  log.push("callback");
  process.nextTick((): void => { log.push("tick"); });
  void Promise.resolve().then((): void => { log.push("micro"); });
  // A timer armed here still comes after both, which is the half that was
  // already right: an I/O callback runs before the timers of the next turn.
  setTimeout((): void => { log.push("timer"); }, 0);
  setTimeout((): void => {
    console.log(log.join(" "));
    fs.unlinkSync(path);
  }, 20);
});
