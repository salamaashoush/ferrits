// An index signature says the keys are not known, and an interface that is
// one says nothing a layout can hold, so a derived interface is its own
// members: the rule `&` already keeps for `{ [k: string]: V } & { a: A }`,
// and Effect's `interface Augment extends Annotations` where `Annotations`
// is `{ readonly [x: string]: unknown }`. A key only the signature would have
// typed is a refusal by name rather than a wrong answer.
//
// `Iterable<A>` as a base declares its one member, `[Symbol.iterator]`, and
// the derived interface carries it as a field. Nothing here can build a
// value of one yet, a generator being a body rather than a value, so what
// this pins is that `interface Chunk<A> extends Iterable<A>` resolves and
// its own members read.
interface Annotations { readonly [x: string]: unknown }
interface Augment extends Annotations { readonly title?: string; readonly weight: number }
interface Bag<A> extends Iterable<A> { readonly size: number; readonly label: string }

function describe(a: Augment): string {
  return `${a.title ?? "untitled"}/${a.weight}`;
}
function size(b: Bag<number>): string {
  return `${b.label}:${b.size}`;
}
const aug: Augment = { title: "t", weight: 2 };
const plain: Augment = { weight: 5 };
console.log(describe(aug), describe(plain), aug.weight + plain.weight, typeof size);
