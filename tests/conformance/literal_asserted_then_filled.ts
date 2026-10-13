// An empty literal asserted at a layout and filled afterwards.
//
// `{} as Record<K, V>` claims every property and writes none; the loop below
// it writes them. The value has the ones that were written, in the order
// they were given, which is what `Object.keys`, `in` and `JSON.stringify`
// answer by. Reading one before it is written is the one thing that differs
// from node, and `tests/divergent/claimed_property_read_early.ts` holds it.
const GROUPS = ["peerDependencies", "dependencies", "optionalDependencies"] as const;
function groups(json: Record<string, unknown> | undefined): Record<(typeof GROUPS)[number], object> {
  const out = {} as Record<(typeof GROUPS)[number], object>;
  for (const group of GROUPS) {
    const deps = json?.[group];
    out[group] = typeof deps === "object" && deps !== null ? deps : {};
  }
  return out;
}
console.log(JSON.stringify(groups({ dependencies: { a: "1" }, peerDependencies: 3 })), JSON.stringify(groups(undefined)));
const order = {} as Record<"b" | "a" | "c", number>;
order.c = 3;
order.b = 1;
console.log(JSON.stringify(order), Object.keys(order).join(","), "a" in order);
order.a = 2;
console.log(JSON.stringify(order), Object.keys(order).join(","), order.a + order.b + order.c);
interface Opts { name: string; size: number; tags: string[] }
const opts = {} as Opts;
opts.size = 4;
console.log(JSON.stringify(opts), Object.keys(opts).length, "name" in opts);
opts.name = "n";
opts.tags = ["t"];
console.log(JSON.stringify(opts), opts.tags.length);
const whole: Opts = { name: "w", size: 1, tags: [] };
console.log(JSON.stringify(whole), Object.keys(whole).join(","));
export {};
