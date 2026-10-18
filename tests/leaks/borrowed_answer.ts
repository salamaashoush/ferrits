// A function answering what its arguments already hold answers it at +0, and
// each caller takes a reference only where it keeps the answer: a lookup
// answered into a fresh list, an answer the caller replaces in the map it came
// from before reading it, and one it only reads. Each of the three has to end
// with every count where it started, or the turns pile up.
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
function kept(t: Table, s: Sym): Sym[] {
  return [resolve(t, s)];
}
function replaced(t: Table, s: Sym): string {
  const m = resolve(t, s);
  t.merged.set(s.id, new Sym(s.id, "r" + s.id, m));
  return m.name;
}
function read(t: Table, s: Sym): number {
  return resolve(t, s).name.length + resolve(t, resolve(t, s)).id;
}
const turns = Number(process.argv[2] ?? "1000");
let total = 0;
for (let i = 0; i < turns; i++) {
  const t = new Table();
  const s = new Sym(i, "s" + i, undefined);
  t.merged.set(i, new Sym(i, "m" + i, s));
  total += kept(t, s).length + read(t, s) + replaced(t, s).length + read(t, s);
  resolve(t, s);
}
console.log(total);
