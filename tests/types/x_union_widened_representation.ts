// tsllvm-refuses: is held one way in a member of the first and another in the same member of the second
// A member whose field widens from `undefined` to `unknown` is held in a
// different representation in the wider union, so the value would have to be
// copied to go in, and node hands over the same object: a write through one
// would not be seen through the other.
type U1 = { k: "a"; v: undefined } | { k: "b"; v: number };
type U2 = { k: "a"; v: unknown } | { k: "b"; v: number };
const u1: U1 = Math.random() > 2 ? { k: "a", v: undefined } : { k: "b", v: 2 };
const u2: U2 = u1;
console.log(u2.k, u2.v);
