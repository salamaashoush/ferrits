// `Parameters<F>` and the `["length"]` written on it.
//
// A signature that is nothing but a rest has no positions to name, so its
// parameters are the array the rest packs rather than a tuple holding it:
// `Parameters<(...args: any[]) => any>` is `any[]` to `tsc`, and `dual` in
// Effect writes `Parameters<DataFirst>["length"]` for the arity it switches
// on. Indexing by `"length"` had no arm at all, so both were refused.

function two(a: string, b: number): void {
  console.log(a, b);
}

type Fixed = Parameters<typeof two>;
const fixed: Fixed = ["a", 1];
console.log(fixed.length);

type FixedLen = Parameters<typeof two>["length"];
const n: FixedLen = 2;
console.log(n);

type Var = (...args: Array<string>) => void;
type Packed = Parameters<Var>;
const packed: Packed = ["a", "b", "c"];
console.log(packed.length);

type VarLen = Parameters<Var>["length"];
const m: VarLen = 7;
console.log(m);

// A string literal's length, and an array's.
type StrLen = "hello"["length"];
const s: StrLen = 5;
console.log(s);

type ArrLen = Array<number>["length"];
const a: ArrLen = 12;
console.log(a);

// The return half of the same pair, which always worked and is here so the
// two are read together.
type R = ReturnType<() => string>;
const r: R = "ret";
console.log(r);
