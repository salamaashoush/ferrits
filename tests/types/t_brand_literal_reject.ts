// ferrits-refuses: provides no match for the signature `new (_: never): { v: string }`
//
// tsc-rejects: TS2322
// A literal where a branded type is wanted: the brand is a construct signature
// no literal provides, which is what makes the type nominal.
interface Brand<T> { new (_: never): T }
interface Point { x: number; y: number }
type Tagged = Brand<{ v: string }> & Point;
const plain: Tagged = { x: 1, y: 2 };
console.log(plain.x);
