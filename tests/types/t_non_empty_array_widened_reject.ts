// ferrits-refuses: expected `[number, ...number[]]`, found `number[]`
//
// tsc-rejects: TS2322
// An array that may be empty where a non-empty one is required.
type NonEmpty<A> = readonly [A, ...Array<A>];
const xs: readonly number[] = [1];
const ne: NonEmpty<number> = xs;
console.log(ne.length);
