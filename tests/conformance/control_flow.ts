// control flow, closures over loops, exceptions, classes
class Counter { n: number = 0; bump(by: number): number { this.n = this.n + by; return this.n; } }
const c = new Counter();
console.log(c.bump(2), c.bump(3), c.n);

const fns: (() => number)[] = [];
for (let i = 0; i < 3; i++) { fns.push(() => i); }
console.log(fns.map((f) => f()).join(","));

let s = "";
outer: for (let i = 0; i < 3; i++) { for (let j = 0; j < 3; j++) { if (j === 1) continue; s = s + i + j; } }
console.log(s);

function f(n: number): string {
  switch (n) { case 1: return "one"; case 2: return "two"; default: return "many"; }
}
console.log(f(1), f(2), f(9));

const obj = { a: 1, b: "x" };
console.log(Object.keys(obj).length);

// A string subject that was built rather than written: a switch compares by
// content, as `===` does, and not by which allocation holds the characters.
function kind(text: string): string {
  switch (text.slice(0, text.indexOf("("))) {
    case "rgb": case "rgba": return "rgb";
    case "hsl": return "hsl";
    default: return "other";
  }
}
console.log(kind("rgb(1, 2, 3)"), kind("rgba(1, 2, 3, 4)"), kind("hsl(1 2 3)"), kind("x()"));
