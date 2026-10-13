import { builtin } from "./builtin.ts";
import type { Settings } from "./settings.ts";

const port = builtin.workers.parentPort;
if (port) {
  const settings = builtin.workers.workerData as Settings;
  // One word and the thread is done: `once` leaves the port with no listener,
  // so the loop runs out of work and the worker exits 0 on its own.
  port.once("message", (word: string) => {
    const said = settings.prefix + word.toUpperCase().repeat(settings.repeat);
    const tags = settings.tags.join(",");
    const range = `${settings.limits.min}..${settings.limits.max}`;
    port.postMessage(`shout ${said} [${tags}] ${range} loud=${settings.loud} note=${settings.note}`);
  });
}
