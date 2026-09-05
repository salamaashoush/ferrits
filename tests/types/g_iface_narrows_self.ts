interface Base<Rebuilt> {
  readonly tag: string;
  readonly rebuild: Rebuilt | null;
}

interface Leaf extends Base<Leaf> {
  readonly rebuild: Leaf | null;
}

const inner: Leaf = { tag: "inner", rebuild: null };
const leaf: Leaf = { tag: "leaf", rebuild: inner };

function depth(l: Leaf): number {
  return l.rebuild === null ? 1 : 1 + depth(l.rebuild);
}

console.log(leaf.tag, depth(leaf), depth(inner));
