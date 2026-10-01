interface Box { v: number }
function pick(n: number): false | Box | "" | 0 {
  if (n === 0) return false;
  if (n === 1) return "";
  if (n === 2) return 0;
  return { v: n };
}
for (const n of [0, 1, 2, 3]) {
  const p = pick(n);
  if (p) console.log("box", p.v);
  else console.log("falsy", JSON.stringify(p));
  if (!p) {
    const kind: false | "" | 0 = p;
    console.log(typeof kind);
  }
}
function flag(b: boolean | Box): string {
  return b ? (typeof b === "boolean" ? "true" : String(b.v)) : "false";
}
console.log(flag(true), flag(false), flag({ v: 9 }));
