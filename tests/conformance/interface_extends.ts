// `interface B extends A`, which is one layout holding both sets of fields.
//
// The order matters and is not a matter of taste: a base's names come first
// and in its own order, then whatever the interface added, which is the order
// the declaration reads in and the order `{ ...base, ...own }` enumerates in.
// `Object.keys` and `JSON.stringify` both print it, so getting it wrong is a
// divergence rather than an internal detail.
//
// A base may be declared after the interface that extends it, a chain may be
// any depth, and an interface may extend several. What a derived interface
// re-declares has to be the same type: one layout has one slot for a name.

interface Base {
  id: number;
  name: string;
}

interface Timestamped {
  created: number;
}

interface Node2 extends Base {
  parent: number;
}

interface Leaf extends Node2 {
  weight: number;
}

interface Both extends Base, Timestamped {
  tag: string;
}

// A base written below the interface that extends it, which is ordinary
// TypeScript and needs the whole file read before either is settled.
interface UsesLater extends Later {
  own: number;
}

interface Later {
  inherited: string;
}

const leaf: Leaf = { id: 1, name: "n", parent: 0, weight: 3 };
console.log(JSON.stringify(leaf));
console.log(Object.keys(leaf).join(","));
console.log(leaf.id + leaf.parent + leaf.weight, leaf.name);

const both: Both = { id: 2, name: "b", created: 100, tag: "t" };
console.log(JSON.stringify(both));
console.log(Object.keys(both).join(","));

const later: UsesLater = { inherited: "i", own: 7 };
console.log(JSON.stringify(later));

// A function typed against the derived interface reads every field of it,
// inherited or not.
function describe(l: Leaf): string {
  return `${l.name}#${l.id} under ${l.parent} at ${l.weight}`;
}
console.log(describe(leaf));

// Re-declaring an inherited name with the same type is allowed and changes
// nothing about the layout.
interface Restated extends Base {
  id: number;
  extra: boolean;
}
const restated: Restated = { id: 3, name: "r", extra: true };
console.log(JSON.stringify(restated), Object.keys(restated).length);
