import { Widget, spreadAny, clearFlags, pickMode } from "./lib.mjs";

const w = new Widget(5);
console.log("mixin:" + w.compute(2) + ":" + w.x);
const merged = spreadAny({ a: 1, b: 2 }, { b: 9, c: 3 });
console.log("spread:" + merged.a + "," + merged.b + "," + merged.c);
console.log("bit:" + clearFlags(true) + "|" + clearFlags(false) + "|" + clearFlags(3));
console.log("mode:" + pickMode(1) + "," + pickMode(2) + "," + pickMode(0));
