// tsllvm-refuses: expands into itself
type Tree<T> = { value: T; kids: Tree<T>[] };
function count<T>(t: Tree<T>): number {
  let n = 1;
  for (const k of t.kids) n += count(k);
  return n;
}
console.log(count({ value: 1, kids: [{ value: 2, kids: [] }] }));
