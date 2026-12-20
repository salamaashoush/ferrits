// tsc-rejects: TS2358
// ferrits-refuses: needs an object on the left
//
// The other half of `x instanceof Promise`. Resolving the name on the right
// says nothing about the left, which `tsc` requires to be an object type: a
// primitive is an instance of nothing and the test is not a question about it.

const s = "x";
console.log(s instanceof Promise);
