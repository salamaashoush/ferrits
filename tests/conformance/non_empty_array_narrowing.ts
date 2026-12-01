type NonEmptyReadonlyArray<A> = readonly [A, ...Array<A>];
type NonEmptyArray<A> = [A, ...Array<A>];

const isNonEmpty = <A>(self: ReadonlyArray<A>): self is NonEmptyReadonlyArray<A> => self.length > 0;

function head<A>(self: NonEmptyReadonlyArray<A>): A {
  return self[0];
}

function firstOr<A>(self: ReadonlyArray<A>, fallback: A): A {
  return isNonEmpty(self) ? head(self) : fallback;
}

function setHead<A>(arr: NonEmptyArray<A>, v: A): A {
  arr[0] = v;
  return arr[0];
}

type SpreadNever = [string, ...never[], number];
const pair: SpreadNever = ["ok", 42];

console.log(firstOr([10, 20, 30], -1), firstOr([] as number[], -1));
console.log(firstOr(["a", "b"], "none"), firstOr([] as string[], "none"));
const mut: NonEmptyArray<number> = [1, 2, 3];
console.log(setHead(mut, 99), mut[0], mut.length);
console.log(pair[0], pair[1]);
