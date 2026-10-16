// Every layout an `unknown` boxes stands behind a view through one table,
// whose entries read each member by name off the box, and an `unknown` read
// as a layout with a string index keeps the properties past its fields.
type Root = { name: string; patched?: Record<string, number>; pnpm?: Record<string, unknown> };
type Loose = Record<string, unknown> & { pnpm?: Record<string, unknown> };
interface Part { pnpm?: Record<string, unknown>; name?: string }
class Pkg { name = "p"; version = "1"; }

function widen(o: object): unknown { return o; }
function describe(u: unknown): string {
  const m = u as Part;
  return `${m.name}:${JSON.stringify(m.pnpm)}`;
}

const root: Root = { name: "r", patched: { a: 1 }, pnpm: { extensions: { b: 2 }, patched: {} } };
const boxed = widen(root);
console.log(describe(boxed), describe(new Pkg()), describe({ pnpm: { x: 1 } }), describe(JSON.parse('{"name":"j"}')));
const parted = boxed as Part;
console.log(parted.pnpm, Object.keys(parted.pnpm ?? {}));
const wide = boxed as Loose;
console.log(wide.pnpm, wide["name"], Object.keys(wide), wide);
const j = JSON.parse('{"name":"j","pnpm":{"x":1},"extra":[1]}') as Loose;
console.log(j["extra"], j.pnpm, Object.keys(j));
console.log(JSON.stringify(wide), JSON.stringify(j));
