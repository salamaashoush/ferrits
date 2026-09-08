// `&` distributes over a union, and over a union inside one: `Issue & {
// input }` where `Issue` is a union whose members include another union, and
// the members of a union among the members are the union's own.
interface Leaf { readonly _tag: "Leaf"; readonly path: string }
interface Pair { readonly _tag: "Pair"; readonly left: string; readonly right: string }
interface Many { readonly _tag: "Many"; readonly count: number }
type Composite = Pair | Many;
type Issue = Leaf | Composite;
type WithInput = Issue & { readonly input: unknown };

function show(i: WithInput): string {
  switch (i._tag) {
    case "Leaf": return `${i.path}:${String(i.input)}`;
    case "Pair": return `${i.left}+${i.right}:${String(i.input)}`;
    case "Many": return `${i.count}:${String(i.input)}`;
  }
}
const items: WithInput[] = [
  { _tag: "Leaf", path: "a.b", input: 1 },
  { _tag: "Pair", left: "l", right: "r", input: "x" },
  { _tag: "Many", count: 3, input: true },
];
console.log(items.map(show).join(" "));
