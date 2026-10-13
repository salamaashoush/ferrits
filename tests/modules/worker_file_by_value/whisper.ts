import { builtin } from "./builtin.ts";

const port = builtin.workers.parentPort;
if (port) {
  // Read at a type narrower than what was sent: the properties it names are
  // the ones it reads.
  const settings = builtin.workers.workerData as { prefix: string; tags: string[] };
  port.once("message", (word: string) => {
    port.postMessage(`whisper ${settings.prefix}${word.toLowerCase()} (${settings.tags.length} tags)`);
  });
}
