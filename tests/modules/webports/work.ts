import { parentPort } from "node:worker_threads";

interface Job {
  id: number;
  words: string[];
}

let seen = 0;
// A listener that removes itself: the handler attribute and a registered
// listener share one list, and `removeEventListener` takes this one off it
// while the attribute stays.
const once = (e: MessageEvent<Job>) => {
  parentPort!.postMessage("first listener saw " + e.data.id);
  parentPort!.removeEventListener("message", once);
};
parentPort!.addEventListener("message", once);
parentPort!.onmessage = (e: MessageEvent<Job>) => {
  seen++;
  const job = e.data;
  if (job.id === 0) {
    parentPort!.postMessage("done after " + seen);
    return;
  }
  parentPort!.postMessage(job.id + ": " + job.words.map((s) => s.toUpperCase()).join(","));
};
