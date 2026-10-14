// `Object.hasOwn` and `in` under a name known as the program runs, asked of
// whatever kind of value is there: a layout, a record, an array, a class, a
// value the runtime lays out, and an `unknown` or an `object` holding any of
// them.
class Point {
  x = 1;
  y?: number;
}
function owns(known: object, name: string): boolean {
  return Object.hasOwn(known, name);
}
function either(value: unknown, name: string): string {
  if (value === null || typeof value !== "object") return "not an object";
  return `${Object.hasOwn(value, name)} ${name in value}`;
}
const doc: unknown = JSON.parse('{"peer":{"a":"1"},"list":["x","y"],"n":null}');
const json = doc as { peer?: unknown; list?: unknown; n?: unknown };
console.log(owns({ a: 1 }, "a"), owns({ a: 1 }, "b"), owns(["p", "q"], "1"), owns(["p", "q"], "2"), owns(["p"], "length"));
console.log(owns(new Point(), "x"), owns(new Point(), "y"), owns(new Map([["k", 1]]), "k"), owns(new Error("boom"), "message"));
console.log(either(json.peer, "a"), either(json.peer, "toString"), either(json.list, "0"), either(json.list, "map"), either(json.n, "a"));
for (const value of [json.peer, json.list]) {
  console.log(Object.hasOwn(value as object, "a"), Object.hasOwn(value as object, "1"));
}

// A name written out, asked of a value that may be an array: its indices,
// its length and what its prototype has are all there.
const method: string = ["ma", "p"].join("");
const digit: string = ["", "0"].join("");
const list: unknown = JSON.parse('["x"]');
if (typeof list === "object" && list !== null) {
  console.log("map" in list, "0" in list, "1" in list, "length" in list);
  console.log(method in list, digit in list, Object.hasOwn(list, digit), Object.hasOwn(list, method));
}
const record: unknown = JSON.parse('{"map":1}');
if (typeof record === "object" && record !== null) {
  console.log(method in record, digit in record, "toString" in record, Object.hasOwn(record, method));
}
