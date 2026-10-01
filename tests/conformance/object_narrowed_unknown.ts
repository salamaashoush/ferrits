const scripts: unknown = JSON.parse('{"build":"tsc","test":3}');
if (scripts && typeof scripts === "object" && !Array.isArray(scripts)) {
  console.log(Object.keys(scripts), Object.values(scripts).some((c) => typeof c !== "string"));
  console.log(Object.entries(scripts));
}
class Pt { x = 1; y = 2 }
const pt: unknown = new Pt();
const lit: unknown = { a: 1, b: [2] };
for (const v of [lit, scripts]) {
  if (v && typeof v === "object" && !Array.isArray(v)) console.log(Object.entries(v));
}

function canonical(value: unknown): string {
  return JSON.stringify(value, (_, v: unknown) =>
    v && typeof v === "object" && !Array.isArray(v)
      ? Object.fromEntries(Object.entries(v).sort(([a], [b]) => (a < b ? -1 : 1)))
      : v,
  );
}
console.log(canonical({ b: 1, a: { d: [1, { z: 1, y: 2 }], c: null } }));
const held: object = { x: 1 };
const asUnknown: unknown = held;
console.log(JSON.stringify(asUnknown));
