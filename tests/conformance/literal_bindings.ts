// A binding a `const` initialised with a literal is that literal where a
// position wants it, as `tsc` reads it, and a number everywhere else.
const VERSION = 1;
const KIND = "lock";
interface Lockfile { lockfileVersion: 1; kind: "lock" | "tree"; n: number }
function assemble(n: number): Lockfile {
  return { lockfileVersion: VERSION, kind: KIND, n };
}
const l = assemble(3);
console.log(l, l.lockfileVersion === VERSION, VERSION + 1);
let v = VERSION;
v = 5;
console.log(v);
