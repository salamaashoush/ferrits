// `Number(x)` of a value whose type does not say what it is, which is
// `ToNumber` a shape at a time: `[5]` is five through its string form, a
// date is its instant, `undefined` is NaN where `null` is zero, and an
// object with nothing to say is NaN.

const values: unknown[] = ["4", " 12 ", "", "x", 7, true, false, null, undefined, [5], [], [1, 2], ["8"], {}, { a: 1 }, new Date(5), 10n];
console.log(values.map((v) => Number(v)));
const mixed: (string | number | boolean | null)[] = ["3", 4, true, null];
console.log(mixed.map((v) => Number(v)), mixed.map(Number));
const either: string | number[] = Math.random() < 2 ? [9] : "1";
console.log(Number(either), Number(new Date(77)));
