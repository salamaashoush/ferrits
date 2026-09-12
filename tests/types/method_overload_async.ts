// A matched overload of an `async` method answers the promise, and an
// `await` on it waits. An overload's return is recorded unwrapped, as a
// signature's is, and answering it as recorded told `await r.step(...)` it
// had a `void` in hand: the second step began before the first had ended,
// which is the shape `node:test`'s hooks have around each subtest.
class Runner {
  order: string[] = [];
  async step(name: string, fn: () => Promise<void>): Promise<void>;
  async step(name: string, fn: () => void): Promise<void>;
  async step(name: string, fn: () => void | Promise<void>): Promise<void> {
    this.order.push(`before ${name}`);
    await fn();
    this.order.push(`after ${name}`);
  }
}

const r = new Runner();
await r.step("one", () => {
  r.order.push("one");
});
await r.step("two", async () => {
  await new Promise<void>((done) => setTimeout(done, 1));
  r.order.push("two");
});
console.log(r.order.join(","));

export {};
