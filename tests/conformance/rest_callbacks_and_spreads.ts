// A rest parameter with no annotation takes what the position has left, as a
// tuple; spreads into `console.log` and `Math.max`, of a tuple and of an
// array; and builtin functions held in properties, fields and returned.

const rest = (...args: unknown[]): void => console.log(args.length, ...args);
rest("a", 1, [2], { k: true });
rest();
[7, 8].forEach((...all) => console.log(all.length, all[0], all[1]));
Promise.resolve("v").then((...got) => console.log(got.length, got[0]));
const pairs: [string, number][] = [["a", 1], ["b", 2]];
pairs.forEach((...each) => console.log(...each));
const words = ["x", "y"];
console.log("spread", ...words, 3, ...[true, null]);
console.error(...words);
const table = { log: console.log, up: encodeURIComponent };
table.log("through a property", table.up("a b"));
function pickLogger(loud: boolean): (...parts: unknown[]) => void {
  return loud ? console.log : console.debug;
}
pickLogger(true)("chosen", 1);
const parsers: ((s: string) => number)[] = [Number, parseFloat, parseInt];
console.log(parsers.map((p) => p("12.5px".slice(0, 4))));
const p = parseInt;
console.log(p("ff", 16), p("12"), p("101", 2));
class Holder {
  show = console.log;
  conv = String;
}
const h = new Holder();
h.show("field", h.conv(42) + "!");
console.log([0, 1, 2].map(Boolean), ["", "a"].some(Boolean), [1, 2].every(Number.isInteger));
console.log(typeof Number, typeof console.log, [1].map(Math.trunc));
const pair: [number, string] = [1, "a"];
console.log(...pair, Math.max(...[4, 9] as const));
const trio: [number, number, number] = [3, 8, 5];
console.log(Math.max(...trio), Math.min(...trio, 1), Math.max(2, ...trio, ...[10, 1]));
