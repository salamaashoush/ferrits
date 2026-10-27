// One event with listeners of different arities, some taking an argument of
// a subclass instance: each listener is handed what `emit` was given.

import { EventEmitter } from "node:events";
class S extends EventEmitter { n = "s"; }
class R<T> extends S { t: T | undefined = undefined; }
interface Info { h: boolean }
const e2 = new S();
e2.on("u", () => console.log("zero2"));
e2.on("u", (r: S) => console.log("one2", r.n));
e2.emit("u", new R<string>());
const e = new S();
e.on("u", () => console.log("zero"));
e.on("u", (r: S, info?: Info) => { console.log("two", r.n, info?.h); if (info) info.h = true; });
const info: Info = { h: false };
e.emit("u", new S(), info);
console.log("after", info.h);
