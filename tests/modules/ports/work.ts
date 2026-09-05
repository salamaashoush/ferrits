import { parentPort } from "node:worker_threads";

// What this end is handed is the annotation on the other end's listener, and
// what it sends is the annotation on this one. Neither file reads the other,
// so the two are joined while the program compiles rather than at run time.
let seen = 0;
parentPort!.on("message", (job: string) => {
  seen = seen + 1;
  if (job === "stop") {
    parentPort!.postMessage("done after " + seen);
    return;
  }
  parentPort!.postMessage(job.toUpperCase() + ":" + job.length);
});
