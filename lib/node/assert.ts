// `node:assert` overlay over `ferrits:internal/assert`.
// Adds `AssertionError` and `Assert` classes while keeping all direct
// `assert.*` calls on the compiler's typed lowering.

export interface AssertionErrorOptions {
  message?: string;
  actual?: unknown;
  expected?: unknown;
  operator?: string;
}

export class AssertionError extends Error {
  readonly code = "ERR_ASSERTION";
  readonly actual: unknown;
  readonly expected: unknown;
  readonly operator: string;
  readonly generatedMessage: boolean;

  constructor(options?: AssertionErrorOptions) {
    const opts = options ?? {};
    const operator = opts.operator ?? "strictEqual";
    const generated = opts.message === undefined;
    const msg =
      opts.message !== undefined
        ? String(opts.message)
        : `Expected values to be ${operator}:\n${String(opts.actual)} !== ${String(opts.expected)}`;
    super(msg);
    this.name = "AssertionError";
    this.actual = opts.actual;
    this.expected = opts.expected;
    this.operator = operator;
    this.generatedMessage = generated;
  }

  override toString(): string {
    return `${this.name} [${this.code}]: ${this.message}`;
  }
}

export interface AssertOptions {
  diff?: "simple" | "full";
  strict?: boolean;
  skipPrototype?: boolean;
}

function isDeepEq(a: unknown, b: unknown, strict: boolean): boolean {
  if (strict ? Object.is(a, b) : a == b) return true;
  if (a === null || b === null || typeof a !== "object" || typeof b !== "object") return false;
  if (Array.isArray(a) || Array.isArray(b)) {
    if (!Array.isArray(a) || !Array.isArray(b) || a.length !== b.length) return false;
    for (let i = 0; i < a.length; i++) {
      if (!isDeepEq(a[i], b[i], strict)) return false;
    }
    return true;
  }
  const ra = a as Record<string, unknown>;
  const rb = b as Record<string, unknown>;
  const ka = Object.keys(ra);
  const kb = Object.keys(rb);
  if (ka.length !== kb.length) return false;
  for (let i = 0; i < ka.length; i++) {
    const k = ka[i]!;
    if (!Object.hasOwn(rb, k)) return false;
    if (!isDeepEq(ra[k], rb[k], strict)) return false;
  }
  return true;
}

function isPartialDeepEq(actual: unknown, expected: unknown): boolean {
  if (Object.is(actual, expected)) return true;
  if (actual === null || expected === null || typeof actual !== "object" || typeof expected !== "object") {
    return false;
  }
  if (Array.isArray(expected)) {
    if (!Array.isArray(actual) || actual.length < expected.length) return false;
    for (let i = 0; i < expected.length; i++) {
      if (!isPartialDeepEq(actual[i], expected[i])) return false;
    }
    return true;
  }
  const ra = actual as Record<string, unknown>;
  const re = expected as Record<string, unknown>;
  const keys = Object.keys(re);
  for (let i = 0; i < keys.length; i++) {
    const k = keys[i]!;
    if (!Object.hasOwn(ra, k)) return false;
    if (!isPartialDeepEq(ra[k], re[k])) return false;
  }
  return true;
}

export class Assert {
  readonly strictMode: boolean;

  constructor(options?: AssertOptions) {
    this.strictMode = options?.strict ?? true;
  }

  ok(value: unknown, message?: string): void {
    if (!value) {
      throw new AssertionError({
        message: message ?? "The expression evaluated to a falsy value",
        actual: value,
        expected: true,
        operator: "==",
      });
    }
  }

  fail(message?: string): never {
    throw new AssertionError({
      message: message ?? "Failed",
      actual: undefined,
      expected: undefined,
      operator: "fail",
    });
  }

  ifError(value: unknown): void {
    if (value !== null && value !== undefined) {
      if (value instanceof Error) throw value;
      throw new AssertionError({
        message: `ifError got unwanted exception: ${String(value)}`,
        actual: value,
        expected: null,
        operator: "ifError",
      });
    }
  }

  strictEqual(actual: unknown, expected: unknown, message?: string): void {
    if (!Object.is(actual, expected)) {
      throw new AssertionError({ message, actual, expected, operator: "strictEqual" });
    }
  }

