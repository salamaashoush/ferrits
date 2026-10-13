// A worker's file the program names where the compiler can read it, which is
// what makes a `new Worker` handed a value have a file to choose.
import { parentPort } from "node:worker_threads";

parentPort?.postMessage("known");
