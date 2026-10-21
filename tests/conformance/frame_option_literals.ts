// An object literal written where it is handed to a body that does not keep
// it lives in the caller's frame: an options object read and let go. One a
// constructor stores, and one
// that becomes a discriminated union's member, does not.
type Opts = { env?: string; path?: string };
function pathOf(url: string, o: Opts): number {
  return url.length + (o.path ? o.path.length : 0) + (o.env ? 1 : 0);
}
class Holds {
  opts: { name: string };
  constructor(opts: { name: string }) {
    this.opts = opts;
  }
}
class Reads {
  name: string;
  constructor(o: { name: string; n: number }) {
    this.name = `${o.name}${o.n}`;
  }
}
type Entry = { kind: "left"; value?: number } | { kind: "right"; other: number };
function kindOf(e: Entry): string {
  return e.kind === "left" ? `left ${e.value ?? "-"}` : `right ${e.other}`;
}
let total = 0;
const kept: Holds[] = [];
for (let i = 0; i < 3; i++) {
  total += pathOf("/salama", { env: "x", path: "/a" });
  kept.push(new Holds({ name: `ashoush${i}` }));
  total += new Reads({ name: "r", n: i }).name.length;
}
console.log(total, kept.map((h) => h.opts.name).join(","));
console.log(kindOf({ kind: "left" }), kindOf({ kind: "right", other: 2 }));
