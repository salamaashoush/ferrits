// A builtin function written where a value goes: passed, stored, chosen,
// bound. The loader writes the arrow that calls it, so each is typed by the
// position it sits in and lowered where it is called. One that takes any
// number of arguments forwards whatever it is handed, which is why
// `forEach(console.log)` prints the index and the array beside each element
// as node does, and `map(parseInt)` reads the index as a radix as node does.

const raw = ["1", "2.5", "x", ""];
console.log(raw.map(Number), raw.map(String), raw.map(Boolean), raw.filter(Boolean));
console.log(["a b", "c&d"].map(encodeURIComponent), ["a%20b"].map(decodeURIComponent));
console.log([1.5, -2.5, 3.49].map(Math.round), [4, 9, 16].map(Math.sqrt), [-1, 2].map(Math.abs));
console.log(["1", "2"].map(parseFloat), [1, NaN].map(isNaN), [1, NaN, Infinity].map(Number.isFinite));
const toNum: (s: string) => number = Number;
console.log(toNum("42") + 1);
const conv = [Number, parseFloat];
console.log(conv.map((f) => f("7.5")));
[1, 2].forEach(console.log);
Promise.resolve("done").then(console.log);
const log = console.log;
log("bound", 1);
const err = console.error.bind(console);
err("to stderr");
const pick = Math.random() < 2 ? Math.floor : Math.ceil;
console.log(pick(2.5));
console.log([[1, 2], [3]].map(Array.isArray), ["a", 1].map(String));
console.log([1, 2, 3].map(BigInt), ["10", "11", "12"].map(parseInt));
