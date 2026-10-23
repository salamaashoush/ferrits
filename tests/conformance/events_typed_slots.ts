// A typed emitter keeps each name's listeners at the type its events carry,
// and a name reached through a wider type still reaches every listener: an
// `on` and an `emit` through a `string`, and the operations that read every
// list whatever its type.
import { EventEmitter } from "node:events";

class Feed extends EventEmitter<{ data: [number, string]; end: [] }> {}
const feed = new Feed();
const seen: string[] = [];
const first = (n: number, s: string): void => {
  seen.push(`first ${n} ${s}`);
};
feed.on("data", first);
feed.prependListener("data", (n, s) => seen.push(`prepended ${n * 2} ${s}`));
feed.once("data", (n) => seen.push(`once ${n}`));
feed.on("data", (n) => {
  seen.push(`last ${n}`);
  feed.off("data", first);
});

const name: string = "data";
feed.on(name, (...args: any[]) => seen.push(`wide ${args.join(",")}`));
console.log(feed.listenerCount("data"), feed.rawListeners("data").length, feed.listeners("data").includes(first));
console.log(feed.emit("data", 1, "a"));
console.log(feed.emit(name, 2, "b"));
console.log(feed.emit("end"), feed.listenerCount("data"));
feed.on("end", () => seen.push("ended"));
feed.emit("end");
for (const line of seen) console.log(line);
console.log(feed.eventNames());

// A name whose last listener went comes back at the end, as node's key does.
const order = new EventEmitter();
const noop = (): void => {};
order.on("a", noop);
order.on("b", noop);
order.off("a", noop);
order.on("c", noop);
order.on("a", noop);
console.log(order.eventNames(), order.listenerCount("a"), order.emit("a"));
order.removeAllListeners("a");
console.log(order.eventNames(), order.emit("a"));
for (let i = 0; i < 40; i++) {
  order.once(`req${i}`, noop);
  order.emit(`req${i}`);
}
console.log(order.eventNames());

// A `once` through `rawListeners`: the same wrapper each time, calling it
// fires the registration once, and `off` given it takes that one off.
const raw = new EventEmitter();
const hit = (tag: string): void => console.log("hit", tag);
raw.once("x", hit);
raw.on("x", hit);
raw.once("x", hit);
const wrappers = raw.rawListeners("x");
console.log(wrappers.length, wrappers[0] === raw.rawListeners("x")[0], wrappers[1] === hit, raw.listenerCount("x", wrappers[0]!));
(wrappers[0] as (tag: string) => void)("direct");
(wrappers[0] as (tag: string) => void)("again");
console.log(raw.listenerCount("x"));
raw.off("x", raw.rawListeners("x")[1]!);
console.log(raw.listenerCount("x"), raw.emit("x", "emitted"), raw.listenerCount("x"));
