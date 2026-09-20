let calls = 0;
function nothing(): void { calls++; }

const row: void[] = [nothing(), nothing()];
const nested: void[][] = [row, [], row];
const flat = nested.flat();
const joined = new Array<void>(0).concat(row);
const mapped = [1, 2, 3].map(() => nothing());
const flatMapped = [1, 2, 3].flatMap(() => row);
const filled = new Array<void>(3).fill(undefined);
const spread: void[] = [...joined, ...flat];
const copied = flat.slice();
copied.push(nothing());
for (const values of [row, flat, joined, mapped, flatMapped, filled, spread, copied]) {
  console.log(values.length, values.every(value => value === undefined));
}
console.log(nothing() === undefined, nothing() === null, nothing() == null);
console.log(nothing() !== undefined, nothing() !== null, nothing() != null);
console.log(nothing() ?? "fallback", calls);
