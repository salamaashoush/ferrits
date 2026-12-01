// Wave 4B conformance: growable SharedArrayBuffer, String.{match,matchAll,search}
// with string patterns, Reflect.{apply,construct,defineProperty,getOwnPropertyDescriptor},
// and Object.getOwnPropertyDescriptor(s).

// 1. Growable SharedArrayBuffer
const fixedSab = new SharedArrayBuffer(4);
console.log("sab fixed:", fixedSab.byteLength, fixedSab.maxByteLength, fixedSab.growable);
try {
  fixedSab.grow(8);
  console.log("sab fixed grow: unexpected");
} catch (e) {
  console.log("sab fixed grow:", (e as Error).name);
}

const growSab = new SharedArrayBuffer(4, { maxByteLength: 16 });
const u8 = new Uint8Array(growSab);
u8[0] = 42;
u8[3] = 99;
console.log("sab init:", growSab.byteLength, growSab.maxByteLength, growSab.growable);
growSab.grow(8);
console.log("sab grown:", growSab.byteLength, growSab.maxByteLength, u8[0], u8[3], u8[7]);
growSab.grow(8); // same size is allowed
console.log("sab same:", growSab.byteLength);
try {
  growSab.grow(4);
} catch (e) {
  console.log("sab shrink:", (e as Error).name);
}
try {
  growSab.grow(20);
} catch (e) {
  console.log("sab overflow:", (e as Error).name);
}

// 2. String.prototype.{match, matchAll, search} with string patterns
const text = "foo123bar456foo789";
const m1 = text.match("foo\\d+");
console.log("str match:", m1?.[0], m1?.index);
const m2 = text.match("zzz");
console.log("str match miss:", m2);
const all = Array.from(text.matchAll("foo\\d+")).map((x) => `${x[0]}@${x.index}`);
console.log("str matchAll:", all);
console.log("str search:", text.search("bar\\d+"), text.search("nope"));

// 3. Reflect.apply & Reflect.construct
function add(a: number, b: number): number {
  return a + b;
}
console.log("reflect apply:", Reflect.apply(add, null, [10, 32]));

function sumAll(prefix: string, ...nums: number[]): string {
  let total = 0;
  for (const n of nums) total += n;
  return `${prefix}:${total}`;
}
console.log("reflect apply rest:", Reflect.apply(sumAll, undefined, ["sum", 1, 2, 3, 4]));

class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
  get sum(): number {
    return this.x + this.y;
  }
}
const pt = Reflect.construct(Point, [3, 4]);
console.log("reflect construct:", pt instanceof Point, pt.x, pt.y, pt.sum);

// 4. Object.getOwnPropertyDescriptor & Reflect.getOwnPropertyDescriptor
const obj = { a: 1, b: "hello" };
console.log("desc obj a:", Object.getOwnPropertyDescriptor(obj, "a"));
console.log("desc obj miss:", Object.getOwnPropertyDescriptor(obj, "z"));
console.log("reflect desc obj b:", Reflect.getOwnPropertyDescriptor(obj, "b"));

const rec: Record<string, number> = { k1: 7, k2: 8 };
console.log("desc rec:", Object.getOwnPropertyDescriptor(rec, "k1"), Object.getOwnPropertyDescriptor(rec, "none"));

const arr = [10, 20];
console.log("desc arr 0:", Object.getOwnPropertyDescriptor(arr, "0"));
console.log("desc arr len:", Object.getOwnPropertyDescriptor(arr, "length"));
console.log("desc arr oob:", Object.getOwnPropertyDescriptor(arr, "5"));

console.log("desc str 0:", Object.getOwnPropertyDescriptor("hi", "0"));
console.log("desc str len:", Object.getOwnPropertyDescriptor("hi", "length"));
console.log("desc str oob:", Object.getOwnPropertyDescriptor("hi", "9"));

console.log("desc class field:", Object.getOwnPropertyDescriptor(pt, "x"));
console.log("desc class getter:", Object.getOwnPropertyDescriptor(pt, "sum"));

console.log("desc fn name:", Object.getOwnPropertyDescriptor(add, "name"));
console.log("desc fn len:", Object.getOwnPropertyDescriptor(add, "length"));
console.log("desc prim:", Object.getOwnPropertyDescriptor(42, "a"));

// 5. Object.getOwnPropertyDescriptors
console.log("descs obj:", Object.getOwnPropertyDescriptors(obj));
console.log("descs arr:", Object.getOwnPropertyDescriptors(arr));
console.log("descs str:", Object.getOwnPropertyDescriptors("ab"));
console.log("descs class:", Object.getOwnPropertyDescriptors(pt));
