// `%` over doubles answers through the machine's remainder where both sides
// are whole numbers within a word, and through `fmod` for the rest; every
// edge of the boundary is here, with the sign of a zero result read through
// `Object.is` because `String` cannot see it.
const xs = [7.5, -7.5, -4, 4, 0, -0, 1e300, -1e300, NaN, Infinity, 9007199254740993, 2 ** 63, -(2 ** 63), 5e-324, 1.5, 123456789012345.5];
const ys = [2, -2, 3, 0.5, 0, -0, 1e-300, NaN, Infinity, 7, 86400, 2 ** 53, 0.1];
const out: string[] = [];
for (const x of xs) for (const y of ys) out.push(Object.is(x % y, -0) ? "-0" : String(x % y));
console.log(out.join(","));
let s = 0;
for (let i = 0; i < 1000; i++) s += (i * 1.5) % 7 + (-i) % 3;
console.log(s);
