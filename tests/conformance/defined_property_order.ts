// An object enumerates its properties in the order they were defined, which
// is not always an order a literal spelled: a property written after the
// literal goes to the end, one put back after a `delete` goes to the end, a
// spread's source may or may not have the property a later entry writes, and
// an object read out of a JSON document has the document's order.

interface C { a: string; z?: number; b?: number; m?: string }
const c: C = { a: "x" };
c.b = 1;
c.z = 2;
console.log(Object.keys(c).join(","), JSON.stringify(c));
console.log(Object.values(c).join(","), JSON.stringify(Object.entries(c)));
const seen: string[] = [];
for (const k in c) seen.push(k);
console.log(seen.join(","));
console.log(c);
delete c.b;
console.log(Object.keys(c).join(","));
c.b = 5;
console.log(Object.keys(c).join(","), JSON.stringify(c));
const d: C = { ...c, m: "q" };
console.log(Object.keys(d).join(","));
const e: C = { m: "w", ...c };
console.log(Object.keys(e).join(","));
const { z, ...rest } = c;
console.log(z, Object.keys(rest).join(","));
Reflect.deleteProperty(c, "z");
c.z = 9;
console.log(Object.keys(c).join(","));
type Loose = { a: string; z?: number; b?: number };
const loose: Loose = { a: "x" };
loose.b = 1;
loose.z = 2;
const record: Record<string, unknown> = loose;
console.log(Object.keys(record).join(","));

function make(b: number | undefined, z: number | undefined): C {
  let made: C = { a: "x" };
  if (b !== undefined) made = { ...made, b };
  if (z !== undefined) made = { ...made, z };
  made = { ...made, m: "q" };
  return made;
}
console.log(Object.keys(make(1, 2)).join(","), Object.keys(make(undefined, 2)).join(","), JSON.stringify(make(1, undefined)));
console.log(make(1, 2));

interface D { p: number; q?: number; r?: number }
const t: D = { p: 1 };
const src: { r?: number; q?: number } = { r: 2 };
src.q = 3;
Object.assign(t, src);
console.log(Object.keys(t).join(","), JSON.stringify(t));

interface N { k: string; inner: { y: number; x: number }; list: { v?: number; u: number }[] }
const text = process.argv.length > 99 ? "" : '{"list":[{"u":1,"v":2},{"v":3,"u":4}],"k":"a","inner":{"y":1,"x":2},"k":"b"}';
const n = JSON.parse(text) as N;
console.log(JSON.stringify(n));
console.log(Object.keys(n).join(","), Object.keys(n.inner).join(","), n.list.map((i) => Object.keys(i).join("")).join("|"));
const u: unknown = JSON.parse(text);
console.log(JSON.stringify(u as N));
interface P { a: number; b: number; c?: number }
const constant = JSON.parse('{"c":3,"b":1,"a":2}') as P;
console.log(Object.keys(constant).join(","), JSON.stringify(constant));
