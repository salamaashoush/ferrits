// irreconcilable: a string slot cannot hold the `undefined` node reads here.
// A class read through an interface answers each member from its statics.
// One its constructor's type declares and nothing provides, here by an
// assertion, reads `undefined` in node. A value of the declared type is what
// the read has to answer here, and there is none, so it stops; a member the
// type marks optional reads `undefined` in both.
export {};

interface Stamped {
  new (): { hello(): string };
  readonly stamp: string;
  readonly note?: string;
  readonly kind: string;
}
function make(): Stamped {
  return class {
    static kind = "real";
    hello(): string {
      return "hello";
    }
  } as unknown as Stamped;
}
class Made extends make() {}

interface Reads {
  readonly kind: string;
  readonly note?: string;
}
const reads: Reads = Made;
console.log(reads.kind, reads.note);

interface Stamp {
  readonly stamp: string;
}
const stamp: Stamp = Made;
try {
  console.log(typeof stamp.stamp);
} catch (e) {
  console.log("threw", e instanceof TypeError);
}
