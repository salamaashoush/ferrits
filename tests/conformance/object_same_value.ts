import { strictEqual } from "node:assert";

function same(left: unknown, right: unknown): boolean {
  return Object.is(left, right);
}
const object = { value: 7 };
strictEqual(same(object, object), true);
strictEqual(same(object, { value: 7 }), false);
strictEqual(same(NaN, NaN), true);
strictEqual(same(0, -0), false);
strictEqual(same(-0, -0), true);
strictEqual(same(42, "42"), false);
strictEqual(Object.is(42, "42"), false);
strictEqual(Object.is(null, undefined), false);
strictEqual(same(undefined, undefined), true);
strictEqual(same(null, null), true);
strictEqual(same("va" + "lue", "value"), true);
strictEqual(same(123n, 123n), true);
const symbol = Symbol("key");
strictEqual(same(symbol, symbol), true);
strictEqual(same(symbol, Symbol("key")), false);
let effects = "";
function left(): number { effects += "left"; return 0; }
function right(): number { effects += "right"; return -0; }
strictEqual(Object.is(left(), right()), false);
strictEqual(effects, "leftright");
console.log("Object.is SameValue semantics passed");

const flexibleIs = Object.is as (...args: unknown[]) => boolean;
strictEqual(flexibleIs(), true);
strictEqual(flexibleIs(undefined), true);
strictEqual(flexibleIs(1), false);
function extra(): number { effects += "extra"; return 2; }
strictEqual(flexibleIs(1, 1, extra()), true);
strictEqual(effects, "leftrightextra");
strictEqual(Object.is(Object.is, Object.is), true);
strictEqual(Object.is(flexibleIs, Object.is), true);
strictEqual(flexibleIs === Object.is, true);

function increment(value: number): number { return value + 1; }
const adapted = increment as (value: number, extra?: number) => number;
strictEqual(same(increment, adapted), true);
strictEqual(same(adapted, increment), true);
strictEqual(flexibleIs(flexibleIs, Object.is), true);
const functionKeys = new Map<unknown, string>();
functionKeys.set(increment, "original");
strictEqual(functionKeys.get(adapted), "original");
functionKeys.set(adapted, "updated");
strictEqual(functionKeys.size, 1);
strictEqual(functionKeys.get(increment), "updated");
const functionSet = new Set<unknown>([increment, adapted]);
strictEqual(functionSet.size, 1);
function selected(value: boolean): typeof increment | string {
  return value ? increment : "other";
}
strictEqual(same(selected(true), adapted), true);
strictEqual(same(selected(false), adapted), false);
console.log("function SameValue identity passed");
