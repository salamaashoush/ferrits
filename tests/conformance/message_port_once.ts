// `addEventListener`'s `{ once: true }` on a port, and a listener that writes
// `MessageEvent` bare, which is `MessageEvent<any>`: what crossed is read off
// the port, as it is for a listener with no annotation at all.
import { MessageChannel } from "node:worker_threads";

const ch = new MessageChannel();
ch.port1.addEventListener("message", (e) => console.log("once", e.data), { once: true });
ch.port1.onmessage = (e: MessageEvent) => {
  console.log("handler", e.data + 1);
  if (e.data === 4) ch.port1.close();
};
ch.port2.postMessage(3);
ch.port2.postMessage(4);
