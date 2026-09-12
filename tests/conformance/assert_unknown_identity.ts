import { strictEqual, notStrictEqual } from "node:assert";

function check(value: unknown, expected: unknown): void {
  strictEqual(value, expected);
}
function different(value: unknown, expected: unknown): void {
  notStrictEqual(value, expected);
}
const object = { value: 7 };
const held: unknown = object;
strictEqual(held, object);
check(object, object);
different(object, { value: 7 });
check(NaN, NaN);
check(-0, -0);
check(0, 0);
different(-0, 0);
check("value", "va" + "lue");
check(42, 42);
different(42, "42");
check(undefined, undefined);
check(null, null);
different(null, undefined);
const symbol = Symbol("key");
check(symbol, symbol);
different(symbol, Symbol("key"));
check(123n, 123n);
console.log("unknown SameValue comparisons passed");
