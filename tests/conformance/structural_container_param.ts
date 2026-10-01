// A parameter declared over a container of a narrower layout, handed one of
// a wider layout: the callee is compiled against what it was handed, inside
// arrays, tuples, maps and sets as well as at the top.

interface Workspace { path: string; dir: string; name: string; version: string }
function names(list: { path: string; name: string }[]): string {
  return list.map((w) => `${w.name}@${w.path}`).join(",");
}
const spaces: Workspace[] = [
  { path: "a", dir: "/a", name: "x", version: "1" },
  { path: "b", dir: "/b", name: "y", version: "2" },
];
console.log(names(spaces));

interface Entry { pkg: { id: string }; key: string; bytes: number }
function ids(deps: [string, { pkg: { id: string } }][]): string[] {
  const out: string[] = [];
  for (const [name, { pkg }] of deps) out.push(`${name}:${pkg.id}`);
  return out;
}
const entries: [string, Entry][] = [["n", { pkg: { id: "p" }, key: "k", bytes: 3 }]];
console.log(ids(entries));

function count(m: Map<string, unknown>): number {
  let n = 0;
  for (const _ of m.keys()) n++;
  return n;
}
const tops = new Map<string, { at: number }>([["t", { at: 1 }], ["u", { at: 2 }]]);
console.log(count(tops));

function total(xs: Iterable<string>): number {
  let n = 0;
  for (const x of xs) n += x.length;
  return n;
}
console.log(total(new Map([["ab", 1], ["cde", 2]]).keys()));
