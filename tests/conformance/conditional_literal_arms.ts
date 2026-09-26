// A conditional whose arms are two object literals writing different
// properties is one layout holding every property either writes, the ones
// only one arm writes being absent from the other: `c ? { b } : {}` spreads
// `b` where it was written and nothing where it was not.

interface C { a: string; z?: number; b?: number; m?: string }
function make(b: number | undefined, z: number | undefined): C {
  return { a: "x", ...(b !== undefined ? { b } : {}), ...(z !== undefined ? { z } : {}), m: "q" };
}
console.log(Object.keys(make(1, 2)).join(","), Object.keys(make(undefined, 2)).join(","), JSON.stringify(make(1, undefined)));

function pick(n: number): string {
  const x = n > 1 ? { a: 1, b: "two" } : { b: "three", c: true };
  const y = n > 1 ? { a: n } : {};
  const z = n > 2 ? { p: 1, q: 2 } : { q: 3, p: 4 };
  return [JSON.stringify(x), Object.keys(x).join(","), String(x.a), String(x.c), JSON.stringify(y), String(y.a), JSON.stringify(z)].join(" ");
}
console.log(pick(1));
console.log(pick(2));
console.log(pick(3));
const opts = { ...(process.argv.length > 99 ? { debug: true } : {}), name: "n" };
console.log(opts, Object.keys(opts));
