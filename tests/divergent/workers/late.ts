// A worker's file the program names only by a string it computes: node finds
// it on disk, and it is not compiled into the binary here.
import { parentPort } from "node:worker_threads";

parentPort?.postMessage("late");
