interface Leaf {
  readonly _tag: "leaf";
  readonly v: number;
}

interface Wrap<A extends Tree = Tree> {
  readonly _tag: "wrap";
  readonly held: A;
}

type Tree = Leaf | Wrap;

function depth(t: Tree): number {
  return t._tag === "leaf" ? 1 : 1 + depth(t.held);
}

const leaf: Tree = { _tag: "leaf", v: 7 };
const once: Tree = { _tag: "wrap", held: leaf };
const twice: Tree = { _tag: "wrap", held: once };

console.log(depth(leaf), depth(once), depth(twice));
