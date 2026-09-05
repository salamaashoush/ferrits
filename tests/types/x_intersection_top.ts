// Two parts of an intersection that join nothing, and what is left when they
// are taken out.
//
// `unknown` is the top of the lattice, so `unknown & T` is `T`, which is what
// `tsc` answers. And a layout with no fields beside a part that is not a
// layout is that part: an empty `interface` declared so a program can augment
// it merges nothing into the record beside it, and merging is the only thing
// this position could have wanted it for.

type Props = unknown;
type Layout = Props & { name: string };

const l: Layout = { name: "main" };
console.log(l.name);

interface Vars {}
type Bag = Vars & Record<string, string>;

const b: Bag = { a: "one", b: "two" };
console.log(b["a"], b["b"]);

interface Named {
  n: number;
}
type Both = unknown & Named & { s: string };

const t: Both = { n: 1, s: "x" };
console.log(t.n, t.s);
