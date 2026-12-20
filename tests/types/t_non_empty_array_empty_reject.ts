// ferrits-refuses: expected `[number, ...number[]]`, found `number[]`
//
// tsc-rejects: TS2322
// An empty literal where at least one element is required.
type NonEmpty<A> = readonly [A, ...Array<A>];
const empty: NonEmpty<number> = [];
console.log(empty.length);
