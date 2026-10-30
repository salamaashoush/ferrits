// A tree whose children point back at their parent, built and dropped. All
// of it is garbage the moment the loop moves on, and all of it is cyclic, so
// every object is the cycle collector's to find.

class El {
  parent: El | null = null;
  children: El[] = [];
  tag: number;
  constructor(tag: number) {
    this.tag = tag;
  }
  add(c: El): void { c.parent = this; this.children.push(c); }
}
function build(n: number): El {
  const root = new El(0);
  for (let i = 0; i < n; i++) { const c = new El(i); root.add(c); for (let j = 0; j < 4; j++) c.add(new El(j)); }
  return root;
}
let sum = 0;
for (let i = 0; i < 4000; i++) { const r = build(50); sum += r.children.length + r.children[7]!.children[2]!.parent!.tag; }
console.log(sum);
