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
