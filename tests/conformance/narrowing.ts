// The tests that decide which type a value has on a branch, and the four that
// used to be refused: a user-written type guard, an assertion function, `in`
// over a union, and a `switch` on a discriminant.
//
// What they have in common is that none of them is a question `typeof` can
// ask. `typeof` knows six words and everything the allocator hands out answers
// `"object"` for all of them, so telling two object types apart, or naming a
// type the language has no word for, needs the program to say what it proved.
//
// A guard proves it on a branch, an assertion proves it from the call on, and
// a `switch` arm proves it the way the chain of `===` it stands for would.

// ------------------------------------------------------------- type guards

function isStr(v: string | number): v is string {
  return typeof v === "string";
}

function guarded(v: string | number): string {
  // Both branches: the one that took it keeps the member, and the other keeps
  // the rest rather than leaving nothing said.
  if (isStr(v)) {
    return "str " + v.toUpperCase();
  }
  return "num " + String(v * 2);
}

console.log(guarded("ab"), guarded(21));

// A guard whose parameter is not the first, and one written as a closure.
function tagged(k: string, v: string | number): v is string {
  return k.length > 0 && typeof v === "string";
}
const isBuf = (v: string | ArrayBuffer): v is ArrayBuffer => v instanceof ArrayBuffer;

console.log(tagged("k", "x") ? "yes" : "no", tagged("k", 1) ? "yes" : "no");
console.log(isBuf(new ArrayBuffer(4)) ? "buffer" : "string");

function sized(v: string | ArrayBuffer): number {
  return isBuf(v) ? v.byteLength : v.length;
}

console.log(sized("abc"), sized(new ArrayBuffer(9)));

// A guard on a method, and one that narrows to a subclass the way `instanceof`
// does.
class Shape {
  name = "shape";
}
class Circle extends Shape {
  radius = 2;
}
class Guards {
  isCircle(s: Shape): s is Circle {
    return s instanceof Circle;
  }
}
const guards = new Guards();

function describe(s: Shape): string {
  return guards.isCircle(s) ? "circle " + String(s.radius) : s.name;
}

console.log(describe(new Circle()), describe(new Shape()));

// A guard over an `unknown`, which is the shape a parser answers.
function isNumber(v: unknown): v is number {
  return typeof v === "number";
}

const parsed: unknown = 7;
console.log(isNumber(parsed) ? parsed * 3 : -1);

// ------------------------------------------------------ assertion functions

function assertString(v: string | number): asserts v is string {
  if (typeof v !== "string") {
    throw new Error("not a string");
  }
}

// An assertion narrows from the call to the end of the block rather than on a
// branch, which is the whole difference from a guard.
function shout(v: string | number): string {
  assertString(v);
  return v.toUpperCase();
}

console.log(shout("quiet"));

// `asserts v` with no type says only that the value is there.
function assertPresent(v: number | undefined): asserts v {
  if (v === undefined) {
    throw new Error("absent");
  }
}

function doubled(v: number | undefined): number {
  assertPresent(v);
  return v * 2;
}

console.log(doubled(21));

// ------------------------------------------------ `in` and a `switch` on it

type Text = { kind: "text"; body: string };
type Count = { kind: "count"; n: number };
type Flag = { kind: "flag"; on: boolean };
type Note = Text | Count | Flag;

// `in` asks which members carry a property, which for a union whose members
// differ by what they hold is the test the discriminant would otherwise be.
function byProperty(note: Note): string {
  if ("body" in note) {
    return "body " + note.body;
  }
  if ("n" in note) {
    return "n " + String(note.n);
  }
  return "on " + String(note.on);
}

// The other branch narrows too, so an `else` chain reaches the last member.
function byAbsence(note: Note): string {
  if (!("body" in note)) {
    return "n" in note ? "not-text n" : "not-text flag";
  }
  return "text";
}

// A `switch` arm proves what the `===` it stands for proves, and its
// `default` keeps the members no arm named.
function bySwitch(note: Note): string {
  switch (note.kind) {
    case "text":
      return "case body " + note.body;
    case "count":
      return "case n " + String(note.n);
    default:
      return "case on " + String(note.on);
  }
}

const notes: Note[] = [
  { kind: "text", body: "hello" },
  { kind: "count", n: 3 },
  { kind: "flag", on: true },
];
for (const note of notes) {
  console.log(byProperty(note), byAbsence(note), bySwitch(note));
}

// A `switch` on `typeof`, and one on a set of string literals, which are the
// other two discriminants an arm can name.
function byTypeof(v: string | number | boolean): string {
  switch (typeof v) {
    case "string":
      return "s" + v.toUpperCase();
    case "number":
      return "n" + String(v + 1);
    default:
      return "b" + String(v);
  }
}

function byMode(mode: "add" | "sub" | "mul"): number {
  switch (mode) {
    case "add":
      return 1;
    case "sub":
      return 2;
    default:
      return 3;
  }
}

console.log(byTypeof("a"), byTypeof(2), byTypeof(true));
console.log(byMode("add"), byMode("sub"), byMode("mul"));

// A path narrowed through an object that a test in the same condition
// narrowed. The type checker settled both and the builder read `payload` off
// the declared type, where the field is not, so this compiled and then refused
// to build.
class Message {
  kind: string = "plain";
}
class Rich extends Message {
  payload: unknown = 0;
}
function carried(m: Message): number {
  if (m instanceof Rich && typeof m.payload === "number") {
    return m.payload;
  }
  if (m instanceof Rich) {
    const p = m.payload;
    if (typeof p === "string") return p.length;
  }
  return -1;
}
const rich = new Rich();
console.log(carried(rich), carried(new Message()));
rich.payload = "abcd";
console.log(carried(rich));

// A predicate handed to `filter`, which is the one place a guard proves
// something about a value nobody wrote down. `tsc` answers `string[]` here and
// this answered the `(string | number)[]` it was called on, so the program
// below type-checked there and not here, which the contract calls a bug in the
// same way as the reverse.
function isText(v: string | number): v is string {
  return typeof v === "string";
}
function isCount(v: string | number): v is number {
  return typeof v === "number";
}
const mixedValues: (string | number)[] = ["a", 1, "bb", 22, "ccc"];
console.log(mixedValues.filter(isText).map((s) => s.toUpperCase()).join(","));
console.log(mixedValues.filter(isCount).map((n) => n * 2).join(","));

// The same over an `unknown`, whose members are the six the box records.
function isWord(v: unknown): v is string {
  return typeof v === "string";
}
const anything: unknown[] = ["x", 1, true, "yy"];
console.log(anything.filter(isWord).map((s) => s.length).join(","));

// A callback that is not a guard leaves the type alone, and so does a class
// hierarchy: a subclass sits in a base's slot unchanged, so there is no tag to
// come out from under.
console.log(mixedValues.filter((v) => typeof v === "string").length);
class Shape2 {
  sides: number = 0;
}
class Square extends Shape2 {
  override sides: number = 4;
}
function isSquare(s: Shape2): s is Square {
  return s instanceof Square;
}
const shapes: Shape2[] = [new Shape2(), new Square(), new Square()];
console.log(shapes.filter(isSquare).length, shapes.filter(isSquare)[0]?.sides);
export {};
