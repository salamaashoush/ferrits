// A function declared in a body takes a value whose layout merely contains
// the one a parameter declares, as a top-level one does: it is compiled again
// for that layout and captures what its declaration captures.
interface Pkg { name: string; bin: Record<string, string> }
interface Entry { pkg: Pkg; key: string; bytes: number }
interface Window { file: { size: number }; blobs: string[] }
function link(prefix: string) {
  let calls = 0;
  function binsOf(deps: [string, { pkg: Pkg }][]): string[] {
    calls++;
    return deps.map(([name, { pkg }]) => prefix + name + ":" + Object.keys(pkg.bin).join(","));
  }
  function total(window: { file: { size: number } }[]): number {
    return window.reduce((n, { file }) => n + file.size, 0);
  }
  const deps: [string, Entry][] = [
    ["a", { pkg: { name: "a", bin: { x: "1" } }, key: "k", bytes: 3 }],
    ["b", { pkg: { name: "b", bin: {} }, key: "j", bytes: 4 }],
  ];
  const plain: [string, { pkg: Pkg }][] = [["c", { pkg: { name: "c", bin: { y: "2" } } }]];
  const windows: Window[] = [{ file: { size: 5 }, blobs: ["p"] }, { file: { size: 7 }, blobs: [] }];
  console.log(binsOf(deps), binsOf(plain), binsOf(deps).length, total(windows), calls);
}
link(">");
