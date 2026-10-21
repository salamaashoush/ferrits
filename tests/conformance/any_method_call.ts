// A method called on what `tsc` types as `any` is the method of whatever
// the value holds, and node's `TypeError` where it holds none.
class Box {
  v: string;
  constructor(v: string) { this.v = v; }
  show(prefix: string): string { return prefix + this.v; }
}
function anyOf(i: number): any {
  if (i === 0) return Promise.resolve("salama");
  if (i === 1) return new Box("boxed");
  if (i === 2) return undefined;
  return 5;
}
async function main() {
  const p = anyOf(0);
  console.log(await p.then((s: string) => s.toUpperCase()));
  const b = anyOf(1);
  console.log(b.show("> "));
  try { anyOf(2).show("x"); } catch (e) { console.log((e as Error).message); }
  try { anyOf(3).show("x"); } catch (e) { console.log((e as Error).message); }
}
main();
export {};
