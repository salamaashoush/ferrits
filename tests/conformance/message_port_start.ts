// tsc-diverges: TS2315 -- `@types/node` declares `MessageEvent` with no type
// parameter, and the standard's is `MessageEvent<T>`.
// A port holds what reaches it until something starts it: a `message`
// listener by any spelling, or `start()`. Losing its last listener stops it
// again, and what arrives then waits for the next. `receiveMessageOnPort`
// takes from a port nothing has started.
import { MessageChannel, receiveMessageOnPort } from "node:worker_threads";

const late = new MessageChannel();
late.port1.postMessage(1);
late.port1.postMessage(2);

const events = new MessageChannel();
events.port1.postMessage("by addEventListener");

const taken = new MessageChannel();
taken.port1.postMessage(10);
taken.port1.postMessage(20);
console.log("taken synchronously:", JSON.stringify(receiveMessageOnPort(taken.port2)));

const stopped = new MessageChannel();
let first = 0;
const once = (e: MessageEvent<number>): void => {
  console.log("first listener", e.data);
  if (++first === 1) {
    stopped.port2.removeEventListener("message", once);
    stopped.port1.postMessage(4);
    setTimeout(() => {
      stopped.port2.onmessage = (f: MessageEvent<number>) => {
        console.log("second listener", f.data);
        stopped.port1.close();
      };
    }, 30);
  }
};

setTimeout(() => {
  late.port2.onmessage = (e: MessageEvent<number>) => {
    console.log("onmessage", e.data);
    if (e.data === 2) late.port2.close();
  };
  events.port2.addEventListener("message", (e: MessageEvent<string>) => {
    console.log("heard", e.data);
    events.port2.close();
  });
  taken.port2.on("message", (v: number) => {
    console.log("the rest", v);
    taken.port2.close();
  });
  stopped.port2.addEventListener("message", once);
  stopped.port1.postMessage(3);
}, 30);
