type Tree = { v: number; kids: Tree[] };

const leaf: Tree = { v: 3, kids: [] };
const root: Tree = { v: 1, kids: [{ v: 2, kids: [leaf] }] };

function total(t: Tree): number {
  let n = t.v;
  for (const k of t.kids) {
    n += total(k);
  }
  return n;
}

console.log(total(root));
