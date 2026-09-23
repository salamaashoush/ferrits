// A worker's port written the standard's way: the worker's own file listens
// with `parentPort.onmessage`, which is what a `MessagePort` in a page has, and
// what crosses is read off the `MessageEvent<T>` the listener declares, exactly
// as it is off an `on("message")` annotation.
import { Worker } from "node:worker_threads";

interface Job {
  id: number;
  words: string[];
}

const w = new Worker(new URL("./work.ts", import.meta.url));

w.on("message", (answer: string) => {
  console.log(answer);
  if (answer.startsWith("done")) w.terminate();
});
w.on("exit", (code: number) => console.log("exit=" + code));

const job: Job = { id: 1, words: ["alpha", "beta"] };
w.postMessage(job);
w.postMessage({ id: 2, words: ["gamma"] });
w.postMessage({ id: 0, words: [] });
