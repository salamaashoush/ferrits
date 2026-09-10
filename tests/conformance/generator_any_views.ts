export {};

function* values(): Generator<any> {
  yield 1.5;
  yield "sashoush";
  yield undefined;
}

const countAny = (items: Iterable<any>): number => {
  let count = 0;
  for (const value of items) {
    if (value !== undefined) count++;
  }
  return count;
};
const countUnknown: (items: Iterable<unknown>) => number = countAny;
const countGeneric: <A>(items: Iterable<A>) => number = countAny;
console.log(countUnknown(values()), countGeneric(values()));

function* unknownValues(): Generator<unknown> {
  yield "value";
  yield 2.5;
}
const held: Generator<any> = unknownValues();
console.log(countAny(held));

async function* asyncValues(): AsyncGenerator<any> {
  yield "sashoush";
  yield 2.5;
}
const asyncUnknown: AsyncGenerator<unknown> = asyncValues();
let asyncCount = 0;
for await (const value of asyncUnknown) {
  console.log(value);
  asyncCount++;
}
console.log(asyncCount);
