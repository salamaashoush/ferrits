// 1. Covariant interface property narrowing (Zod v4 pattern)
interface BaseInternals {
  kind: string;
  meta?: { tag: string };
}

interface SubInternals extends BaseInternals {
  kind: "sub";
  meta: { tag: string; extra: number };
  pattern: string;
}

interface BaseCheck {
  _zod: BaseInternals;
}

interface SubCheck extends BaseCheck {
  _zod: SubInternals;
}

function readBase(c: BaseCheck): string {
  return c._zod.kind + ":" + (c._zod.meta?.tag ?? "none");
}

const sub: SubCheck = {
  _zod: { kind: "sub", meta: { tag: "t1", extra: 7 }, pattern: "^a$" },
};
console.log("covariant:", readBase(sub), sub._zod.meta.extra, sub._zod.pattern);

// 2. globalThis.Boolean direct call & first-class value
const toBool = globalThis.Boolean;
console.log(
  "globalThis.Boolean:",
  globalThis.Boolean(1),
  globalThis.Boolean(0),
  globalThis.Boolean(""),
  globalThis.Boolean("ok"),
  toBool(42),
  toBool(""),
  toBool(null),
  toBool(),
);
const mixed: unknown[] = [0, 1, "", "a", false, true, null, undefined];
console.log("filtered:", JSON.stringify(mixed.filter(toBool)));

// 3. yield* on narrowed never branch
function* genWithNever(x: number[] | null): Generator<number> {
  if (x !== null) {
    yield* x;
    return;
  }
  if (x !== null) {
    yield* x;
  }
}
console.log("yield* never:", JSON.stringify(Array.from(genWithNever([1, 2, 3]))));
console.log("yield* null:", JSON.stringify(Array.from(genWithNever(null))));
