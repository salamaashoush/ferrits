// A `function` reviver and a `function` replacer read the object or array
// holding each value as `this`. For the root that is an object the
// specification makes for it, whose one property is named by the empty string.
// An arrow takes no receiver and is called the same way.

const text = '{"a":1,"b":{"c":2,"d":[3,4]}}';
const seen: string[] = [];
const out1 = JSON.parse(text, function (key, value) {
  seen.push(key + ":" + JSON.stringify(this));
  return typeof value === "number" ? value * 10 : value;
});
console.log(seen);
console.log(JSON.stringify(out1));
const out2 = JSON.parse("[1,[2]]", function (this: unknown, key: string, value: unknown): unknown {
  return Array.isArray(this) ? [key, (this as unknown[]).length, value] : value;
});
console.log(JSON.stringify(out2));
const plain = JSON.parse(text, (key, value) => (key === "c" ? undefined : value));
console.log(JSON.stringify(plain));
const holders: string[] = [];
const written = JSON.stringify({ a: 1, b: { c: 2 }, d: [5, { e: 6 }] }, function (key, value) {
  holders.push(key + "=" + JSON.stringify(this));
  return typeof value === "number" ? value * 2 : value;
});
console.log(written);
console.log(holders);
const arrowed = JSON.stringify({ a: 1, b: [2] }, (key, value) => (key === "a" ? undefined : value), 1);
console.log(arrowed);
class Point { x: number; y: number; constructor(x: number, y: number) { this.x = x; this.y = y; } toJSON(): number[] { return [this.x, this.y]; } }
console.log(JSON.stringify({ p: new Point(1, 2) }, function (key, value) {
  return key === "p" ? { holderKeys: Object.keys(this as Record<string, unknown>), value } : value;
}));
