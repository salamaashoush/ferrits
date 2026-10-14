// An `object` or an `unknown` read as a type with an index signature: the
// value is whichever layout went in, boxed, and the view is made of it as it
// is made of any other value.
type Root = {
  name: string;
  patched?: Record<string, number>;
  pnpm?: Record<string, unknown>;
};
type Loose = Record<string, unknown> & { pnpm?: Record<string, unknown> };
interface Part {
  pnpm?: Record<string, unknown>;
}

function set(value: unknown): boolean {
  return value !== null && typeof value === "object" && Object.keys(value).length > 0;
}
function fields(manifest: object): string[] {
  const m = manifest as Loose;
  return [
    ...(set(m.patched) ? ["patched"] : []),
    ...["extensions", "patched"].filter((key) => set(m.pnpm?.[key])).map((key) => `pnpm.${key}`),
  ];
}
function unapplied(manifest: Root): string[] {
  const m = manifest as Record<string, unknown> & { pnpm?: Record<string, unknown> };
  return ["extensions", "patched", "name"].filter((key) => set(m.pnpm?.[key]) || set(m[key]));
}
function widen(o: object): unknown {
  return o;
}

const root: Root = { name: "r", patched: { a: 1 }, pnpm: { extensions: { b: 2 }, patched: {} } };
const bare: Root = { name: "b" };
console.log(fields(root), fields(bare), fields(JSON.parse('{"pnpm":{"patched":{"c":1}}}')));
console.log(unapplied(root), unapplied(bare), unapplied(JSON.parse('{"name":"j","patched":{"k":1}}')));

// The box an `object` holds is the box an `unknown` holds.
const boxed = widen(root);
console.log(typeof boxed, Array.isArray(boxed), boxed);
const asserted = root as Loose;
console.log(Object.keys(asserted.pnpm ?? {}), asserted["name"]);
const parted = boxed as Part;
console.log(Object.keys(parted.pnpm ?? {}));
const wide = boxed as Loose;
console.log(Object.keys(wide.pnpm ?? {}), wide["name"]);
