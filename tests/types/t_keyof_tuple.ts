// ferrits-refuses: which is not one type here
// `keyof` of a tuple. TypeScript answers `number`, every index as a literal,
// `"length"` and the name of every array method. No type here is all of those,
// and answering the indices alone would be wrong where it matters: a
// homomorphic mapped type over a tuple maps its elements and stays a tuple.
// `Pair[number]` is what a program means by this and it is built.
type Pair = [number, string];
type Keys = keyof Pair;
const k: Keys = 0;
console.log(k);
