// A generic function named as a value is the instantiation its position
// declares: `typeof f<A, B>` under the arguments written, and a signature
// written out, each read into the function's own type parameters.
function pick<R extends { n: number }, T>(from: R, extra: T): [number, T] {
  return [from.n, extra];
}

class Holder<T> {
  pick: typeof pick<{ n: number }, T> = pick;
  spelled: (from: { n: number }, extra: T) => [number, T] = pick;
}
const holder = new Holder<string>();
console.log(holder.pick({ n: 3 }, "x"), holder.spelled({ n: 4 }, "y"));

const flagged: typeof pick<{ n: number }, boolean> = pick;
console.log(flagged({ n: 5 }, true));

function first<T>(items: T[]): T | undefined {
  return items[0];
}
const firstWord: (items: string[]) => string | undefined = first;
const firstCount: (items: number[]) => number | undefined = first;
console.log(firstWord(["a", "b"]), firstCount([7, 8]), firstWord([]));

// A member written above the function it names.
class Early {
  n = 1;
  plain: typeof below = below;
  generic: typeof scale<Early> = scale;
}
function below(from: { n: number }, by: number): number {
  return from.n + by;
}
function scale<R extends { n: number }>(from: R, by: number): number {
  return from.n * by;
}
const early = new Early();
console.log(early.plain({ n: 2 }, 3), early.generic(early, 4));
