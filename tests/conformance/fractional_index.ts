// An index that is not a whole number names no element.
//
// `a[1.5]` used to read `a[1]` here, because the index is truncated on its way
// into the load and nothing tested what it was before. Node answers
// `undefined`, and so does this now: under `noUncheckedIndexedAccess` a read
// that names no element is `undefined`, exactly as one past the end is, and a
// store through one is the no-op a store past a typed array's end already is.
//
// It costs a comparison, and only where the index is held as a double. A loop
// counter is an integer after representation selection, so nothing is emitted
// for one: all fifty-eight programs under `benchmarks/` emit byte-identical
// IR either side of this.
//
// `NaN` falls out of the same test, since no comparison against a NaN holds:
// `a[NaN]` is `undefined` rather than element zero.
const a: number[] = [10, 20, 30];
const t = new Float64Array(3);
t[0] = 1;
t[1] = 2;
t[2] = 3;

function show(v: number | undefined): string {
  return v === undefined ? "undefined" : String(v);
}

// Written through `Number` so the index is a double the compiler cannot fold,
// which is the shape the check exists for.
for (const text of ["1", "1.5", "-0.5", "2.999", "NaN", "3"]) {
  const i = Number(text);
  console.log(text + " -> " + show(a[i]) + " " + show(t[i]));
}

// A store through one is discarded, which is what the specification says a
// typed array does with an index that names no element. An *ordinary* array is
// the other answer and this compiler stops on it: JavaScript puts a property
// named "1.5" on the array, and there are no string-keyed properties on one
// here, so the alternative to a divergence is stopping.
// `examples/divergent/fractional_store.ts` is that half.
const frac = Number("1.5");
t[frac] = 99;
console.log("after " + t[0] + "," + t[1] + "," + t[2]);
