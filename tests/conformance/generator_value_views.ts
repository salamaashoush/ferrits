export {};

function* numbers(): Generator<number> {
  yield 1.5;
  yield 2.5;
  yield 3.5;
}
const source = numbers();
const wide: Generator<unknown> = source;
console.log(wide === source);
console.log(wide.next().value, source.next().value, wide.next().value);
console.log(wide.next().done);

function* tuples(): Generator<readonly [number, string]> {
  yield [1.5, "sashoush"];
  yield [2.5, "value"];
}
function inspect(items: Iterable<unknown>): void {
  for (const value of items) console.log(value);
}
inspect(tuples());
function first(): unknown {
  const items: Generator<unknown> = tuples();
  return items.next().value;
}
console.log(first());

const consume = (items: Iterable<any>): number => {
  let count = 0;
  for (const value of items) { console.log(value); count++; }
  return count;
};
const consumeTuples: <K, V>(items: Iterable<readonly [K, V]>) => number = consume;
console.log(consumeTuples(tuples()));

function* booleans(): Generator<boolean> { yield false; yield true; }
function* zero(): Generator<number> { yield 0; }
function* text(): Generator<string> { yield "sashoush"; }
inspect(booleans());
inspect(zero());
inspect(text());

const spread: Generator<unknown> = numbers();
console.log([...spread]);
function* delegate(items: Generator<unknown>): Generator<unknown> { yield* items; }
inspect(delegate(numbers()));

function* boxed(): Generator<any> { yield 4.5; yield 5.5; }
const narrowed: Generator<number> = boxed();
for (const value of narrowed) console.log(value + 1);

async function* asyncNumbers(): AsyncGenerator<number> { yield 6.5; yield 7.5; }
const asyncSource = asyncNumbers();
const asyncWide: AsyncGenerator<unknown> = asyncSource;
console.log(asyncWide === asyncSource, (await asyncWide.next()).value);
for await (const value of asyncWide) console.log(value);
async function* asyncDelegate(items: AsyncGenerator<unknown>): AsyncGenerator<unknown> { yield* items; }
for await (const value of asyncDelegate(asyncNumbers())) console.log(value);
