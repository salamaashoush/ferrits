// `[A, ...Array<A>]` is a non-empty array: the same array at run time, and a
// type a plain `A[]` is not assignable to. `tsc` answers `Source has 0
// element(s) but target requires 1` for the empty literal and `Source provides
// no match for required element at position 0` for the array, which is what
// `t_non_empty_array_empty_reject.ts` and its sibling pin.
type NonEmpty<A> = readonly [A, ...Array<A>];

function head<A>(xs: NonEmpty<A>): A { return xs[0] as A; }
function total(xs: NonEmpty<number>): number {
  let sum = 0;
  for (const n of xs) sum += n;
  return sum;
}

const many: NonEmpty<number> = [3, 1, 4, 1, 5];
const one: NonEmpty<string> = ["only"];
// It goes where the array it is goes, which is the direction that is free.
const widened: readonly number[] = many;

console.log(head(many), head(one), total(many), many.length, widened.length);
console.log(many.map((n) => n * 2).join("|"), [...many].join("-"));
