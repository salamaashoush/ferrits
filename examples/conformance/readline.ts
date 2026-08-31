// stdin: alpha\nbeta\ngamma\n
//
// `node:readline`, over the standard input the runner feeds this file.
//
// Three ways of reading the same lines, which is what node's interface is used
// for: `for await`, `question`, and a `line` listener. The three are one pair
// of helpers underneath -- a promise per line and a question about whether the
// input ended -- which is the same pair an async generator and a
// `ReadableStream` already answer.
import { createInterface } from "node:readline";

const rl = createInterface({ input: process.stdin, terminal: false });

console.log(JSON.stringify(rl.getPrompt()));
rl.setPrompt("$ ");
console.log(JSON.stringify(rl.getPrompt()));

let n = 0;
for await (const line of rl) {
  n++;
  console.log(n, JSON.stringify(line), line.toUpperCase());
}
console.log("lines", n);

// The input has ended, so a second walk sees nothing rather than hanging.
let after = 0;
for await (const line of rl) {
  after++;
  console.log("unexpected", line);
}
console.log("after", after);
