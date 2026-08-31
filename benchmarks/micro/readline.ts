// stdin-lines: 300000
//
// Reading a file a line at a time, which is what a log filter is.
//
// The interface here is a promise per line and a question about whether the
// input ended, which is the same pair a `ReadableStream` answers, so this
// measures the pair as much as it measures the splitting. Two things it caught:
// taking a line off the front of the queue used to shuffle the rest down,
// which is quadratic and made this 2.3 seconds, and a descriptor no poller
// will take used to be read whole before the first line was handed over.
import { createInterface } from "node:readline";

const rl = createInterface({ input: process.stdin, terminal: false });
const start = Date.now();
let lines = 0;
let bytes = 0;
let commas = 0;
for await (const line of rl) {
  lines++;
  bytes += line.length;
  if (line.charCodeAt(0) === 57) commas++;
  if (line.indexOf(",") > 0) commas++;
}
console.log("readline:" + (Date.now() - start));
console.log("check:" + lines + ":" + bytes + ":" + commas);
