// `delete` through an optional chain deletes where the chain reaches and
// answers true where it stops, and a key naming one of a few optional
// properties deletes whichever it names. Printing a record of numbers
// held in a field reads the snapshot the runtime fills with doubles.
interface Res { packages: Record<string, number> }
function drop(kept: Res | undefined, keys: string[]) {
  for (const key of keys) delete kept?.packages[key];
  return kept;
}
console.log(drop({ packages: { a: 1, b: 2 } }, ["a"]), drop(undefined, ["a"]));
interface Manifest { dependencies?: Record<string, string>; devDependencies?: Record<string, string> }
function remove(manifest: Manifest, group: "dependencies" | "devDependencies", name: string): boolean {
  const map = manifest[group];
  if (!map || !Object.hasOwn(map, name)) return false;
  delete map[name];
  if (Object.keys(map).length === 0) delete manifest[group];
  return true;
}
const m: Manifest = { dependencies: { x: "1" }, devDependencies: { y: "2" } };
console.log(remove(m, "dependencies", "x"), m, remove(m, "devDependencies", "z"), m);
const chained: { inner?: { name?: string } } = { inner: { name: "n" } };
console.log(delete chained.inner?.name, chained, delete ({} as { inner?: { name?: string } }).inner?.name);
