class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
}

function inspectAny(v: any): void {
  console.log("keys:", JSON.stringify(Object.keys(v)));
  console.log("values:", JSON.stringify(Object.values(v)));
  console.log("entries:", JSON.stringify(Object.entries(v)));
  console.log("hasOwn a:", Object.hasOwn(v, "a"), "hasOwn 0:", Object.hasOwn(v, "0"), "hasOwn x:", Object.hasOwn(v, "x"));
}

inspectAny({ a: 1, b: "two" });
inspectAny([10, 20]);
inspectAny("hi");
inspectAny(new Point(3, 4));
inspectAny(42);
inspectAny(new Map([["k", 1]]));

try {
  Object.keys(null as any);
  console.log("FAIL null keys");
} catch (e) {
  console.log("null keys threw:", e instanceof TypeError, (e as Error).name);
}

try {
  Object.values(undefined as any);
  console.log("FAIL undef values");
} catch (e) {
  console.log("undef values threw:", e instanceof TypeError, (e as Error).name);
}

try {
  Object.hasOwn(null as any, "a");
  console.log("FAIL null hasOwn");
} catch (e) {
  console.log("null hasOwn threw:", e instanceof TypeError, (e as Error).name);
}

// Concrete typed forms
const pt = new Point(5, 6);
console.log("class values:", JSON.stringify(Object.values(pt)));
console.log("class entries:", JSON.stringify(Object.entries(pt)));
console.log("class hasOwn:", Object.hasOwn(pt, "x"), Object.hasOwn(pt, "z"));

const arr = [7, 8, 9];
console.log("arr keys:", JSON.stringify(Object.keys(arr)));
console.log("arr values:", JSON.stringify(Object.values(arr)));
console.log("arr entries:", JSON.stringify(Object.entries(arr)));
console.log("arr hasOwn:", Object.hasOwn(arr, "1"), Object.hasOwn(arr, "length"), Object.hasOwn(arr, "9"));

console.log("str keys:", JSON.stringify(Object.keys("ab")));
console.log("str values:", JSON.stringify(Object.values("ab")));
console.log("str entries:", JSON.stringify(Object.entries("ab")));

// Array.from on any / unknown / tuple / map
function fromAny(v: any): void {
  console.log("fromAny:", JSON.stringify(Array.from(v)));
}

fromAny([1, 2, 3]);
fromAny("xyz");
fromAny(new Set([4, 5]));
fromAny(new Map([["k", 9]]));
fromAny(123);
fromAny({ a: 1 });

try {
  Array.from(null as any);
  console.log("FAIL null Array.from");
} catch (e) {
  console.log("null Array.from threw:", e instanceof TypeError, (e as Error).name);
}

const u: unknown = [10, 20, 30];
const mapped = Array.from(u as any, (v: any, i: number) => `${i}:${v}`);
console.log("mapped any:", JSON.stringify(mapped));

const tup: [number, string, boolean] = [1, "a", true];
console.log("from tuple:", JSON.stringify(Array.from(tup)));
console.log("from tuple map:", JSON.stringify(Array.from(tup, (v, i) => `${i}=${v}`)));
