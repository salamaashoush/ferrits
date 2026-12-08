// A member whose field widens from `undefined` to `unknown` is held in a
// different representation in the wider union, so the wider union demotes to
// a tagged sum with a witness view for that member, preserving object identity
// so writes through one are seen through the other.
type U1 = { k: "a"; v: undefined } | { k: "b"; v: number };
type U2 = { k: "a"; v: unknown } | { k: "b"; v: number };
const u1: U1 = Math.random() > 2 ? { k: "a", v: undefined } : { k: "b", v: 2 };
const u2: U2 = u1;
console.log(u2.k, u2.v);
