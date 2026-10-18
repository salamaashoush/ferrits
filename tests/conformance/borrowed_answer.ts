// A function answering what its arguments hold answers at +0. A caller that
// keeps the answer, or replaces what held it before reading it, takes a
// reference of its own; one that only reads it takes none. What each reads has
// to be what node reads.
class Sym {
  id: number;
  name: string;
  merged: Sym | undefined;
  constructor(id: number, name: string, merged: Sym | undefined) {
    this.id = id;
    this.name = name;
    this.merged = merged;
  }
}
class Table {
  merged = new Map<number, Sym>();
}
function resolve(t: Table, s: Sym): Sym {
  const m = t.merged.get(s.id);
  if (m !== undefined) return m;
  return s;
}
function twice(t: Table, s: Sym): string {
  const m = resolve(t, s);
  return m.name + ":" + resolve(t, m).name;
}
function replaced(t: Table, s: Sym): string {
  const m = resolve(t, s);
  t.merged.set(s.id, new Sym(s.id, "replaced" + s.id, m));
  return m.name + " then " + resolve(t, s).name + " over " + resolve(t, s).merged!.name;
}
function kept(t: Table, s: Sym): Sym[] {
  const out: Sym[] = [];
  out.push(resolve(t, s));
  return out;
}
const t = new Table();
const syms: Sym[] = [];
for (let i = 0; i < 6; i++) {
  const s = new Sym(i, "s" + i, undefined);
  syms.push(s);
  if (i % 2 === 0) t.merged.set(i, new Sym(i, "m" + i, s));
}
const held = syms.map((s) => kept(t, s)[0]!);
for (const s of syms) console.log(twice(t, s), "|", replaced(t, s));
console.log(held.map((s) => s.name).join(","), syms.map((s) => twice(t, s)).join(","));
