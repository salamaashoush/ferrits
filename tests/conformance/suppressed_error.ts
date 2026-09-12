import { strictEqual } from "node:assert";

const first = { value: "first" };
const second = { value: "second" };
const error = new SuppressedError(first, second, "message");
strictEqual(error instanceof SuppressedError, true);
strictEqual(error instanceof Error, true);
strictEqual(Error.isError(error), true);
strictEqual(error.error, first);
strictEqual(error.suppressed, second);
strictEqual(error.name, "SuppressedError");
strictEqual(error.message, "message");
strictEqual(error.toString(), "SuppressedError: message");
strictEqual(Object.keys(error).length, 0);
strictEqual(JSON.stringify(error), "{}");

const OptionalSuppressedError = SuppressedError as new (error?: unknown, suppressed?: unknown, message?: string) => SuppressedError;
const empty = new OptionalSuppressedError();
strictEqual(empty.error, undefined);
strictEqual(empty.suppressed, undefined);
strictEqual(empty.message, "");
strictEqual(new SuppressedError(null, undefined, 42 as any).message, "42");
strictEqual(SuppressedError(1, 2, "called").message, "called");
const callError: (error: unknown, suppressed: unknown, message?: string) => SuppressedError = SuppressedError;
strictEqual(callError(first, second, "through a value").error, first);

let rejected = false;
try {
  new SuppressedError(1, 2, Symbol("message") as any);
} catch (caught) {
  rejected = caught instanceof TypeError;
}
strictEqual(rejected, true);

class Derived extends SuppressedError {}
const derived = new Derived(first, second, "derived");
strictEqual(derived instanceof Derived, true);
strictEqual(derived instanceof SuppressedError, true);
strictEqual(derived.error, first);
strictEqual(derived.suppressed, second);

class Resource {
  [Symbol.dispose](): void { throw first; }
}
let observed = false;
try {
  using resource = new Resource();
  throw undefined;
} catch (caught) {
  observed = true;
  strictEqual(caught instanceof SuppressedError, true);
  const combined = caught as SuppressedError;
  strictEqual(combined.error, first);
  strictEqual(combined.suppressed, undefined);
}
strictEqual(observed, true);
console.log("suppressed error identity and values passed");
