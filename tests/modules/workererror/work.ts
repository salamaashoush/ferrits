import { parentPort, threadName } from "node:worker_threads";

class Custom extends Error {
  constructor(message: string) {
    super(message);
    this.name = "Custom";
  }
}

parentPort!.postMessage("start");
const kind = threadName;
if (kind === "plain") throw new Error("boom");
if (kind === "range") throw new RangeError("out of range");
if (kind === "custom") throw new Custom("mine");
if (kind === "finally") {
  try {
    throw new Error("after finally");
  } finally {
    parentPort!.postMessage("finally ran");
  }
}
if (kind === "timer") {
  setTimeout(() => {
    parentPort!.postMessage("before");
    throw new Error("in a timer");
  }, 5);
  setTimeout(() => parentPort!.postMessage("never"), 50);
}
if (kind === "rejection") {
  Promise.reject(new Error("rejected"));
}
