// What a replacer answers with. A list or an object it builds is typed, and
// is made plain as it leaves so the walk that writes it can read it:
// `[...value]` and `Object.fromEntries(value)` are what a replacer answers
// for a `Set` and a `Map`, which reach it as themselves so that
// `instanceof` is true of them. One it hands back untouched is written `{}`.
//
// Inside a replacer `value instanceof Map` names the one kind of `Map` the
// value being written can hold, which is read off its type while compiling, so
// what the map holds is read as what it is.

const data = { tags: new Set(["a", "b"]), byId: new Map<string, number>([["x", 1], ["y", 2]]), when: new Date(0), plain: [1, 2] };
console.log(JSON.stringify(data, (key, value) => {
  if (value instanceof Set) return [...value];
  if (value instanceof Map) return Object.fromEntries(value);
  return value;
}));
console.log(JSON.stringify(data, (key, value) => (value instanceof Map ? value.size : value instanceof Set ? "set" : value)));
console.log(JSON.stringify(data), JSON.stringify(data, (k, v) => v), JSON.stringify(data, null, 1).length);
console.log(JSON.stringify([1, 2, 3], (key, value) => (key === "1" ? { was: value, list: ["x"] } : value)));
console.log(JSON.stringify({ p: 5, q: 6 }, function (key, value) {
  if (key !== "p") return value;
  const holder = this as Record<string, unknown>;
  return Object.keys(holder);
}));
console.log(JSON.stringify({ p: 5 }, function (key, value) {
  return key === "p" ? { holderKeys: Object.keys(this as Record<string, unknown>), value } : value;
}));
class Point {
  x: number;
  y: number;
  constructor(x: number, y: number) {
    this.x = x;
    this.y = y;
  }
  toJSON(): number[] {
    return [this.x, this.y];
  }
}
console.log(JSON.stringify({ p: new Point(1, 2) }, function (key, value) {
  return key === "p" ? { holderKeys: Object.keys(this as Record<string, unknown>), value } : value;
}));
const counted = JSON.stringify({ byId: data.byId }, (key, value) => {
  if (value instanceof Map) {
    return value.size;
  }
  return value;
});
console.log(counted);
