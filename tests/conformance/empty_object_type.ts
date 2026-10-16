// `{}` is every value but `null` and `undefined`, and `x!` over an `unknown`
// is that type: whatever the slot held, a record, a layout, a string or a
// number, is read as itself.
const pool: unknown[] = [{ name: "a", version: "1" }, JSON.parse('{"name":"j"}'), "text", 7, [1, 2]];
for (let i = 0; i < pool.length; i++) {
  const u = pool[i]!;
  if (typeof u === "object" && u !== null) console.log(i, "name" in u, Object.hasOwn(u, "version"), Array.isArray(u));
  else console.log(i, typeof u, String(u));
}
function show(value: {}): string { return typeof value + ":" + String(value); }
console.log(show("s"), show(3), show(true), show([1]));
// An `unknown` holding an array of `unknown`s, joined the way the elements
// would each be written.
const mixed: unknown = [1, "a", [2, 3], null, undefined, true, { x: 1 }];
console.log(String(mixed), `${mixed}`);
