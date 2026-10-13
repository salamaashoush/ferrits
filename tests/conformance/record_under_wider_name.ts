// A record of one value type held where a record of `unknown`s is declared:
// the same table under the wider name. A read, a listing, a spread and
// `JSON.stringify` through that name answer what the table holds, and a
// store of a value it can hold is seen through both names.
function show(label: string, fields?: Record<string, unknown>): string {
  if (!fields) return label;
  const parts: string[] = [];
  for (const key of Object.keys(fields)) parts.push(`${key}=${String(fields[key])}`);
  for (const [key, value] of Object.entries(fields)) parts.push(`${key}:${typeof value}`);
  const values = Object.values(fields).map((value) => typeof value).join("/");
  const spread: Record<string, unknown> = { ...fields, extra: true };
  return `${label} ${parts.join(",")} ${values} ${JSON.stringify(fields)} ${"a" in fields} ${JSON.stringify(spread)}`;
}
const dynamic: Record<string, unknown> = { a: 1, b: "two" };
console.log(show("dynamic", dynamic));
const counts: Record<string, number> = { a: 1, b: 2.5 };
console.log(show("counts", counts));
const names: Record<string, string> = { a: "x" };
console.log(show("names", names));
const flags: Record<string, boolean> = { on: true, off: false };
console.log(show("flags", flags));
console.log(show("none"));

// One table under two names: a store through the wide one is seen through the other.
function bump(fields: Record<string, unknown>, key: string): void {
  const held = fields[key];
  fields[key] = typeof held === "number" ? held + 1 : 0;
}
bump(counts, "a");
bump(counts, "c");
console.log(counts.a, counts.c, Object.keys(counts).join(","));
const wide: Record<string, unknown> = counts;
console.log(wide === counts, wide.b);
console.log(wide);

export {};
