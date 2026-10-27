// `null` in a slot whose type is a class with subclasses, among classes the
// cycle collector watches: the release of the slot dispatches on the vtable,
// and `null` is the persistent null block, which has none. Every stream's
// state holds an `errored: Error | null`.
import { EventEmitter } from "node:events";

class State {
  errored: Error | null = null;
  owner: EventEmitter | null = null;
}

class Coded extends Error {
  code = "E_CODED";
}

const e = new EventEmitter();
e.on("x", (n: number) => console.log("x", n));
e.emit("x", 1);

const s = new State();
s.owner = e;
s.errored = null;
s.errored = new Coded("first");
console.log(s.errored instanceof Coded, s.errored?.message);
s.errored = null;
s.errored = new Error("second");
s.errored = null;
console.log("done", s.errored, s.owner === e);
