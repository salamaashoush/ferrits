function isValue<T>(value: T | undefined): value is T {
  return value !== undefined;
}

function read(value: number | undefined): number {
  if (isValue<number>(value)) return value + 1;
  const missing: undefined = value;
  console.log(missing);
  return 0;
}

function inferred(value: string | undefined): string {
  if (isValue(value)) return value.toUpperCase();
  return "missing";
}

function assertValue<T>(value: T | undefined): asserts value is T {
  if (value === undefined) throw new Error("missing");
}

function asserted(value: number | undefined): number {
  assertValue<number>(value);
  return value + 2;
}

console.log(read(2), read(undefined), inferred("sashoush"), inferred(undefined));
console.log(asserted(3));
class Guards {
  isValue<T>(value: T | undefined): value is T { return value !== undefined; }
}
const guards = new Guards();
function method(value: string | undefined): string {
  if (guards.isValue<string>(value)) return value.toUpperCase();
  return "missing";
}
console.log(method("value"), method(undefined));
function isNullable(value: string | number | null): value is string | null {
  return typeof value !== "number";
}
function nullable(value: string | number | null): string {
  if (isNullable(value)) return value === null ? "null" : value.toUpperCase();
  return value.toFixed(1);
}
console.log(nullable(null), nullable("value"), nullable(2));
try { asserted(undefined); } catch (error) {
  console.log(error instanceof Error ? error.message : "unexpected");
}
