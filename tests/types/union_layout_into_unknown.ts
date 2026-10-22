// A union naming a layout goes into an `unknown` member by member: the
// layout is boxed as one alone is, whether or not anything else in the
// program boxes it first.
function pick(n: number): string | { a: number } | undefined {
  return n > 1 ? "salama" : n > 0 ? { a: 1 } : undefined;
}

const held = new Map<unknown, unknown>();
held.set("text", pick(2));
held.set("layout", pick(1));
held.set("absent", pick(0));
const u: unknown = pick(1);

function put(v: string | { a: number }) {
  held.set("put", v);
}
put({ a: 2 });

for (const [k, v] of held) console.log(k, typeof v, JSON.stringify(v));
if (typeof u === "object" && u !== null && "a" in u) console.log(u.a);
