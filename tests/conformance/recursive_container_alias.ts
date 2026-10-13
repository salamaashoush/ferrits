// An alias that is itself the container of what names it: a record whose
// values may be the record again, and a record and an array that name each
// other. Each is one type however deep a value goes.
type Tree = { [name: string]: string | number | Tree };

type Primitive = string | boolean | number | null;
type List = (Primitive | Dict | List)[];
type Dict = { [key: string]: Primitive | List | Dict };

function depth(tree: Tree): number {
  let deepest = 0;
  for (const key of Object.keys(tree)) {
    const value = tree[key];
    if (typeof value === "object") deepest = Math.max(deepest, depth(value));
  }
  return deepest + 1;
}

function count(dict: Dict): number {
  let seen = 0;
  for (const key of Object.keys(dict)) {
    const value = dict[key];
    seen += 1;
    if (value !== null && typeof value === "object" && !Array.isArray(value)) seen += count(value);
  }
  return seen;
}

const tree: Tree = { a: "x", b: 2, c: { d: "y", e: { f: 3 } } };
console.log(depth(tree));
const inner = tree.c;
if (typeof inner === "object") {
  inner.g = "added";
  console.log(Object.keys(inner).join(","));
}

const dict: Dict = { a: 1, b: { c: true, d: { e: null } }, f: "s" };
console.log(count(dict));
