// A walk up `parent` links that answers the node it stops at, borrowed from
// the node it started at. The answer leaves with a reference of its own, and
// the start, held for the walk only to keep the chain alive, has to be let go
// on that path too: treated as handed back with the answer, it never was, and
// every chain built here stayed alive, 392 bytes a turn.
class Node {
  parent: Node | undefined = undefined;
  name: string;
  constructor(name: string) {
    this.name = name;
  }
}
class File extends Node {}
function fileOf(node: Node): File {
  let parent = node.parent;
  if (parent === undefined) return node as File;
  for (;;) {
    const next: Node | undefined = parent.parent;
    if (next === undefined) return parent as File;
    parent = next;
  }
}
const turns = Number(process.argv[2] ?? "1000");
let total = 0;
for (let i = 0; i < turns; i++) {
  const f = new File("f");
  let leaf: Node = f;
  for (let j = 0; j < 3; j++) {
    const n = new Node("n" + j);
    n.parent = leaf;
    leaf = n;
  }
  total += fileOf(leaf).name.length + fileOf(f).name.length;
}
console.log(total);
