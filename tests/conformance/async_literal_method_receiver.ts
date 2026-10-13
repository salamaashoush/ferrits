// An `async` method and a generator method written in an object literal take
// their receiver the way a plain method does: called through an interface,
// off the literal itself, and with parameters after it.
interface Counter {
  count: number;
  add(n: number, label: string): Promise<string>;
  twice(n: number): Promise<number>;
  each(): Generator<number>;
  later(): AsyncGenerator<string>;
  close(): Promise<string[]>;
}

function make(base: number): Counter {
  const seen: string[] = [];
  return {
    count: 3,
    async add(n, label) {
      await Promise.resolve();
      seen.push(label);
      return `${label}:${n + base}`;
    },
    async twice(n) {
      const before = this.count;
      await Promise.resolve();
      this.count += 1;
      return n * 2 + before;
    },
    *each() {
      for (let i = 0; i < this.count; i++) yield i + base;
    },
    async *later() {
      for (const label of seen) {
        await Promise.resolve();
        yield `${label}/${this.count}`;
      }
    },
    async close() {
      return seen.map((s, i) => `${i}=${s}`);
    },
  };
}

const counter = make(10);
console.log(await counter.add(41, "sum"));
console.log(await counter.add(1, "one"));
console.log(await counter.twice(4), counter.count);
console.log([...counter.each()].join(","));
for await (const line of counter.later()) console.log(line);
console.log((await counter.close()).join("|"));

const direct = {
  count: 5,
  async twice(n: number) {
    await null;
    return n * 2 + this.count;
  },
};
console.log(await direct.twice(1));

// An arrow inside the method reads the method's receiver across an `await`.
const nested = {
  name: "nested",
  async run(times: number) {
    const shout = async () => `${this.name}!`;
    const parts: string[] = [];
    for (let i = 0; i < times; i++) parts.push(await shout());
    return parts.join(" ");
  },
};
console.log(await nested.run(2));

export {};
