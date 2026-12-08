// `Array.prototype.slice.call` (and `[].slice.call`) on `arguments`, arrays,
// tuples, strings, and typed arrays, plus `Object.defineProperty(this, ...)`
// on an already-declared class field.

function collectAll(..._args: unknown[]): unknown[] {
  return Array.prototype.slice.call(arguments);
}

function collectFixed(a?: number, b?: number, c?: number): unknown[] {
  void a;
  void b;
  void c;
  return Array.prototype.slice.call(arguments);
}

function collectFrom1(..._args: unknown[]): unknown[] {
  return Array.prototype.slice.call(arguments, 1);
}

function collectRange(..._args: unknown[]): unknown[] {
  return Array.prototype.slice.call(arguments, 1, 3);
}

function collectOpenEnd(..._args: unknown[]): unknown[] {
  return Array.prototype.slice.call(arguments, 1, undefined);
}

console.log("all 0:", JSON.stringify(collectAll()));
console.log("all 1:", JSON.stringify(collectAll(42)));
console.log("all 3:", JSON.stringify(collectAll(1, "two", true)));
console.log("fixed 0:", JSON.stringify(collectFixed()));
console.log("fixed 1:", JSON.stringify(collectFixed(7)));
console.log("fixed 3:", JSON.stringify(collectFixed(7, 8, 9)));
console.log("from 1:", JSON.stringify(collectFrom1("a", "b", "c", "d")));
console.log("range 1..3:", JSON.stringify(collectRange(10, 20, 30, 40)));
console.log("open end:", JSON.stringify(collectOpenEnd(10, 20, 30)));

const nums = [10, 20, 30, 40];
console.log("array slice:", JSON.stringify(Array.prototype.slice.call(nums, 1, -1)));
console.log("empty literal slice:", JSON.stringify([].slice.call(nums, 1, -1)));
console.log("string slice:", JSON.stringify(Array.prototype.slice.call("abcd", 1, 3)));
console.log(
  "typed array slice:",
  JSON.stringify(Array.prototype.slice.call(new Uint8Array([1, 2, 3, 4]), 1, 3)),
);

const tup: [number, string, boolean] = [1, "two", true];
console.log("tuple slice:", JSON.stringify(Array.prototype.slice.call(tup, 1)));

class E {
  declare readonly message: string;
  constructor(x: number) {
    Object.defineProperty(this, "message", {
      value: `err:${x}`,
      enumerable: false,
      configurable: true,
    });
  }
}

const e = new E(42);
console.log("E.message:", e.message, "keys:", JSON.stringify(Object.keys(e)));

class BaseField {
  declare readonly label: string;
}

class SubField extends BaseField {
  constructor(n: number) {
    super();
    Object.defineProperty(this, "label", {
      value: `sub:${n}`,
      enumerable: false,
      configurable: true,
    });
  }
}

const sub = new SubField(9);
console.log("SubField.label:", sub.label, "keys:", JSON.stringify(Object.keys(sub)));

export {};
