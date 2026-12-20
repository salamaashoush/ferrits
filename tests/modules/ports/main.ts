// A message that is a string, which is the first value to cross a port here
// that is not a number.
//
// `postMessage`'s parameter is a function of its receiver, so what each end
// may send is in the type: `Ty::Worker` and `Ty::MessagePort` carry the pair
// and `crates/ferrits/src/infer/ports.rs` fills it from the annotation on the `message`
// listener at each end. A worker file and the file that starts it never read
// each other, so this is the one thing here that only whole-program
// compilation can do: the `postMessage` below is checked against a parameter
// declared in another file.
//
// The string is *shared* rather than copied. It is immutable, so the second
// one node's structured clone would have made is one no program can tell from
// this, and `ts_share_str` moves its count into the reference-count encoding's
// negative half so every later dup and drop of it from either thread is
// atomic. That is what makes this cost a store rather than a walk.
import { Worker } from "node:worker_threads";

const w = new Worker(new URL("./work.ts", import.meta.url));

const heard: string[] = [];
w.on("message", (answer: string) => {
  heard.push(answer);
  if (heard.length === 4) {
    console.log(heard.join(" | "));
    w.terminate();
  }
});

w.on("exit", (code: number) => {
  console.log("exit=" + code);
});

// A literal, which lives in read-only memory with a count of zero and is never
// counted at all, and a string built at run time, which is. Both cross the
// same way.
for (const word of ["alpha", "beta"]) w.postMessage(word);
w.postMessage("gam" + "ma");
w.postMessage("stop");
