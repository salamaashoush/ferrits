import { parentPort } from "node:worker_threads";

const heard: number[] = [];
setTimeout(() => {
  parentPort!.on("message", (n: number) => {
    heard.push(n);
    if (heard.length === 2) parentPort!.postMessage(heard.join(" and "));
  });
}, 50);
