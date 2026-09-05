// Two workers run this one file, and each of them gets its own `count` and its
// own `seen`.
//
// That is what shared-nothing means at the level a program can see. A file
// nothing but `new Worker` reaches has its module bindings emitted per thread,
// so the second worker starts from zero rather than from wherever the first
// had got to. If they shared, the counts below would interleave into
// 1,3,6,10,15,21 rather than running 1,3,6 twice.
import { parentPort, threadId } from "node:worker_threads";

let count = 0;
const seen: number[] = [];

parentPort!.on("message", (n: number) => {
  count += n;
  seen.push(n);
  parentPort!.postMessage(threadId * 1000 + count * 10 + seen.length);
});
