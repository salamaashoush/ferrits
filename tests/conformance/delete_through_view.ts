type Group = "dependencies" | "devDependencies";
interface Manifest {
  name: string;
  dependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
  peerDependencies?: Record<string, string>;
}
interface Root {
  name: string;
  dependencies?: Record<string, string>;
  devDependencies?: Record<string, string>;
  peerDependencies?: Record<string, string>;
  workspaces?: string[];
}
function drop(manifest: Manifest, group: Group, name: string): boolean {
  const map = manifest[group];
  if (!map || !Object.hasOwn(map, name)) return false;
  delete map[name];
  if (Object.keys(map).length === 0) delete manifest[group];
  return true;
}
function prune(found: Manifest): void {
  const declared = found.peerDependencies ?? {};
  delete declared.gone;
  if (Object.keys(declared).length === 0) delete found.peerDependencies;
}
function maybe(found: Manifest | undefined): boolean {
  return delete found?.peerDependencies;
}
const root: Root = { name: "root", dependencies: { a: "1" }, peerDependencies: { gone: "1" }, workspaces: ["x"] };
const plain: Manifest = { name: "plain", devDependencies: { b: "2", c: "3" }, peerDependencies: { kept: "1" } };
console.log(drop(root, "dependencies", "a"), drop(root, "dependencies", "a"), drop(plain, "devDependencies", "b"));
prune(root);
prune(plain);
console.log(Object.keys(root), root.dependencies, root.peerDependencies, JSON.stringify(root));
console.log(Object.keys(plain), plain.devDependencies, JSON.stringify(plain));
console.log(maybe(plain), maybe(undefined), Object.keys(plain), "peerDependencies" in plain);
const packages: Record<string, Root> = { k: plain, r: root };
delete packages["k"]!.devDependencies;
delete packages.r?.workspaces;
console.log(JSON.stringify(packages));

// A member its own layout declares as always there, deleted through a type
// that makes it optional, is gone from the value: its keys, its JSON and a
// read through that type, and written again it is the last of them.
interface Loose {
  a?: number;
  b: string;
  d?: string[];
}
interface Wider {
  a?: number;
  b: string;
  c?: string;
  d?: string[];
}
function strip(v: Loose): void {
  delete v.a;
  delete v.d;
}
function read(v: Loose): string {
  return `${v.a} ${v.b} ${v.d?.length} ${"a" in v} ${Object.hasOwn(v, "d")}`;
}
const exact = { a: 1, b: "x", d: ["p", "q"] };
const wider: Wider = { a: 2, b: "w", c: "c", d: ["r"] };
console.log(read(exact), read(wider));
strip(exact);
strip(wider);
console.log(read(exact), read(wider));
console.log(Object.keys(exact), JSON.stringify(exact), exact);
console.log(wider.a, Object.keys(wider), JSON.stringify(wider), wider);
const again: Loose = exact;
again.a = 7;
again.d = ["z"];
console.log(read(exact), exact.a, exact.d, Object.keys(exact), JSON.stringify(exact));
