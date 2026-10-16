import { parentPort, workerData } from "node:worker_threads";
import { strings } from "./scan.ts";

const text = workerData as string;
parentPort!.postMessage(strings(new TextEncoder().encode(text)));
