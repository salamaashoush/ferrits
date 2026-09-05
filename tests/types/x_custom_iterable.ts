// A class that is iterable. `[Symbol.iterator]` is the one computed name this
// compiler reads, because a symbol is not a value here and the specification's
// spelling settles which member it is; every other computed name has no slot
// and is still refused. A generator method is the coroutine a `function*`
// already builds, with a receiver in the frame like an `async` method's, so
// `for...of` over the class is the loop a generator already gets.
class Range {
  constructor(private n: number) {}
  *[Symbol.iterator](): Generator<number> {
    for (let i = 0; i < this.n; i++) yield i;
  }
}
let t = 0;
for (const v of new Range(4)) t += v;
console.log(t);

// A generator method under an ordinary name, and a static one, and one
// delegating to another with `yield*`.
class Bag {
  private xs: string[] = [];
  add(s: string): void { this.xs.push(s); }
  *items(): Generator<string> { for (const x of this.xs) yield x; }
  *[Symbol.iterator](): Generator<string> { yield* this.items(); }
  static *upTo(n: number): Generator<number> { for (let i = 0; i < n; i++) yield i * 2; }
}
const b = new Bag();
b.add("a");
b.add("b");
const seen: string[] = [];
for (const x of b) seen.push(x);
for (const x of b.items()) seen.push(x.toUpperCase());
const ns: number[] = [];
for (const n of Bag.upTo(3)) ns.push(n);
console.log(seen.join(","), ns.join(","));

// Overridden, so which body the loop reaches is the receiver's rather than the
// declared type's.
class Names {
  *[Symbol.iterator](): Generator<string> { yield "x"; yield "y"; }
}
class Loud extends Names {
  *[Symbol.iterator](): Generator<string> { yield "X"; }
}
function walk(n: Names): string {
  let out = "";
  for (const s of n) out += s;
  return out;
}
console.log(walk(new Names()), walk(new Loud()));

// The member called by name, which is the same call `for...of` makes: a symbol
// is not a value here, so `[Symbol.iterator]` is read rather than evaluated
// wherever it is written, and a call through it reaches the member the
// declaration filed.
const walked = new Range(3)[Symbol.iterator]();
console.log(walked.next().value, walked.next().value);

// A spread is the same walk with a push instead of a body, so a generator and
// a class that declares one are both spread by the member `for...of` reads.
// Drained a step at a time rather than snapshotted: a generator may be endless,
// and an intermediate array would exist only to be copied out of.
function* letters(): Generator<string> { yield "a"; yield "b"; }
console.log([...letters()].join(","));
console.log([0, ...new Range(3), 9].join(","));
console.log([...letters(), "z"].length);

// An `async` generator method is the same machine, stepped a promise at a time,
// and `[Symbol.asyncIterator]` is what `for await` reads it under. A class may
// declare both members, and each loop takes the one it asked for; a class with
// only the sync one is still walked by `for await`, which awaits each value.
class Feed {
  constructor(private n: number) {}
  async *tick(): AsyncGenerator<number> {
    for (let i = 0; i < this.n; i++) yield i;
  }
  async *[Symbol.asyncIterator](): AsyncGenerator<number> {
    yield* this.tick();
  }
}
class Both {
  *[Symbol.iterator](): Generator<string> { yield "sync"; }
  async *[Symbol.asyncIterator](): AsyncGenerator<string> { yield "async"; }
}
async function main(): Promise<void> {
  let total = 0;
  for await (const v of new Feed(3).tick()) total += v;
  for await (const v of new Feed(3)) total += v;
  console.log(total);
  const which: string[] = [];
  for (const s of new Both()) which.push(s);
  for await (const s of new Both()) which.push(s);
  for await (const s of new Names()) which.push(s);
  console.log(which.join(","));
}
main();
