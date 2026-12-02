import { Usage, Mode, lookupMode, Holder } from "./consts.js";

type Base = { id: number };
type ArmA = { kind: "a"; val: string };
type ArmB = { kind: "b"; count: number };
type Desc = Base & (ArmA | ArmB);

function describe(d: Desc): string {
  if (d.kind === "a") return `${d.id}:a:${d.val}`;
  return `${d.id}:b:${d.count}`;
}

console.log("enum:", Usage.READ, Usage.WRITE, Usage.BOTH, Mode.FAST, Mode.SAFE);
console.log("lookup:", lookupMode("normal"), lookupMode("add"), lookupMode("darken"), lookupMode("screen"));
console.log("desc:", describe({ id: 1, kind: "a", val: "hi" }), describe({ id: 2, kind: "b", count: 7 }));

const h = new Holder("test");
console.log("holder-before:", h.hasRef(), h.ref.v);
h.destroy();
console.log("holder-after:", h.hasRef());
