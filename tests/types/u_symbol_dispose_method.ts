// `[Symbol.dispose]` as a method name, which is how a class says it can be
// the subject of a `using`.
//
// A computed method name has no slot to be at, so this compiler reads only the
// ones whose slot the specification settles: the two iteration symbols and
// these two. `Symbol` itself is still not a type here and none of these is a
// value; what the source writes is a spelling, and what it names is a member
// filed under `@@dispose`, which no identifier and no string key can collide
// with.
//
// The asynchronous half is accepted as a name and refused as a declaration:
// `await using` suspends where its scope exits, so every path out of one
// becomes a state the coroutine has to carry.

class Latch {
  open: boolean;

  constructor() {
    this.open = true;
  }

  [Symbol.dispose](): void {
    this.open = false;
    console.log("latched");
  }

  [Symbol.asyncDispose](): Promise<void> {
    this.open = false;
    return Promise.resolve();
  }
}

const latch = new Latch();
console.log("open", latch.open);
{
  using held = latch;
  console.log("held", held.open);
}
console.log("open", latch.open);
