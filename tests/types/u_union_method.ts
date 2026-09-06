// A member every member of a union declares is callable without narrowing.
// Reading it as a value already compiled, the read being a switch over the tag
// the object carries and one load per arm, and calling it did not: `const g =
// x.go; g()` and `x.go()` are the same two steps and only the first was found.
//
// A method in an interface is a field holding a function here, so both
// spellings of the declaration are one layout.

interface Circle {
  readonly kind: "circle";
  readonly r: number;
  area(): number;
}
interface Square {
  readonly kind: "square";
  readonly side: number;
  area: () => number;
}
type Shape = Circle | Square;

const circle: Circle = { kind: "circle", r: 2, area: () => 3 * 2 * 2 };
const square: Square = { kind: "square", side: 3, area: () => 3 * 3 };

// Called through the union, with no narrowing in front of it.
function areaOf(s: Shape): number {
  return s.area();
}

// The same thing in two steps, which is what already worked.
function areaVia(s: Shape): number {
  const f = s.area;
  return f();
}

console.log(areaOf(circle), areaOf(square));
console.log(areaVia(circle), areaVia(square));

// The discriminant still reads as the set of literals it can hold, and
// narrowing still reaches what only one member has.
function describe(s: Shape): string {
  return s.kind === "circle" ? `circle ${s.r}` : `square ${s.side}`;
}
console.log(describe(circle), describe(square));

// One that takes arguments, to pin that the call is the closure's own and the
// arguments travel.
interface AddA {
  readonly kind: "a";
  by(n: number): number;
}
interface AddB {
  readonly kind: "b";
  by(n: number): number;
}
const adders: ReadonlyArray<AddA | AddB> = [
  { kind: "a", by: (n: number) => n + 1 },
  { kind: "b", by: (n: number) => n * 2 },
];
console.log(adders.map((a) => a.by(10)).join(","));
