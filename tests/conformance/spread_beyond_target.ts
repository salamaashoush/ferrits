// A spread bringing properties the target does not declare is not an excess
// property to tsc, which checks only the ones written out. The object keeps
// them, as node's does.

interface Project { dir: string; log?: (s: string) => void }
interface Install extends Project { frozen: boolean; registry: string }
function open(p: Project): string {
  p.log?.(p.dir);
  return JSON.stringify(p) + " " + Object.keys(p).join(",");
}
const options: Install = { dir: "/x", frozen: true, registry: "r" };
console.log(open({ ...options, log: (s) => console.log("log", s) }));
console.log(open({ ...options }));
