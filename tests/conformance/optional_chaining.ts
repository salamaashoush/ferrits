interface Node2 { name: string; next: Node2 | null; }
const a: Node2 = { name: "a", next: null };
const b: Node2 = { name: "b", next: a };
console.log(b.next?.name, a.next?.name);
console.log(b.next?.next?.name ?? "end");

const m = new Map<string, string>();
m.set("k", "v");
console.log(m.get("k")?.length, m.get("zz")?.length);
console.log(m.get("zz")?.toUpperCase() ?? "missing");

const rows: string[] = ["one"];
console.log(rows[0]?.length, rows[9]?.length, rows[9]?.length ?? -1);

// A chain more than one link long, over a base that is absent.
//
// There is one `ChainExpression` around the whole of `a?.b?.c`, so every link
// but the outermost is an ordinary member expression carrying its own `?.`.
// Lowering one of those without the chain around it read it without testing
// what it was read from, and `d()` below walked a null pointer.
interface Inner { depth: number; label?: string }
interface Middle { inner?: Inner }
interface Outer2 { middle?: Middle }

function d(o?: Outer2): number {
  return o?.middle?.inner?.depth ?? -1;
}
console.log(d(), d({}), d({ middle: {} }), d({ middle: { inner: { depth: 3 } } }));

function label(o?: Outer2): string {
  return o?.middle?.inner?.label ?? "none";
}
console.log(label(), label({ middle: { inner: { depth: 1 } } }));
console.log(label({ middle: { inner: { depth: 1, label: "L" } } }));

// A test on a chain proves every link of it, which is what makes the value
// readable without the `?.` afterwards. An absent base makes the whole chain
// absent, so a branch that ruled that out ruled out every link.
function depthOf(o?: Outer2): number {
  if (o?.middle?.inner === undefined) return -1;
  return o.middle.inner.depth;
}
console.log(depthOf(), depthOf({}), depthOf({ middle: { inner: { depth: 7 } } }));

interface Opts2 { key?: string }
function pick(fallback: string, opts?: Opts2): string {
  return opts?.key === undefined ? fallback : opts.key;
}
console.log(pick("f"), pick("f", {}), pick("f", { key: "k" }));

// The same rule read from the other end, and through an `else`.
function pick2(fallback: string, opts?: Opts2): string {
  if (opts?.key !== undefined) return opts.key;
  return fallback;
}
console.log(pick2("f"), pick2("f", { key: "k" }));
