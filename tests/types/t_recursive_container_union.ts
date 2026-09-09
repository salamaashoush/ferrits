type Tree<T> = T | ReadonlyArray<Tree<T>>;
function total(tree: Tree<number>): number {
  if (typeof tree === "number") return tree;
  let result = 0;
  for (const child of tree) result += total(child);
  return result;
}
function join(tree: Tree<string>): string {
  if (typeof tree === "string") return tree;
  let result = "";
  for (const child of tree) result += join(child);
  return result;
}
console.log(total([1, [2, 3], 4]), join(["a", ["b", "c"]]));

type NullableTree = number | null | undefined | NullableTree[];
function nullableTotal(tree: NullableTree): number {
  if (tree == null) return 0;
  if (typeof tree === "number") return tree;
  let result = 0;
  for (const child of tree) result += nullableTotal(child);
  return result;
}
console.log(nullableTotal([null, undefined, 1, [2, null, 3]]));

type RecordTree<T> = T | TreeRecord<T> | ReadonlyArray<RecordTree<T>>;
interface TreeRecord<T> { readonly [key: string]: RecordTree<T> }
function recordTotal(tree: RecordTree<number>): number {
  if (typeof tree === "number") return tree;
  let result = 0;
  if (Array.isArray(tree)) {
    for (const child of tree) result += recordTotal(child);
  } else {
    for (const key of Object.keys(tree)) result += recordTotal((tree as TreeRecord<number>)[key]!);
  }
  return result;
}
console.log(recordTotal({ a: 1, b: [2, { c: 3 }] }));

// The widest instantiation absorbs the other arms, but must not poison
// narrower instantiations of the same recursive declaration.
const anything: Tree<unknown> = "wide";
console.log(anything, total([5, [6]]));

// Captured containers retain their leaves after the creating call returns.
function retained() {
  const tree: Tree<string> = ["retained", [" leaf"]];
  return () => join(tree);
}
console.log(retained()());

function classify(tree: NullableTree): string {
  if (tree === undefined) return "undefined";
  if (tree === null) return "null";
  if (typeof tree === "number") return "number";
  let out = "[";
  for (const child of tree) out += classify(child) + ",";
  return out + "]";
}
console.log(classify([null, undefined, 4, [undefined]]));
function zero(tree: NullableTree): string {
  if (tree) return "present";
  if (typeof tree === "number") return "zero";
  return "absent";
}
console.log(zero(0), zero(null), zero(undefined));
