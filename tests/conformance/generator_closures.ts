// A `function*` written as an expression, nested in a body, or `async`, is
// a generator closure: what it captures travels in its frame.

function* count(n: number): Generator<number> { for (let i = 0; i < n; i++) yield i; }
const pairs = function* (xs: string[]) {
  for (const [i, x] of xs.entries()) yield `${i}:${x}`;
};
console.log([...pairs(["a", "b"])]);
function run(make: () => Generator<number>): number {
  let s = 0;
  for (const v of make()) s += v;
  return s;
}
const base = 10;
console.log(run(function* () { yield base; yield* count(3); }));
async function main() {
  async function* chunks(): AsyncGenerator<Uint8Array> {
    yield new Uint8Array([1, 2]);
    yield new Uint8Array([3]);
  }
  let total = 0;
  for await (const c of chunks()) total += c.length;
  const lines = async function* () { yield "x"; yield "y"; };
  const got: string[] = [];
  for await (const l of lines()) got.push(l);
  console.log(total, got);
}
main();
