import { Widget, deadCompare, copyDefined, acceptModes, readUnionKey } from "./lib.mjs";

const w = new Widget({});
console.log("mode", w.mode, w.destroyed);
console.log("compute1", w.compute("abc"));
console.log("compute2", w.compute("abcdef"));
w.reset();
console.log("compute3", w.compute("abcdef"));

const s1 = w.getSize();
const s2 = w.getSize({ width: 1, height: 2 });
console.log("sizes", s1.width, s1.height, s2.width, s2.height);

console.log("dead", deadCompare(21));

const empty: {} = {};
const cleanedEmpty = copyDefined(empty);
console.log("emptyKeys", Object.keys(cleanedEmpty).length);

const unionObj: { a: number; b?: number } | { a: number; c?: string } =
    Math.random() < 2 ? { a: 7, b: undefined } : { a: 8, c: "hi" };
const cleanedUnion = copyDefined(unionObj);
console.log("unionA", cleanedUnion.a, Object.keys(cleanedUnion).join(","));

console.log("modes", acceptModes(["linear", "nearest"]));
console.log("readUnion", readUnionKey({ a: 42 }, "a"), readUnionKey({ b: "ok" }, "b"));
