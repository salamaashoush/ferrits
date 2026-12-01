// Wave 6B conformance: numeric-key object literal indexing, dynamic indexing
// into `any`, relational comparisons with `any`, and `reduce` / `reduceRight`
// accumulator contextual typing from explicit type args and callback annotations.

// 1. Numeric-key indexing into object literals
function statusText(code: number): string {
  return (
    {
      400: "Bad Request",
      401: "Unauthorized",
      404: "Not Found",
      500: "Internal Server Error",
    }[code] ?? "Unknown"
  );
}
console.log("status:", statusText(400), statusText(404), statusText(999), statusText(-1), statusText(404.5));

// 2. Dynamic indexing into `any` across objects, records, arrays, strings, tuples, classes, primitives, nullish
function readDyn(target: any, key: string | number): any {
  return target[key];
}

const parsed: any = JSON.parse('{"x":42,"arr":[10,20,30]}');
console.log("json rec:", readDyn(parsed, "x"), readDyn(parsed, "missing"));
const dynArr: any = readDyn(parsed, "arr");
console.log("json arr:", readDyn(dynArr, 0), readDyn(dynArr, "2"), readDyn(dynArr, "length"), readDyn(dynArr, 9));

const shapeObj: any = { alpha: 11, beta: "two" };
console.log("shape:", readDyn(shapeObj, "alpha"), readDyn(shapeObj, "beta"), readDyn(shapeObj, "nope"));

const strVal: any = "hello";
console.log("str:", readDyn(strVal, 1), readDyn(strVal, "4"), readDyn(strVal, "length"), readDyn(strVal, 99));

const tup: [string, number, boolean] = ["first", 7, true];
const tupAny: any = tup;
console.log("tuple:", readDyn(tupAny, 0), readDyn(tupAny, 1), readDyn(tupAny, "2"), readDyn(tupAny, "length"), readDyn(tupAny, 5));

class Box {
  label: string;
  constructor(label: string) {
    this.label = label;
  }
  get upper(): string {
    return this.label.toUpperCase();
  }
}
const boxAny: any = new Box("ok");
console.log("class:", readDyn(boxAny, "label"), readDyn(boxAny, "upper"), readDyn(boxAny, "absent"));

const numAny: any = 42;
const boolAny: any = true;
console.log("prim:", readDyn(numAny, "nope"), readDyn(boolAny, "nope"));

for (const bad of [null as any, undefined as any]) {
  try {
    readDyn(bad, "prop");
    console.log("bad: no throw");
  } catch (e) {
    console.log("bad:", e instanceof TypeError, (e as Error).message);
  }
}

// 3. Relational comparisons with `any`
function cmpAll(a: any, b: any): string {
  return `${a < b},${a <= b},${a > b},${a >= b}`;
}
console.log("num-num:", cmpAll(3, 5), cmpAll(5, 5), cmpAll(7, 5));
console.log("str-str:", cmpAll("10", "2"), cmpAll("abc", "abc"), cmpAll("z", "a"));
console.log("str-num:", cmpAll("10", 2), cmpAll("2", 10), cmpAll("abc", 10));
console.log("nan-undef:", cmpAll(NaN, 1), cmpAll(1, NaN), cmpAll(undefined, 0), cmpAll(0, undefined));
console.log("null-bool:", cmpAll(null, 1), cmpAll(null, 0), cmpAll(false, true), cmpAll(true, 1));
console.log("bigint:", cmpAll(10n, 20n), cmpAll(10n, 10), cmpAll(10n, 10.5), cmpAll(10.5, 10n));

// Typed + any mixed
const dynFive: any = 5;
console.log("mixed:", dynFive < 10, 10 > dynFive, dynFive <= 5, 5 >= dynFive);

// 4. `reduce` and `reduceRight` contextual typing
type CookieMap = Record<string, string>;
const pairs: [string, string][] = [
  ["a", "1"],
  ["b", "2"],
  ["empty", ""],
];
const cookies = pairs.reduce((acc: CookieMap, [k, v]: [string, string]) => {
  if (v) acc[k] = v;
  return acc;
}, {});
console.log("cookies:", JSON.stringify(cookies));

const nums = [3, 9, 2, 7];
const maxOrNull = nums.reduce<number | null>((acc, n) => (acc === null || n > acc ? n : acc), null);
const emptyMax = ([] as number[]).reduce<number | null>((acc, n) => (acc === null || n > acc ? n : acc), null);
console.log("max:", maxOrNull, emptyMax);

const rev = nums.reduceRight((acc: string[], n) => {
  acc.push(`n${n}`);
  return acc;
}, []);
console.log("rev:", rev.join(","));

const taMap = new Uint8Array([1, 2, 3]).reduce((acc: Record<string, number>, n) => {
  acc[`k${n}`] = n * 10;
  return acc;
}, {});
console.log("ta:", JSON.stringify(taMap));
