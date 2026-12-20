// ferrits-refuses: provides no match for the signature `new (_: never): { v: string }`
//
// tsc-rejects: TS2322
// A value of the unbranded layout where the branded one is wanted. The two
// hold the same bytes, and the relation is what keeps them apart.
interface Brand<T> { new (_: never): T }
interface Point { x: number; y: number }
type Tagged = Brand<{ v: string }> & Point;
const p: Point = { x: 1, y: 2 };
const t: Tagged = p;
console.log(t.x);
