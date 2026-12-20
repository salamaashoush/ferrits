// ferrits-refuses: `sort` on a tuple is not supported
//
// A tuple's methods run on a copy of its positions, and a method that writes
// its receiver would write the copy. Sorting a tuple is what `tsc` allows and
// node does in place; `tests/conformance/tuple_methods.ts` is the half that
// reads.
const t: [number, number] = [2, 1];
t.sort();
console.log(t);
