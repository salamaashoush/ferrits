import { Worker, isMainThread, threadId } from "node:worker_threads";

console.log("parent: main=" + isMainThread + " thread=" + threadId);

const w = new Worker(new URL("./work.ts", import.meta.url));
console.log("worker thread=" + w.threadId);

const squares: number[] = [];
w.on("message", (n: number) => {
  if (n < 0) {
    console.log("worker saw " + -n + " messages");
    w.terminate();
    return;
  }
  squares.push(n);
  if (squares.length === 4) {
    console.log("squares=" + squares.join(","));
    w.postMessage(0);
  }
});

w.on("exit", (code: number) => {
  console.log("exit=" + code);
});

for (let i = 1; i <= 4; i++) w.postMessage(i);
