// node's `EventEmitter`: a typed subclass chaining off `on`, the order
// `newListener`, `prepend*` and `once` put listeners in, `errorMonitor`, an
// unhandled `error`, the listener limit and `removeAllListeners`.
import EventEmitter, { errorMonitor } from "node:events";

class Server extends EventEmitter<{ request: [string, number]; close: [] }> {
  listen(port: number): this {
    this.emit("request", "/", port);
    return this;
  }
}
const s = new Server();
s.on("request", (path, port) => console.log("request", path, port))
  .once("close", () => console.log("close once"))
  .listen(80);
s.emit("close");
s.emit("close");
console.log(s instanceof EventEmitter, s.listenerCount("request"), s.listenerCount("close"));

const e = new EventEmitter();
const order: string[] = [];
e.on("newListener", (name) => order.push("new:" + String(name)));
e.on("removeListener", (name) => order.push("removed:" + String(name)));
const f = () => order.push("f");
e.on("x", f);
e.prependListener("x", () => order.push("first"));
e.prependOnceListener("x", () => order.push("once-first"));
e.emit("x");
e.emit("x");
e.off("x", f);
e.emit("x");
console.log(order.join(" "));
console.log(e.eventNames(), e.listeners("x").length, e.rawListeners("x").length);

e.on(errorMonitor, (err) => console.log("monitor", (err as Error).message));
e.on("error", (err) => console.log("handled", (err as Error).message));
e.emit("error", new Error("bad"));
const bare = new EventEmitter();
try {
  bare.emit("error", new TypeError("thrown"));
} catch (err) {
  console.log("caught", (err as Error).name, (err as Error).message);
}
console.log(EventEmitter.defaultMaxListeners, bare.getMaxListeners(), bare.setMaxListeners(3).getMaxListeners());
e.removeAllListeners("x");
console.log(e.listenerCount("x"), order.slice(-2).join(" "));
e.removeAllListeners();
console.log(e.eventNames().length);
