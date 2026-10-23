// An iterator a program writes by hand is walked by the protocol: `next()`
// each turn, `done` and `value` read off what it answers, awaited under
// `for await`, and `return()` where the loop is left before it is done: by
// `break`, by `return` and by a throw, and not when it runs to the end.
class Range {
  i = 0;
  n: number; constructor(n: number) { this.n = n; }
  next(): IteratorResult<number> {
    return this.i < this.n ? { value: this.i++, done: false } : { value: undefined, done: true };
  }
  return(): IteratorResult<number> { console.log("closed"); return { value: undefined, done: true }; }
  [Symbol.iterator](): Range { return this; }
}
for (const x of new Range(3)) console.log(x);
for (const x of new Range(5)) { if (x === 1) break; console.log("b", x); }
function first(): number { for (const x of new Range(5)) { if (x === 2) return x; } return -1; }
console.log(first());
try { for (const x of new Range(5)) { if (x === 1) throw new Error("boom"); } } catch (e) { console.log((e as Error).message); }
class Ticks {
  n = 0;
  next(): Promise<IteratorResult<number>> {
    this.n++;
    return Promise.resolve(this.n > 3 ? { value: undefined, done: true } : { value: this.n, done: false });
  }
  return(): Promise<IteratorResult<number>> { console.log("return"); return Promise.resolve({ value: undefined, done: true }); }
  [Symbol.asyncIterator](): Ticks { return this; }
}
async function main() {
  for await (const x of new Ticks()) { console.log(x); if (x === 2) break; }
  for await (const x of new Ticks()) console.log("all", x);
}

main();