  notStrictEqual(actual: unknown, expected: unknown, message?: string): void {
    if (Object.is(actual, expected)) {
      throw new AssertionError({ message, actual, expected, operator: "notStrictEqual" });
    }
  }

  equal(actual: unknown, expected: unknown, message?: string): void {
    if (this.strictMode) {
      this.strictEqual(actual, expected, message);
      return;
    }
    if (actual != expected) {
      throw new AssertionError({ message, actual, expected, operator: "==" });
    }
  }

  notEqual(actual: unknown, expected: unknown, message?: string): void {
    if (this.strictMode) {
      this.notStrictEqual(actual, expected, message);
      return;
    }
    if (actual == expected) {
      throw new AssertionError({ message, actual, expected, operator: "!=" });
    }
  }

  deepStrictEqual(actual: unknown, expected: unknown, message?: string): void {
    if (!isDeepEq(actual, expected, true)) {
      throw new AssertionError({ message, actual, expected, operator: "deepStrictEqual" });
    }
  }

  notDeepStrictEqual(actual: unknown, expected: unknown, message?: string): void {
    if (isDeepEq(actual, expected, true)) {
      throw new AssertionError({ message, actual, expected, operator: "notDeepStrictEqual" });
    }
  }

  deepEqual(actual: unknown, expected: unknown, message?: string): void {
    if (this.strictMode) {
      this.deepStrictEqual(actual, expected, message);
      return;
    }
    if (!isDeepEq(actual, expected, false)) {
      throw new AssertionError({ message, actual, expected, operator: "deepEqual" });
    }
  }

  notDeepEqual(actual: unknown, expected: unknown, message?: string): void {
    if (this.strictMode) {
      this.notDeepStrictEqual(actual, expected, message);
      return;
    }
    if (isDeepEq(actual, expected, false)) {
      throw new AssertionError({ message, actual, expected, operator: "notDeepEqual" });
    }
  }

  partialDeepStrictEqual(actual: unknown, expected: unknown, message?: string): void {
    if (!isPartialDeepEq(actual, expected)) {
      throw new AssertionError({ message, actual, expected, operator: "partialDeepStrictEqual" });
    }
  }

  match(str: string, regexp: RegExp, message?: string): void {
    if (!regexp.test(str)) {
      throw new AssertionError({ message, actual: str, expected: regexp, operator: "match" });
    }
  }

  doesNotMatch(str: string, regexp: RegExp, message?: string): void {
    if (regexp.test(str)) {
      throw new AssertionError({ message, actual: str, expected: regexp, operator: "doesNotMatch" });
    }
  }

  throws(fn: () => void, message?: string): void {
    let threw = false;
    try {
      fn();
    } catch {
      threw = true;
    }
    if (!threw) {
      throw new AssertionError({
        message: message ?? "Missing expected exception.",
        actual: undefined,
        expected: undefined,
        operator: "throws",
      });
    }
  }

  doesNotThrow(fn: () => void, message?: string): void {
    try {
      fn();
    } catch (err) {
      throw new AssertionError({
        message: message ?? `Got unwanted exception: ${String(err)}`,
        actual: err,
        expected: undefined,
        operator: "doesNotThrow",
      });
    }
  }

  async rejects<R = void>(fn: (() => Promise<R>) | Promise<R>, message?: string): Promise<void> {
    let rejected = false;
    try {
      const p = typeof fn === "function" ? fn() : fn;
      await p;
    } catch {
      rejected = true;
    }
    if (!rejected) {
      throw new AssertionError({
        message: message ?? "Missing expected rejection.",
        actual: undefined,
        expected: undefined,
        operator: "rejects",
      });
    }
  }

  async doesNotReject<R = void>(fn: (() => Promise<R>) | Promise<R>, message?: string): Promise<void> {
    try {
      const p = typeof fn === "function" ? fn() : fn;
      await p;
    } catch (err) {
      throw new AssertionError({
        message: message ?? `Got unwanted rejection: ${String(err)}`,
        actual: err,
        expected: undefined,
        operator: "doesNotReject",
      });
    }
  }
}
