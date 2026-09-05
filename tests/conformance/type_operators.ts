// The type-level operators that answer at compile time and cost nothing at run
// time.
//
// Every line below is a type this compiler has to compute the same way `tsc`
// does, because what it prints is decided by which member, field or overload
// the type picked. A wrong answer here is not a slow program, it is a
// different one: a template literal that widens to `string` accepts a key the
// object does not have, and a mapped type that drops its `as` writes the field
// under the name it was mapped from.

// Template literal types, over one literal and over a set. The cross product
// is what a set in a hole means, and the members are sorted and deduplicated
// the way every other set of string literals here is.
type Handler = `on${Capitalize<"click" | "move">}`;
const clicked: Handler = "onClick";
const moved: Handler = "onMove";
console.log(clicked, moved);

// The four string intrinsics. `tsc` computes these in the checker rather than
// reading them off a declaration, and so must this.
const up: Uppercase<"ab"> = "AB";
const down: Lowercase<"AB"> = "ab";
const head: Capitalize<"ab"> = "Ab";
const tail: Uncapitalize<"Ab"> = "ab";
console.log(up, down, head, tail);

// A mapped type that renames its keys. `string & K` is the idiom that exists
// because `keyof T` is wider than what `Capitalize` takes, and dropping the
// `as` would write `a` where the program reads `getA`.
type Getters<T> = { [K in keyof T as `get${Capitalize<string & K>}`]: () => T[K] };
const accessors: Getters<{ a: number; b: string }> = {
  getA: () => 1,
  getB: () => "two",
};
console.log(accessors.getA(), accessors.getB());

// `Awaited` unwraps as far as there is a promise, which is what awaiting one
// twice does at run time.
async function answer(): Promise<number> {
  return 42;
}
type Answer = Awaited<ReturnType<typeof answer>>;
const settled: Answer = 42;
console.log(settled);

// `InstanceType` and `ConstructorParameters` read a class through `typeof`,
// which is the only form either is written in.
class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
}
const origin: InstanceType<typeof Point> = new Point(0, 0);
const made: ConstructorParameters<typeof Point> = [3, 4];
console.log(origin.x, new Point(made[0], made[1]).y);

// A labelled tuple. The label is documentation and erased, so this is the same
// type as `[number, number]` and prints the same way.
type Vec2 = [x: number, y: number];
const v: Vec2 = [6, 7];
console.log(v[0] * v[1]);

// Indexed access with a key the call site settled. `K` keeps its literal type
// rather than widening to `string`, which is what makes `o[k]` one field's
// type and one field's offset instead of a lookup.
function field<T, K extends keyof T>(o: T, k: K): T[K] {
  return o[k];
}
const record = { name: "ada", year: 1815 };
console.log(field(record, "name"), field(record, "year"));

// The same key read through a literal written in place.
console.log(record["name"]);

// Higher-order inference. Both lambdas annotate their parameters, so the
// argument types are readable without the body being typed, and the result
// types come from the bodies once the parameters are settled.
function compose<A, B, C>(f: (a: A) => B, g: (b: B) => C): (a: A) => C {
  return (a) => g(f(a));
}
const shout = compose((n: number) => n + 1, (n: number) => `n=${n}`);
console.log(shout(41));

function apply<A, B>(f: (a: A) => B, x: A): B {
  return f(x);
}
console.log(apply((n: number) => n * 2, 21), apply((s: string) => s.length, "abcd"));

// A type argument read through a generic alias rather than a generic
// interface. The two spell the same thing, so a program picks whichever reads
// better and both have to answer.
type Wrapped<T> = { v: T };
function unwrap<T>(w: Wrapped<T>): T {
  return w.v;
}
console.log(unwrap({ v: 3 }), unwrap({ v: "three" }));

// A `switch` naming every member of a union is exhaustive without a
// `default`, which is how this compiler sees a covered union: there is no
// value left for one to catch.
type Colour = "red" | "green" | "blue";
function hex(c: Colour): string {
  switch (c) {
    case "red":
      return "#f00";
    case "green":
      return "#0f0";
    case "blue":
      return "#00f";
  }
}
console.log(hex("red"), hex("green"), hex("blue"));

// A method with type parameters of its own is one member per set of them, not
// one slot: the class is already settled by the receiver, so what varies is a
// single member of a class that otherwise stays as it is.
class Cell<T> {
  v: T;
  constructor(v: T) {
    this.v = v;
  }
  map<U>(f: (t: T) => U): Cell<U> {
    return new Cell(f(this.v));
  }
}
console.log(new Cell(2).map(n => n * 3).v, new Cell("ab").map(s => s.length).v);

// Overloads that disagree about the return type. The body is compiled once per
// signature and typed against what it promises, so `pick(1)` is a `number`
// because the body compiled for it returns one.
function pick(a: number): number;
function pick(a: string): string;
function pick(a: number | string): number | string {
  return a;
}
const picked: number = pick(7);
const spelled: string = pick("seven");
console.log(picked + 1, spelled.length);

// An exhaustiveness check written the way TypeScript writes it. The `default`
// is unreachable, and a `never` still needs somewhere to be written.
type Suit = "clubs" | "hearts";
function unreachable(_x: never): never {
  throw new Error("unhandled suit");
}
function colour(s: Suit): string {
  switch (s) {
    case "clubs":
      return "black";
    case "hearts":
      return "red";
    default: {
      const left: never = s;
      return unreachable(left);
    }
  }
}
console.log(colour("clubs"), colour("hearts"));

// A generic alias that names itself. An alias for an object type has a layout,
// so it reserves one and fills it afterwards rather than rewriting for ever.
type Node<T> = { value: T; kids: Node<T>[] };
function total(n: Node<number>): number {
  let sum = n.value;
  for (const k of n.kids) sum += total(k);
  return sum;
}
console.log(total({ value: 1, kids: [{ value: 2, kids: [] }, { value: 3, kids: [] }] }));

// A tuple rest parameter: a fixed arity wearing a rest's syntax.
function label(...parts: [string, number]): string {
  return `${parts[0]}#${parts[1]}`;
}
console.log(label("row", 4));
