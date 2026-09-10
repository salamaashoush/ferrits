export {};

class Values {
  [Symbol.iterator]() { return [1, 2, 3].values(); }
}
class Generated {
  [Symbol.iterator]() { return this.values(); }
  *values(): Generator<string> {
    try { yield "sashoush"; yield "done"; }
    finally { console.log("closed"); }
  }
}
for (const value of new Values()) console.log(value);
console.log([...new Values()]);
for (const value of new Generated()) { console.log(value); break; }
console.log([...new Generated()]);
const boxed: any = new Values();
const [first, ...rest] = boxed;
console.log(first, rest);
const generated: any = new Generated();
const [word] = generated;
console.log(word);

class AsyncValues {
  [Symbol.asyncIterator]() { return this.values(); }
  async *values(): AsyncGenerator<number> { yield 4; yield 5; }
}
for await (const value of new AsyncValues()) console.log(value);
for await (const value of new Values()) console.log(value);

class Defaults {
  [Symbol.iterator](value = 7) { return [value].values(); }
}
console.log([...new Defaults()]);

class Rest {
  [Symbol.iterator](...values: number[]) { return [values.length].values(); }
}
console.log([...new Rest()]);

const repeatable = new Values();
console.log([...repeatable], [...repeatable]);

class Shared {
  cursor = [8, 9].values();
  [Symbol.iterator]() { return this.cursor; }
}
const shared = new Shared();
for (const value of shared) { console.log(value); break; }
console.log([...shared], [...shared]);
console.log(["prefix", ...new Values()]);
console.log([0, ...new Generated()]);
console.log([...new Values(), "suffix"]);
console.log([1, "sashoush", false]);
