// A port closed from inside its own listener, in node's order. The closing end
// stops sending at once and stops hearing in its loop's close phase, so what
// the far end sends in the same turn still arrives, and so does everything
// queued ahead of it. The far end is told after the last message and closes in
// a turn of its own; what it sends after that goes nowhere.
import { MessageChannel } from "node:worker_threads";

const ch = new MessageChannel();
ch.port1.on("message", (n: number) => {
  console.log("port1 got", n);
  if (n === 3) {
    ch.port1.close();
    ch.port2.postMessage(99);
    ch.port1.postMessage(7);
    setTimeout(() => ch.port2.postMessage(100), 5);
  }
});
ch.port2.on("message", (n: number) => console.log("port2 got", n));
ch.port1.on("close", () => console.log("port1 closed"));
ch.port2.on("close", () => console.log("port2 closed"));
ch.port2.postMessage(3);
ch.port2.postMessage(4);
ch.port2.postMessage(5);
setTimeout(() => console.log("later"), 30);
