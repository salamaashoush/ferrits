// A tuple written out in a `return` is made at the declared result's types:
// a pattern where a `RegExp` is declared is the object, and an empty array or
// record is one of the declared element.
type Matcher = [RegExp, number[][], Record<string, number>];
function build(): Matcher {
  return [/^$/, [], {}];
}
function filled(): Matcher {
  return [/^\/(\w+)$/, [[1]], { a: 1 }];
}
const empty = build();
console.log(empty[0], empty[1].length, Object.keys(empty[2]).length, "/x".match(empty[0]));
const full = filled();
console.log(full[0].source, full[1][0], full[2], "/salama".match(full[0])?.[1]);
const table: Record<string, Matcher | null> = { GET: build() };
const found = table["GET"] as Matcher;
console.log(found[0].test(""), found[0].test("/"));
