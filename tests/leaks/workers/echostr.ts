// The worker half of `tests/leaks/strports.ts`, beside `echo.ts` and in
// this directory for the same reason: `tests/leaks/*.ts` is a glob every
// gate walks, and on the main thread `parentPort` is null.
import { parentPort } from "node:worker_threads";

parentPort!.on("message", (word: string) => {
  parentPort!.postMessage(word + "!");
});
