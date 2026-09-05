// A coroutine body: the receiver takes slot zero of the frame exactly as a
// class method's does, and the spawner that packs one is the same spawner with
// the receiver's type read off the instantiation rather than off a class.
declare global {
  interface Array<T> {
    firstAsync(): Promise<T | undefined>;
    slowSum(): Promise<number>;
    walk(): Generator<T>;
    pump(): AsyncGenerator<T>;
  }
}

Array.prototype.firstAsync = async function () {
  return this[0];
};

Array.prototype.slowSum = async function () {
  let n = 0;
  for (const x of this) n += await Promise.resolve(Number(x));
  return n;
};

Array.prototype.walk = function* () {
  for (const x of this) yield x;
};

Array.prototype.pump = async function* () {
  for (const x of this) yield x;
};

console.log(await [1, 2].firstAsync());
console.log(await ["a", "b"].firstAsync());
console.log(await [1, 2, 3].slowSum());
console.log([...[1, 2, 3].walk()].join(","));
for await (const v of [7, 8].pump()) console.log(v);

export {};
