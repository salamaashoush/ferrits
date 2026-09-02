// tsllvm-refuses: computed method names are not supported
// A class that is iterable. Two things it needs are refused on their own: a
// computed method name, so `[Symbol.iterator]` cannot be declared, and a
// generator method, which `*items()` is. Either one alone is a named refusal
// today; both together are what a custom iterable is. A `function*` outside
// the class, called for its values, is what works.
class Range {
  constructor(private n: number) {}
  *[Symbol.iterator](): Generator<number> {
    for (let i = 0; i < this.n; i++) yield i;
  }
}
let t = 0;
for (const v of new Range(4)) t += v;
console.log(t);
