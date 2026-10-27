// A generic class over an emitter emits at its own type parameter, which is a
// different `T` from the event map the emitter's methods are declared under.
import { EventEmitter } from "node:events";
class Box<T> extends EventEmitter<{ data: [T] }> {
  put(v: T): void { this.emit("data", v); }
}
const b = new Box<string>();
b.on("data", (s) => console.log("got", s.length));
b.put("abc");
class Plain extends EventEmitter<{ data: [number] }> {
  put(v: number): void { this.emit("data", v); }
}
const p = new Plain();
p.on("data", (n) => console.log("n", n));
p.put(4);
