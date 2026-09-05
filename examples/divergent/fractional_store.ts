// irreconcilable: there are no string-keyed properties on an array here.
// A store through an index that is not a whole number.
//
// `a[1.5] = v` puts a property named "1.5" on the array in JavaScript, leaving
// every element and the length where they were, and `a[1.5]` reads it back.
// There are no string-keyed properties on an array here, so what node does
// cannot be reproduced: this compiler stops rather than writing element 1,
// which is what truncating the index would have done and what it used to do.
//
// The *read* needs none of that and diverges from nothing:
// `examples/conformance/fractional_index.ts` is byte identical to node.
const a: number[] = [10, 20, 30];
const frac = Number("1.5");
a[frac] = 99;
console.log("unreachable " + a.length);
