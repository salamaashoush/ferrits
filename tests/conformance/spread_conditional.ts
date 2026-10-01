// `...(a && { x })` and `...(maybe)`: a falsy or nullish value spreads
// nothing, so what it would hand over is absent rather than present and
// zero, and a property read from it is `T | undefined`.

interface Inputs { root: string; stamps?: { lock: string } }
function state(hash: string, missing: string[] | undefined, production: boolean, inputs: Inputs | undefined, extra?: { note: string }) {
  return {
    version: 1,
    hash,
    ...(missing?.length && { missing }),
    ...(production && { production: true as const }),
    ...(inputs && { root: inputs.root, ...(inputs.stamps && { stamps: inputs.stamps }) }),
    ...extra,
    tail: "end",
  };
}
const a = state("h1", undefined, false, undefined);
const b = state("h2", ["x"], true, { root: "/r", stamps: { lock: "L" } }, { note: "n" });
const c = state("h3", [], false, { root: "/q" });
for (const s of [a, b, c]) console.log(JSON.stringify(s), Object.keys(s).join(","), s.production, s.missing?.length, s.note);
console.log(a, b);
