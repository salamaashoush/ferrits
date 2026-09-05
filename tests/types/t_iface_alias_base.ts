// An interface with nothing of its own and one base that is not a layout is a
// name for that base. `interface JsonArray extends ReadonlyArray<Json> {}` is
// how a library gives a name to an array or a record it means to be one type,
// and it was refused as "not an interface, so it is not a base": there is no
// member for a layout to hold, so there is nothing to reconcile.
type Json = string | number | boolean;

interface JsonArray extends ReadonlyArray<Json> {}

interface Defs extends Record<string, number> {}

const a: JsonArray = ["x", 1, true];
const d: Defs = { one: 1, two: 2 };

console.log(a.length, a[0], d.one, Object.keys(d).join(","));
