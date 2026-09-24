// A value that is one of several functions, `(() => string) | (() => number)`,
// is called as TypeScript calls a union: the arguments suit every member and
// the answer is any member's. An arrow written where such a union is wanted
// takes its parameters from the members where they agree, its return left to
// its body. Calling one was refused as "not callable" and the arrow's
// parameters as uninferrable.
const fs = [() => "a", () => 2, () => true];
for (const f of fs) console.log(f());
const g: (() => string) | ((x?: number) => number) = Math.random() > 2 ? () => "s" : (x?: number) => (x ?? 0) + 1;
console.log(g());
type Op = ((a: number, b: number) => number) | ((a: number, b: number) => string);
const ops: Op[] = [(a, b) => a + b, (a, b) => `${a}${b}`];
for (const op of ops) console.log(op(1, 2));
type G = (() => string) | ((x?: number) => number);
function pick(i: number): G | undefined {
  return i === 0 ? undefined : i === 1 ? () => "one" : (x?: number) => (x ?? 10) * 2;
}
for (const i of [0, 1, 2]) console.log(pick(i)?.());
const gs: G[] = [() => "a", (x?: number) => (x ?? 1) + 1];
console.log(gs.map((f) => f()));
export {};
