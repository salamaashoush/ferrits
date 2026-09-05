class Leaf {
  readonly _tag: "leaf" = "leaf";
  readonly v: number;
  constructor(v: number) {
    this.v = v;
  }
}

class Pair {
  readonly _tag: "pair" = "pair";
  readonly a: number;
  readonly b: number;
  constructor(a: number, b: number) {
    this.a = a;
    this.b = b;
  }
}

type Node2 = Leaf | Pair;

function total(n: Node2): number {
  if (n._tag === "leaf") {
    return n.v;
  }
  return n.a + n.b;
}

const nodes: Node2[] = [new Leaf(7), new Pair(2, 3), new Leaf(1)];
for (const n of nodes) {
  console.log(n._tag, total(n));
}
