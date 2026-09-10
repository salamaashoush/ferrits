// A function reads a module binding nothing assigns again once, at entry, and
// holds it for the call. A body whose activation began before the binding's
// initialiser and reads after it is the shape that must not: a coroutine
// suspended across the store, whether an `await` or a `yield`, reads what the
// store put there.
async function later(): Promise<number> {
  await 0;
  return values.length + values[0]!;
}
function* counting(): Generator<number> {
  yield 0;
  yield values.length;
}
const pending = later();
const steps = counting();
steps.next();
const values: number[] = [1, 2, 3];
const last = () => values[values.length - 1]!;
function ends(): number { return values[0]! + values[values.length - 1]!; }
console.log(await pending, steps.next().value, last(), ends());

export {};
