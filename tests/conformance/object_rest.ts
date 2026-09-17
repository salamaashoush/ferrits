interface Opts { id: number; name?: string; tags: string[]; nested: { a: number; b: string } }
const full: Opts = { id: 1, name: "n", tags: ["t"], nested: { a: 1, b: "b" } };
const bare: Opts = { id: 2, tags: [], nested: { a: 2, b: "c" } };
for (const o of [full, bare]) {
  const { id, ...rest } = o;
  console.log(id, rest, Object.keys(rest), JSON.stringify(rest), "name" in rest);
}
function strip({ tags, nested: { a, ...inner }, ...others }: Opts): string {
  return tags.length + ":" + a + ":" + JSON.stringify(inner) + ":" + JSON.stringify(others);
}
console.log(strip(full), strip(bare));
class Point { x = 1; y = 2; z = 3; norm() { return this.x + this.y + this.z; } }
const { z, ...flat } = new Point();
console.log(z, flat, Object.keys(flat));
const rec: Record<string, number> = { a: 1, b: 2, c: 3 };
const { b, ...restRec } = rec;
console.log(b, restRec, Object.keys(restRec));
restRec["d"] = 4;
console.log(Object.keys(rec), Object.keys(restRec));
const { ...copy } = full;
copy.id = 99;
console.log(full.id, copy.id, copy.nested === full.nested);
let tail: { name?: string; tags: string[] };
let tail0: number, nest0: { a: number; b: string };
({ id: tail0, nested: nest0, ...tail } = full);
console.log(tail0, nest0.a, tail);
