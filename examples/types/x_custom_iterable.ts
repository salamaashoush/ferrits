class Range {
  constructor(private n: number) {}
  *[Symbol.iterator](): Generator<number> {
    for (let i = 0; i < this.n; i++) yield i;
  }
}
let t = 0;
for (const v of new Range(4)) t += v;
console.log(t);
