const present: {
  <T>(value: T | undefined): value is T;
  <T>(value: T | null, strict: boolean): value is T;
} = <T>(value: T | null | undefined): value is T => value !== null && value !== undefined;

function read(value: number | undefined): number {
  if (present(value)) return value + 1;
  return 0;
}
function text(value: string | null): string {
  if (present(value, true)) return value.toUpperCase();
  return "missing";
}
console.log(read(2), read(undefined), text("sashoush"), text(null));

function makeGuard(): (value: unknown) => value is string {
  return (value: unknown): value is string => typeof value === "string";
}
const guard = makeGuard();
function returned(value: unknown): string {
  if (guard(value)) return value.toUpperCase();
  return "other";
}
console.log(returned("value"), returned(3));

const assertText: (value: unknown) => asserts value is string = (value: unknown): asserts value is string => {
  if (typeof value !== "string") throw new Error("not text");
};
function asserted(value: unknown): string {
  assertText(value);
  return value.toUpperCase();
}
console.log(asserted("value"));
try { asserted(4); } catch (error) {
  console.log(error instanceof Error ? error.message : "unexpected");
}

function classify(value: unknown, kind: "string"): value is string;
function classify(value: unknown, kind: "number"): value is number;
function classify(value: unknown, kind: string): boolean { return typeof value === kind; }
function classified(value: unknown): string {
  if (classify(value, "string")) return value.toUpperCase();
  if (classify(value, "number")) return value.toFixed(1);
  return "other";
}
console.log(classified("value"), classified(2), classified(null));

class Checker {
  accepts(value: unknown, kind: "string"): value is string;
  accepts(value: unknown, kind: "number"): value is number;
  accepts(value: unknown, kind: string): boolean { return typeof value === kind; }
}
const checker = new Checker();
function checked(value: unknown): string {
  if (checker.accepts(value, "string")) return value.toUpperCase();
  if (checker.accepts(value, "number")) return value.toFixed(1);
  return "other";
}
console.log(checked("value"), checked(2), checked(null));
