type Tree<T> = { value: T; kids: Tree<T>[] };
type Walked<T> = { value: T; walk(n: Walked<T>): T };
type Chained<T> = { value: T; next: (n: Chained<T>) => T };

const t: Tree<number> = { value: 1, kids: [{ value: 2, kids: [] }] };
const w: Walked<string> = { value: "w", walk(n) { return n.value } };
const c: Chained<string> = { value: "c", next: (n) => n.value };

console.log(t.kids[0]!.value, w.walk(w), c.next(c));
