// A generator made by a function declared inside another reads what that
// function captured when it is first stepped, which may be after the
// function that made it has returned and let its own names go.
export {};
function make(): Generator<string> {
  const word = "x".repeat(3);
  function* g(): Generator<string> {
    yield word;
    yield word + "!";
  }
  return g();
}
for (const s of make()) console.log(s);

const held = make();
console.log(held.next().value, held.next().value, held.next().done);

function counted(limit: number): Generator<number[]> {
  const seen: number[] = [];
  const steps = function* (): Generator<number[]> {
    for (let i = 0; i < limit; i++) {
      seen.push(i);
      yield [...seen];
    }
  };
  return steps();
}
console.log([...counted(3)]);

// Never stepped, and left half way: each lets go of what it kept.
make();
const half = counted(5);
half.next();
console.log(half.next().value);

async function* outer(limit: number): AsyncGenerator<number> {
  const base = [limit];
  const step = async function* (): AsyncGenerator<number> {
    for (let i = 0; i < base[0]!; i++) yield i;
  };
  yield* step();
}
function lazy(tag: string): AsyncGenerator<string> {
  const prefix = tag.toUpperCase() + ":";
  async function* inner(): AsyncGenerator<string> {
    await Promise.resolve();
    yield prefix + "a";
    yield prefix + "b";
  }
  return inner();
}
const numbers: number[] = [];
for await (const n of outer(3)) numbers.push(n);
const words: string[] = [];
for await (const w of lazy("t")) words.push(w);
console.log(numbers, words);
