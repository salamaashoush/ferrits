type Pair = { a: number; b: number } | { a: string; b: string };
function add(x: Pair): number | string {
  return typeof x.a === "number" ? x.a + (x.b as number) : x.a + x.b;
}
console.log(add({ a: 1, b: 2 }), add({ a: "x", b: "y" }));

function truthy(x: { a: number } | { a: string }): string {
  return typeof x.a === "number" ? "n" + (x.a + 1) : "s" + x.a.toUpperCase();
}
console.log(truthy({ a: 41 }), truthy({ a: "up" }));

function falsy(x: { a: number } | { a: string }): string {
  if (typeof x.a !== "string") return x.a.toFixed(2);
  return x.a.padStart(4, ".");
}
console.log(falsy({ a: 1.5 }), falsy({ a: "ab" }));

type Three = { v: number } | { v: string } | { v: boolean };
function two(x: Three): string {
  if (typeof x.v === "boolean") return x.v ? "yes" : "no";
  const kept: number | string = x.v;
  return typeof kept === "number" ? "num " + kept : "str " + kept;
}
console.log(two({ v: 7 }), two({ v: "seven" }), two({ v: true }), two({ v: false }));

const mixed: Three[] = [{ v: 1 }, { v: "a" }, { v: true }, { v: 2 }];
let total = 0;
let text = "";
for (const item of mixed) {
  if (typeof item.v === "number") total += item.v;
  else if (typeof item.v === "string") text += item.v;
}
console.log(total, text);
