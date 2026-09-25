// The names `@types/node` declares under the global `NodeJS` namespace, each
// the type this compiler already has for what it names: a timer's handle,
// the environment's record, a dictionary, and the error a failed system call
// throws.
import { readFileSync } from "node:fs";

const timer: NodeJS.Timeout = setTimeout(() => {}, 1);
clearTimeout(timer);
const env: NodeJS.ProcessEnv = process.env;
console.log(typeof env.PATH);
const counts: NodeJS.Dict<number> = {};
counts.a = 1;
console.log(counts.a, counts.b);
const signal: NodeJS.Signals = "SIGTERM";
console.log(signal);
try {
  readFileSync("/nonexistent/probe");
} catch (e) {
  const err = e as NodeJS.ErrnoException;
  console.log(err.code, err.errno, err.syscall, err.path);
}
