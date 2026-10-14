// A spread that may not happen, into a value whose property order is its own.
//
// `{ name, ...(off && { offRegistry: true }), version }` has `offRegistry`
// between the two where the spread happened and not at all where it did not,
// and a property written after the literal comes after both. A layout that
// keeps each value's order as a list logs what a conditional spread handed
// over at the place the spread is written, only in a value it happened for.
interface Entry { name: string; fetchName?: string; offRegistry?: true; version: string; resolved?: string; note?: string }
function make(name: string, real: string, elsewhere: boolean): Entry {
  return {
    name,
    ...(real !== name && { fetchName: real }),
    ...(elsewhere && { offRegistry: true }),
    version: "1",
  };
}
const a = make("a", "a", false);
const b = make("a", "b", true);
// What makes the layout keep its order: a property written after the literal.
a.note = "later";
b.resolved = "url";
b.note = "n";
console.log(JSON.stringify(a), Object.keys(a).join(","));
console.log(JSON.stringify(b), Object.keys(b).join(","));
delete b.fetchName;
b.fetchName = "again";
console.log(JSON.stringify(b));
const c = make("c", "d", false);
console.log(JSON.stringify(c), "offRegistry" in c, "fetchName" in c);
// An earlier entry keeps its place when a spread writes it again.
function over(first: string, replace: boolean): Entry {
  return { name: "n", fetchName: first, ...(replace && { fetchName: "replaced", resolved: "r" }), version: "2" };
}
const d = over("f", true);
const e = over("f", false);
d.note = "x";
e.note = "y";
console.log(JSON.stringify(d), JSON.stringify(e));
export {};
