// A conditional type asks about types and not about slots: an array of
// numbers is a `readonly unknown[]`, `object` is one type and not the shapes
// that hold one, and a `bigint` is no object. The JSON reading of a type,
// written the way a library writes it, comes to what `tsc` says.
type Kind<T> = T extends ReadonlyArray<unknown>
  ? "list"
  : T extends Map<unknown, unknown> | Set<unknown>
    ? "collection"
    : T extends object
      ? "object"
      : "other";

type Invalid = undefined | symbol | ((...args: unknown[]) => unknown);
type Primitive = string | boolean | number | null;
type Parsed<T> = T extends { toJSON(): infer J }
  ? J
  : T extends Primitive
    ? T
    : T extends Invalid
      ? never
      : T extends ReadonlyArray<unknown>
        ? Parsed<T[number]>[]
        : T extends object
          ? T[keyof T] extends bigint
            ? never
            : { [K in keyof T as T[K] extends Invalid ? never : K]: Parsed<T[K]> }
          : never;

const kinds: [Kind<number[]>, Kind<Map<string, number>>, Kind<object>, Kind<{ a: 1 }>, Kind<bigint>, Kind<string>] = [
  "list",
  "collection",
  "object",
  "object",
  "other",
  "other",
];
console.log(kinds.join(" "));

function parsed<T>(value: T): Parsed<T> {
  return JSON.parse(JSON.stringify(value)) as Parsed<T>;
}

const answer = parsed({ ok: true, list: [1, 2], when: new Date(0), skip: () => 1 });
console.log(answer.ok, answer.list.length, answer.when, Object.keys(answer).join(","));
