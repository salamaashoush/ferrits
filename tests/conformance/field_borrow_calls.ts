// A value read out of a field and held across calls, which the counting pass
// borrows from the object where no call can write that field. `bump` writes
// a different field and `look` none, so `use` keeps no count of its own;
// `swap` replaces the field, so `risky` must, or the old value goes with it.
class T {
  name: string;
  next: T | null = null;
  n = 0;
  constructor(name: string) {
    this.name = name;
  }
}
class Holder {
  t: T;
  other: T;
  constructor(t: T, o: T) {
    this.t = t;
    this.other = o;
  }
}
let sink = 0;
function look(t: T): number {
  return t.name.length + t.n;
}
function bump(h: Holder): void {
  h.other.n++;
  sink++;
}
function swap(h: Holder): void {
  h.t = new T("fresh" + sink);
}
function use(h: Holder): number {
  const t = h.t;
  let s = look(t);
  bump(h);
  s += look(t);
  return s + t.name.length;
}
function risky(h: Holder): number {
  const t = h.t;
  swap(h);
  return look(t) + t.name.length;
}
const hs: Holder[] = [];
for (let i = 0; i < 50; i++) hs.push(new Holder(new T("t" + i), new T("o" + i)));
let total = 0;
for (let r = 0; r < 20; r++) for (const h of hs) total += use(h) + risky(h);
console.log(total, sink, hs[3]!.t.name, hs[3]!.other.n);
