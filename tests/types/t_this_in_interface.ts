interface Node2 {
  readonly tag: string;
  readonly self: this | null;
}

interface Wide extends Node2 {
  readonly width: number;
}

const leaf: Wide = { tag: "leaf", self: null, width: 1 };
const held: Wide = { tag: "held", self: leaf, width: 2 };

console.log(leaf.tag, held.width, held.self === null ? "none" : held.self.tag);
