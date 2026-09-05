// `environmentData`, which is a keyed store a thread passes to the ones it
// starts. It is a *snapshot* rather than a shared table, which was measured
// against node rather than assumed: a `setEnvironmentData` after a worker
// started is invisible to it, and a worker's own is invisible to its parent.
//
// So each thread's table is its own from the moment `new Worker` runs, and
// nothing about it needs a lock. The strings in it are shared rather than
// copied, for the reason a string crossing a port is: they are immutable.
//
// The values are strings where node's are `any`. A store has one type for the
// whole program and there is no receiver to carry a pair, so `any` would be a
// tag on every read and a narrowing at every use.
import { Worker, setEnvironmentData, getEnvironmentData } from "node:worker_threads";

setEnvironmentData("level", "debug");
setEnvironmentData("base", "/srv");

const w = new Worker(new URL("./work.ts", import.meta.url));

let seen = 0;
w.on("message", (line: string) => {
  console.log(line);
  seen = seen + 1;
  if (seen === 1) {
    // After the spawn, so the worker never sees it.
    setEnvironmentData("level", "quiet");
    setEnvironmentData("late", "yes");
    w.postMessage(1);
  } else {
    console.log("parent level " + (getEnvironmentData("level") ?? "none"));
    console.log("parent fromWorker " + (getEnvironmentData("fromWorker") ?? "none"));
    w.terminate();
  }
});

w.on("exit", (code: number) => console.log("exit=" + code));

w.postMessage(0);
