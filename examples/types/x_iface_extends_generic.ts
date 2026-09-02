// `interface B extends A<T>`, and the generic interface that has bases of its
// own. Neither could be read where the plain `extends` is read, in a pass that
// runs before there is a use: a base carrying arguments has no fields until
// the arguments are bound, and a generic interface has no fields until it is
// instantiated. Both are built on demand instead, where the arguments are.

interface Def {
  check: string;
  n: number;
}

// A derived interface may say something narrower about a name the base has,
// which is what TypeScript asks for and what one slot still holds.
interface LessThan extends Def {
  check: "less_than";
}

interface Base<T> {
  value: T;
  tag: string;
}

interface Sized<T> extends Base<T> {
  size: number;
}

interface Named extends Base<string> {
  label: string;
}

const lt: LessThan = { check: "less_than", n: 3 };
const s: Sized<number> = { value: 1, tag: "n", size: 8 };
const named: Named = { value: "v", tag: "t", label: "l" };

function readDef(d: Def): string {
  return d.check + "/" + d.n;
}

console.log(readDef(lt), lt.check);
console.log(s.value, s.tag, s.size);
console.log(named.value, named.tag, named.label);
