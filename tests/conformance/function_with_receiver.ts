// A function declared with a `this` parameter takes the object it is called
// on: held in a class field, in a literal, as an async function and as a
// generator, with an arrow inside it reading the same receiver.
export {};
interface Counter {
  n: number;
  bump(by: number): number;
}

function bump(this: Counter, by: number): number {
  this.n += by;
  return this.n;
}

class Held implements Counter {
  n = 1;
  bump = bump;
}
const held = new Held();
console.log(held.bump(2), held.bump(3), held.n);

const literal: Counter = { n: 10, bump };
console.log(literal.bump(1));

function label(this: { name: string }, prefix: string): string {
  const inner = () => prefix + this.name;
  return inner();
}
const named = { name: "x", label };
console.log(named.label(">"));

function* walk(this: Counter): Generator<number> {
  yield this.n;
  yield this.n + 1;
}
const walked = { n: 7, bump, walk };
console.log([...walked.walk()]);

async function later(this: Counter, by: number): Promise<number> {
  await Promise.resolve();
  this.n += by;
  return this.n;
}
const awaited = { n: 5, bump, later };
console.log(await awaited.later(2), awaited.n);

const off = literal.bump;
try {
  console.log(off(1));
} catch (e) {
  console.log(e instanceof TypeError, (e as Error).message);
}
