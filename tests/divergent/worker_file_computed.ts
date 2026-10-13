// irreconcilable: a worker's file is compiled into the binary, and one the program names only by a string it computes is not in it.
//
// A worker here is an entry point this binary already has. A file handed to
// `new Worker` as a value is found among the ones the program names with
// `new URL("./w.ts", import.meta.url)`, each of which is compiled as one. The
// name below is put together while the program runs, so nothing says it is a
// worker's file while it is compiled, and it is not among them.
//
// Node finds the file on disk and runs it. Here the worker fails to start the
// way node's does for a file that is not there: `online`, then `error` with
// `Cannot find module`, then `exit` 1. The answer to a program that wants the
// file is to name it where the compiler can read it, as `known` does.
import { Worker } from "node:worker_threads";

export const known = (): URL => new URL("./workers/known.ts", import.meta.url);

const name: string = ["la", "te"].join("");
const worker = new Worker(new URL(`./workers/${name}.ts`, import.meta.url));
worker.on("message", (m: string) => console.log("message", m));
worker.on("error", (e: Error) => console.log("error", e.message.split("'")[0]));
worker.on("exit", (code: number) => console.log("exit", code));
