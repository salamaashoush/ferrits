// tsc-diverges: TS2315 -- `@types/node` declares `MessageEvent` with no type
// parameter, and the standard's is `MessageEvent<T>`: what a port carries is
// read off that annotation here, which is the one a page's program writes.
// A `MessagePort`'s standard half, which node's has beside `on("message")`:
// `onmessage` and `addEventListener` hand the listener a `MessageEvent` whose
// `data` is the value, and every spelling shares one list, so listeners run in
// the order they were registered whichever way each was written.
//
// One channel receives at a time, so which of two ports the loop drains first
// is never the question; each port's own messages arrive in the order sent.
import { MessageChannel } from "node:worker_threads";

interface Point {
  x: number;
  y: number;
}

const points = new MessageChannel();
const words = new MessageChannel();
const mixed = new MessageChannel();

points.port1.onmessage = (e: MessageEvent<Point>) => {
  const p = e.data;
  console.log("point", p.x, p.y, e.type, e instanceof MessageEvent, JSON.stringify(e.origin), e.lastEventId === "");
  if (p.x === 3) {
    points.port1.close();
    words.port2.postMessage("first");
    words.port2.postMessage("second");
  }
};

let heard = 0;
words.port1.addEventListener("message", (e: MessageEvent<string>) => {
  console.log("word", e.data.toUpperCase());
  heard++;
  if (heard === 2) {
    words.port1.close();
    mixed.port2.postMessage(7);
  }
});

// A setter assigned twice replaces the handler in place rather than adding a
// second, and it keeps the place its first assignment took in the list.
mixed.port1.onmessage = (e: MessageEvent<number>) => console.log("replaced", e.data);
mixed.port1.addEventListener("message", (e: MessageEvent<number>) => console.log("listener", e.data));
mixed.port1.on("message", (n: number) => {
  console.log("on", n);
  if (n === 7) mixed.port1.close();
});
mixed.port1.onmessage = (e: MessageEvent<number>) => console.log("handler", e.data * 2);

points.port2.postMessage({ x: 1, y: 2 });
points.port2.postMessage({ x: 3, y: 4 });
