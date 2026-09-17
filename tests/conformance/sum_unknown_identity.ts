import { strictEqual } from "node:assert";

const date = new Date(1234);
function selectDate(on: boolean): Date | string { return on ? date : "other"; }
function selectInteger(on: boolean): bigint | string { return on ? 123456789012345678901234567890n : "other"; }
function equal(left: unknown, right: unknown): boolean { return Object.is(left, right); }

strictEqual(equal(selectDate(true), date), true);
strictEqual(equal(selectDate(false), date), false);
strictEqual(equal(selectInteger(true), 123456789012345678901234567890n), true);
strictEqual(equal(selectInteger(false), 123456789012345678901234567890n), false);
const keys = new Map<unknown, string>();
keys.set(date, "date");
keys.set(123456789012345678901234567890n, "integer");
strictEqual(keys.get(selectDate(true)), "date");
strictEqual(keys.get(selectInteger(true)), "integer");
function optionalDate(which: number): Date | string | null | undefined {
  if (which === 0) return date;
  if (which === 1) return "other";
  if (which === 2) return null;
  return undefined;
}
strictEqual(equal(optionalDate(0), date), true);
strictEqual(equal(optionalDate(1), "other"), true);
strictEqual(equal(optionalDate(2), null), true);
strictEqual(equal(optionalDate(3), undefined), true);
strictEqual(equal(optionalDate(2), undefined), false);
strictEqual(equal(optionalDate(3), null), false);
console.log("union conversions preserve value and identity");
