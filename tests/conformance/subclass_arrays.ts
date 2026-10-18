// An array of a subclass handed over as an array of its base crosses as
// itself, and a store through the base's view that the array can hold goes
// in. A class array where a `readonly` array of a layout is wanted is that
// array's views, and a callback answering `void` fits `boolean | void`.
class Base {
  id: number;
  constructor(id: number) { this.id = id; }
  name(): string { return `b${this.id}`; }
}
class Sub extends Base {
  extra = 7;
  name(): string { return `s${this.id}+${this.extra}`; }
}
class Leaf extends Sub {
  name(): string { return `l${this.id}`; }
}
function names(xs: Base[]): string { return xs.map((x) => x.name()).join(","); }
function add(xs: Base[], x: Base): number { xs.push(x); return xs.length; }
function put(xs: Base[], i: number, x: Base): void { xs[i] = x; }
const subs: Sub[] = [new Sub(1), new Sub(2)];
console.log(names(subs));
console.log(add(subs, new Leaf(3)), names(subs), subs[2]!.extra);
put(subs, 0, new Sub(9));
console.log(names(subs));
const bases: Base[] = [new Base(1)];
console.log(add(bases, new Base(2)), names(bases));
const view: readonly Base[] = subs;
console.log(view.length, subs.map((s) => s.extra).join(","));
class Ref {
  readonly path: string;
  readonly originalPath: string;
  readonly circular: boolean;
  constructor(path: string, originalPath: string, circular: boolean) {
    this.path = path; this.originalPath = originalPath; this.circular = circular;
  }
}
interface Shown { readonly references?: readonly { readonly originalPath: string; readonly circular: boolean }[] }
function show(s: Shown): string {
  return (s.references ?? []).map((r) => `${r.originalPath}:${r.circular}`).join(" ");
}
const refs: readonly Ref[] = [new Ref("/a", "a", false), new Ref("/b", "b", true)];
console.log(show({ references: refs }));
function each(xs: string[], cb: (x: string) => boolean | void): number {
  let n = 0;
  for (const x of xs) {
    n++;
    if (cb(x) === true) return n;
  }
  return n;
}
function log(x: string): void { console.log("saw", x); }
console.log(each(["a", "b"], (x) => log(x)));
console.log(each(["a", "b"], (x) => x === "a"));
