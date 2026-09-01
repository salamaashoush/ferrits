// A conditional type distributes over a union, which is the rule that makes
// `Exclude` work and the one a library's own inference rests on.
//
// `V<"a" | "b">` is `V<"a"> | V<"b">` rather than whichever branch the whole
// union happened to match. Without that a union matches no literal, falls to
// the last `else`, and answers one member's type for a value that can be any
// of them: `string` for something that is a `string | number | boolean |
// string[]`, which is a wrong type rather than an imprecise one.
//
// Two things do not distribute and both are here. An indexed access is not a
// naked type parameter, so `A["kind"] extends ...` tests the union whole; and
// `[T] extends [U]` is the idiom for asking that on purpose.
//
// The types are erased at run time, so what a program can print is what the
// values are. What this file is really holding is that all three engines
// accept it and answer the same, and that `tsc --strict` agrees the types are
// what the comments say.

type Kind = "text" | "count" | "list" | "flag";

// The distributive one: each member decides on its own, and the answers union.
type ValueOf<K> = K extends "list"
  ? string[]
  : K extends "count"
    ? number
    : K extends "flag"
      ? boolean
      : string;

// One member at a time keeps the precision the union would lose.
const text: ValueOf<"text"> = "a word";
const count: ValueOf<"count"> = 3;
const list: ValueOf<"list"> = ["x", "y"];
const flag: ValueOf<"flag"> = true;
console.log(text, count, JSON.stringify(list), flag);

// The whole union is every answer, which is what a value of unknown kind is.
const anyValue: ValueOf<Kind> = ["p", "q"];
const anotherValue: ValueOf<Kind> = 7;
console.log(JSON.stringify(anyValue), anotherValue);

function describe(v: ValueOf<Kind>): string {
  if (Array.isArray(v)) {
    return "list:" + v.join(",");
  }
  if (typeof v === "number") {
    return "count:" + v;
  }
  if (typeof v === "boolean") {
    return "flag:" + v;
  }
  return "text:" + v;
}

console.log(describe("a word"));
console.log(describe(3));
console.log(describe(["x", "y"]));
console.log(describe(true));

// `never` in a branch drops that member, which is the whole of `Exclude`.
type NotList<K> = K extends "list" ? never : K;
const kinds: NotList<Kind>[] = ["text", "count", "flag"];
console.log(kinds.join("|"));

// Wrapped in a tuple, the union is tested whole and matches nothing.
type WholeUnion<K> = [K] extends ["list"] ? "just a list" : "more than one";
const whole: WholeUnion<Kind> = "more than one";
const single: WholeUnion<"list"> = "just a list";
console.log(whole, single);

// An indexed access is not a naked parameter either, so this tests the union
// of every `kind` a `Field` can have rather than one at a time.
interface Field {
  readonly kind: Kind;
  readonly label: string;
}
type FromIndexed<F extends Field> = F["kind"] extends "list" ? "list" : "other";
const indexed: FromIndexed<Field> = "other";
const narrowed: FromIndexed<{ kind: "list"; label: string }> = "list";
console.log(indexed, narrowed);

// A parameter bound to one type is one test, distribution or not.
type Plain<T> = T extends string ? "yes" : "no";
const plain: Plain<string> = "yes";
const plainNo: Plain<number> = "no";
console.log(plain, plainNo);

// Through an option, where `undefined` is a member like any other.
type Maybe<K> = K extends undefined ? "absent" : "present";
const absent: Maybe<undefined> = "absent";
const present: Maybe<"text"> = "present";
const either: Maybe<"text" | undefined> = "absent";
const either2: Maybe<"text" | undefined> = "present";
console.log(absent, present, either, either2);

// `infer` reads a type out of the shape rather than comparing against one, so
// the test and the answer are the same walk: the pattern matches or the false
// arm is taken, and nothing is bound to a guess.
type Elem<T> = T extends (infer U)[] ? U : T;
const one: Elem<string[]> = "in an array";
const notAnArray: Elem<number> = 4;
console.log(one, notAnArray);

type Settled<T> = T extends Promise<infer U> ? U : T;
const settled: Settled<Promise<number>> = 5;
const unsettled: Settled<string> = "not a promise";
console.log(settled, unsettled);

type Answers<F> = F extends (...args: never[]) => infer R ? R : never;
function label(n: number): string {
  return `n=${n}`;
}
const answered: Answers<typeof label> = label(2);
console.log(answered);

type Values<M> = M extends Map<infer _K, infer V> ? V : never;
const values: Values<Map<string, boolean>> = true;
console.log(values);

interface Cell<T> {
  held: T;
}
type Held<C> = C extends Cell<infer U> ? U : never;
const held: Held<Cell<string[]>> = ["a", "b"];
console.log(held.join(","));

type Pieces<T> = T extends [infer A, infer B] ? A : never;
const piece: Pieces<[string, number]> = "left";
console.log(piece);
