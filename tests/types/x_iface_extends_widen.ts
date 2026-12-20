// tsc-rejects: TS2430
// ferrits-refuses: one layout has one slot for a name
//
// The other half of `x_iface_extends_generic.ts`. A derived interface may
// narrow a name the base has and may not widen it: `tsc` calls that an
// incorrect extension, and one slot could not hold both answers anyway.

interface Def {
  check: string;
}

interface Wrong extends Def {
  check: number;
}

declare const w: Wrong;
console.log(typeof w);
